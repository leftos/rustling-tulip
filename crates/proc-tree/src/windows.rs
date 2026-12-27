//! The Windows side: list processes with their creation times, pin a proven
//! root's tree with open handles, and end it through those handles. A pid is
//! only ever touched through a handle opened while its creation time matched,
//! and a pid cannot be reused while a handle to it is open.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::core::{s, w};

use crate::{Counts, Protected, Row, grow, release, select, stamp_matches};

/// The rights a member is pinned with: its times, its end, and a wait on it.
const PIN_ACCESS: PROCESS_ACCESS_RIGHTS = PROCESS_ACCESS_RIGHTS(
    PROCESS_QUERY_LIMITED_INFORMATION.0 | PROCESS_TERMINATE.0 | PROCESS_SYNCHRONIZE.0,
);

/// `ProcessConsoleHostProcess`, an undocumented `PROCESSINFOCLASS` value: the
/// pid of the process's console host, its two low bits used as flags.
const PROCESS_CONSOLE_HOST_PROCESS: u32 = 49;

/// `ProcessBasicInformation`, the `PROCESSINFOCLASS` value whose answer is a
/// [`BasicInformation`].
const PROCESS_BASIC_INFORMATION: u32 = 0;

/// `PROCESS_BASIC_INFORMATION` as winternl.h lays it out.
#[repr(C)]
#[derive(Default)]
struct BasicInformation {
    exit_status: i32,
    peb_base_address: usize,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

/// The exit code a member ended here exits with.
const ENDED_EXIT_CODE: u32 = 1;

/// `NtQueryInformationProcess` as `ntdll.dll` exports it.
type NtQueryInformationProcess =
    unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

/// An open handle, closed on drop.
struct Handle(HANDLE);

// SAFETY: a process or snapshot handle is a kernel object reference that any
// thread of the process may use and close.
unsafe impl Send for Handle {}

/// What ending one member did.
enum End {
    Ended,
    Gone,
    Failed,
}

impl Handle {
    /// `pid` opened with `access`; `None` when it cannot be opened.
    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Self> {
        // SAFETY: plain values in; a returned handle is owned here and closed
        // once, on drop.
        unsafe { OpenProcess(access, false, pid) }.ok().map(Self)
    }

    /// The process's creation `FILETIME` as one number.
    fn created(&self) -> Option<u64> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: the handle is open with query rights; every out-pointer is
        // a live local.
        unsafe {
            GetProcessTimes(
                self.0,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        }
        .ok()?;
        Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
    }

    /// Whether the process has exited; `false` when the wait cannot tell.
    fn exited(&self) -> bool {
        // SAFETY: the handle is open with SYNCHRONIZE; a zero timeout only
        // reads the state.
        (unsafe { WaitForSingleObject(self.0, 0) }) == WAIT_OBJECT_0
    }

    /// The process's console host pid, masked with `& !3`; `None` when the
    /// query fails, the process has no console host, or the value is a
    /// console host's link back to its creator (low bits 2).
    fn console_host(&self, query: NtQueryInformationProcess) -> Option<u32> {
        let mut value: usize = 0;
        let mut written = 0u32;
        let size = u32::try_from(size_of::<usize>()).ok()?;
        // SAFETY: the handle is open with query rights; `value` is a live,
        // writable `ULONG_PTR` of `size` bytes and `written` a live local.
        let status = unsafe {
            query(
                self.0,
                PROCESS_CONSOLE_HOST_PROCESS,
                (&raw mut value).cast(),
                size,
                &raw mut written,
            )
        };
        if status < 0 || value & 3 == 2 {
            return None;
        }
        u32::try_from(value & !3).ok().filter(|&pid| pid != 0)
    }

    /// The pid of the process this one was created by
    /// (`InheritedFromUniqueProcessId`); `None` when the query fails.
    fn parent(&self, query: NtQueryInformationProcess) -> Option<u32> {
        let mut info = BasicInformation::default();
        let mut written = 0u32;
        let size = u32::try_from(size_of::<BasicInformation>()).ok()?;
        // SAFETY: the handle is open with query rights; `info` is a live,
        // writable `PROCESS_BASIC_INFORMATION` of `size` bytes and `written`
        // a live local.
        let status = unsafe {
            query(
                self.0,
                PROCESS_BASIC_INFORMATION,
                (&raw mut info).cast(),
                size,
                &raw mut written,
            )
        };
        if status < 0 {
            return None;
        }
        u32::try_from(info.inherited_from_unique_process_id).ok()
    }

    /// Ends the process unless it has already exited.
    fn end(&self) -> End {
        if self.exited() {
            return End::Gone;
        }
        // SAFETY: the handle is open with PROCESS_TERMINATE and refers to the
        // process pinned when it was opened.
        if unsafe { TerminateProcess(self.0, ENDED_EXIT_CODE) }.is_ok() {
            End::Ended
        } else if self.exited() {
            End::Gone
        } else {
            End::Failed
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened here and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// One pinned member: the row it was selected by and the handle that holds it.
struct Pinned {
    row: Row,
    handle: Handle,
}

/// A proven root's tree, every member pinned with an open handle, top down.
pub struct Snapshot {
    root: u32,
    members: Vec<Pinned>,
    /// Every process the snapshot listed.
    seen: Vec<Row>,
    /// Every process the last re-walk listed; empty before one.
    listed: Vec<Row>,
}

/// The creation `FILETIME` of the process `pid` names, as one number: the
/// stamp [`snapshot`] takes; `None` when it cannot be opened or read. The
/// caller must know the pid is still its process: it holds a handle to it
/// open or has not reaped it.
#[must_use]
pub fn created(pid: u32) -> Option<u64> {
    Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?.created()
}

/// The tree of `root` (see [`select`]) pinned with handles, or `None` when
/// `root` cannot be opened or its creation time is not `root_created`.
///
/// Every live process is listed with its parent, creation time and console
/// host, all read through a handle held while they are read (one that cannot
/// be opened is left out). A selected member is kept only when it opens and
/// its creation time still matches.
#[must_use]
pub fn snapshot(root: u32, root_created: u64, protected: &[Protected]) -> Option<Snapshot> {
    let handle = Handle::open(root, PIN_ACCESS)?;
    if !stamp_matches(handle.created()?, root_created) {
        return None;
    }
    let mut rows = list();
    let row = rows
        .iter()
        .find(|row| row.pid == root)
        .copied()
        .unwrap_or(Row {
            pid: root,
            parent: None,
            created: root_created,
            console_host: None,
            session: None,
        });
    rows.retain(|other| other.pid != root);
    rows.push(row);
    let mut tree = Snapshot {
        root,
        members: vec![Pinned { row, handle }],
        seen: rows.clone(),
        listed: Vec::new(),
    };
    let pids = select(&rows, root, protected);
    tree.pin(&rows, pids.into_iter().filter(|&pid| pid != root));
    Some(tree)
}

impl Snapshot {
    /// The pinned members' pids, top down, the root first.
    #[must_use]
    pub fn pids(&self) -> Vec<u32> {
        self.members.iter().map(|member| member.row.pid).collect()
    }

    /// Lists the processes again and pins every new one that joins a pinned
    /// member (see [`grow`]), pruned by `protected`; nothing is selected
    /// afresh from the root. The pinned members keep the rows they were
    /// selected by, exited or not; none is dropped or pinned twice. The
    /// listing is kept for [`Self::release`].
    pub fn rewalk(&mut self, protected: &[Protected]) {
        let rows = list();
        let members: Vec<Row> = self.members.iter().map(|member| member.row).collect();
        let pids = grow(&rows, &members, protected);
        self.pin(&rows, pids.into_iter());
        self.listed = rows;
    }

    /// Unpins every member the selection from the root over the pinned
    /// members, the snapshot's listing and the last re-walk's listing
    /// leaves out with `protected`
    /// (see [`release`]): fenced, under a fenced row, on the path to one, or
    /// its console host; the root stays unless it is fenced itself.
    pub fn release(&mut self, protected: &[Protected]) {
        let rows: Vec<Row> = self.members.iter().map(|member| member.row).collect();
        let kept: HashSet<u32> = release(&rows, &self.seen, &self.listed, self.root, protected)
            .into_iter()
            .collect();
        self.members.retain(|member| kept.contains(&member.row.pid));
    }

    /// Waits up to `timeout` for the root to exit, answering whether it has.
    #[must_use]
    pub fn wait_root(&self, timeout: Duration) -> bool {
        let Some(root) = self
            .members
            .iter()
            .find(|member| member.row.pid == self.root)
        else {
            return true;
        };
        let millis =
            u32::try_from(timeout.as_millis()).map_or(u32::MAX - 1, |ms| ms.min(u32::MAX - 1));
        // SAFETY: the handle is open with SYNCHRONIZE for the snapshot's life;
        // the timeout is finite.
        (unsafe { WaitForSingleObject(root.handle.0, millis) }) == WAIT_OBJECT_0
    }

    /// Ends every pinned member through its handle, top down, the root only
    /// when `include_root`.
    #[must_use]
    pub fn kill(&self, include_root: bool) -> Counts {
        let mut counts = Counts::default();
        for member in &self.members {
            if member.row.pid == self.root && !include_root {
                continue;
            }
            match member.handle.end() {
                End::Ended => counts.ended += 1,
                End::Gone => counts.gone += 1,
                End::Failed => counts.failed += 1,
            }
        }
        counts
    }

    /// Pins each of `pids` listed in `rows` and not pinned yet, only when
    /// it opens with its listed creation time.
    fn pin(&mut self, rows: &[Row], pids: impl Iterator<Item = u32>) {
        let pinned: HashSet<u32> = self.members.iter().map(|member| member.row.pid).collect();
        let by_pid: HashMap<u32, Row> = rows.iter().map(|row| (row.pid, *row)).collect();
        for pid in pids {
            let Some(row) = by_pid.get(&pid).filter(|_| !pinned.contains(&pid)) else {
                continue;
            };
            if let Some(handle) = Handle::open(pid, PIN_ACCESS)
                && handle.created() == Some(row.created)
            {
                self.members.push(Pinned { row: *row, handle });
            }
        }
    }
}

/// Every live process that opens for a query, with its creation time, its
/// parent and its console host, each read through the handle held while it
/// is read, so a pid reused after the process list was taken is read whole as
/// the new process. A process whose parent or console host cannot be read has
/// no such link.
fn list() -> Vec<Row> {
    let mut pids = Vec::new();
    walk(|entry| pids.push(entry.th32ProcessID));
    let query = nt_query();
    pids.into_iter()
        .filter_map(|pid| {
            let handle = Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            Some(Row {
                pid,
                parent: query.and_then(|query| handle.parent(query)),
                created: handle.created()?,
                console_host: query.and_then(|query| handle.console_host(query)),
                session: None,
            })
        })
        .collect()
}

/// Calls `each` with every entry of a `ToolHelp` process list; nothing when the
/// list cannot be taken.
fn walk(mut each: impl FnMut(&PROCESSENTRY32W)) {
    // SAFETY: plain values in; the returned handle is owned and closed on drop.
    let Ok(list) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return;
    };
    let list = Handle(list);
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..PROCESSENTRY32W::default()
    };
    // SAFETY: the list handle is live; `entry` is a live local with its size set.
    let mut more = unsafe { Process32FirstW(list.0, &raw mut entry) }.is_ok();
    while more {
        each(&entry);
        // SAFETY: as for `Process32FirstW` above.
        more = unsafe { Process32NextW(list.0, &raw mut entry) }.is_ok();
    }
}

/// `NtQueryInformationProcess`, resolved from `ntdll.dll` at run time;
/// `None` when it cannot be found.
fn nt_query() -> Option<NtQueryInformationProcess> {
    // SAFETY: the name is a NUL-terminated literal; ntdll.dll is loaded in
    // every process, so the module handle stays valid.
    let ntdll = unsafe { GetModuleHandleW(w!("ntdll.dll")) }.ok()?;
    // SAFETY: `ntdll` is a loaded module; the name is a NUL-terminated literal.
    let address = unsafe { GetProcAddress(ntdll, s!("NtQueryInformationProcess")) }?;
    // SAFETY: ntdll's `NtQueryInformationProcess` has this signature
    // (winternl.h): a handle, a class, an out buffer, its size, and the
    // written size, returning an NTSTATUS.
    Some(unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueryInformationProcess>(
            address,
        )
    })
}

#[cfg(all(test, windows))]
#[expect(
    clippy::expect_used,
    reason = "the test spawns its rig and opens its processes with expect"
)]
mod tests {
    use std::os::windows::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject};

    use super::*;

    /// The bound on each wait for a member's exit: a hang guard a passing run
    /// never comes near, failing as "hung".
    const HANG_GUARD_MS: u32 = 120_000;

    /// The rig and the pings of it a test pinned; dropping it ends all, the
    /// rig's tree by the root's pid (held by `child`, so never reused) and
    /// each ping through its own handle.
    struct Rig {
        child: Child,
        pings: Vec<Handle>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            for ping in &self.pings {
                let _ = ping.end();
            }
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &self.child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0)
                .status();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// The pids of every running ping.exe.
    fn pings() -> Vec<u32> {
        let mut pings = Vec::new();
        walk(|entry| {
            let len = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case("ping.exe") {
                pings.push(entry.th32ProcessID);
            }
        });
        pings
    }

    /// A ping.exe created after the root, not the root's child, whose parent
    /// has exited and whose console host is a child of the root: the marker
    /// ping the rig's inner `cmd` started with `start /b`.
    fn marker_ping(root: u32, root_created: u64) -> Option<u32> {
        let pings = pings();
        let rows = list();
        let listed = |pid: u32| rows.iter().find(|row| row.pid == pid);
        rows.iter()
            .filter(|row| {
                pings.contains(&row.pid) && row.parent != Some(root) && row.created >= root_created
            })
            .filter(|row| {
                row.parent
                    .and_then(listed)
                    .is_none_or(|parent| parent.created > row.created)
            })
            .find(|row| {
                row.console_host
                    .and_then(listed)
                    .is_some_and(|host| host.parent == Some(root))
            })
            .map(|row| row.pid)
    }

    /// The ping.exe the root itself runs, its child.
    fn child_ping(root: u32, root_created: u64) -> Option<u32> {
        let pings = pings();
        list()
            .iter()
            .find(|row| {
                pings.contains(&row.pid) && row.parent == Some(root) && row.created >= root_created
            })
            .map(|row| row.pid)
    }

    /// What `find` gives once it gives something, failing as "hung" when it
    /// never does.
    fn wait_for(what: &str, find: impl Fn() -> Option<u32>) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(pid) = find() {
                return pid;
            }
            assert!(Instant::now() < deadline, "hung: {what} within 60 s");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A started rig, its marker ping pinned, with the root's creation time
    /// and the marker's pid.
    fn start_rig() -> (Rig, u64, u32) {
        let child = Command::new("cmd.exe")
            .raw_arg(r#"/d /c "cmd /d /c start /b ping -n 600 -w 24741 127.0.0.1 >nul & ping -n 601 127.0.0.1 >nul""#)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .expect("cmd.exe starts");
        let mut rig = Rig {
            child,
            pings: Vec::new(),
        };
        let root = rig.child.id();
        let created = Handle::open(root, PIN_ACCESS)
            .and_then(|handle| handle.created())
            .expect("the root's creation time");
        let marker = wait_for("no marker ping joined the root's console", || {
            marker_ping(root, created)
        });
        rig.pings
            .push(Handle::open(marker, PIN_ACCESS).expect("the marker ping opens"));
        (rig, created, marker)
    }

    #[test]
    fn a_tree_is_pinned_and_ended_with_its_orphan_found_through_its_console_host() {
        let (rig, created, marker) = start_rig();
        let root = rig.child.id();

        assert!(snapshot(root, created + 1, &[]).is_none());
        let tree = snapshot(root, created, &[]).expect("the root is proven");
        assert!(
            tree.pids().contains(&marker),
            "marker {marker} not in {:?}",
            tree.pids()
        );

        let counts = tree.kill(true);
        assert_eq!(counts.failed, 0, "{counts:?}");
        for member in &tree.members {
            // SAFETY: the handle is open with SYNCHRONIZE for the snapshot's life;
            // the wait is only a hang guard.
            let waited = unsafe { WaitForSingleObject(member.handle.0, HANG_GUARD_MS) };
            assert_eq!(
                waited, WAIT_OBJECT_0,
                "hung: member {} still runs after the hang guard",
                member.row.pid
            );
        }
    }

    #[test]
    fn a_protected_childs_console_host_and_the_orphan_on_it_are_left_out() {
        let (mut rig, created, marker) = start_rig();
        let root = rig.child.id();
        let sibling = wait_for("the root started no ping of its own", || {
            child_ping(root, created)
        });
        let ping = Handle::open(sibling, PIN_ACCESS).expect("the root's own ping opens");
        let stamp = ping.created().expect("the ping's creation time");
        rig.pings.push(ping);
        let host = list()
            .iter()
            .find(|row| row.pid == root)
            .and_then(|row| row.console_host)
            .expect("the root's console host");

        let tree = snapshot(root, created, &[(sibling, Some(stamp))]).expect("the root is proven");

        let pids = tree.pids();
        assert!(pids.contains(&root), "root {root} not in {pids:?}");
        assert!(!pids.contains(&sibling), "protected {sibling} in {pids:?}");
        assert!(!pids.contains(&marker), "marker {marker} in {pids:?}");
        assert!(!pids.contains(&host), "console host {host} in {pids:?}");

        assert_eq!(tree.kill(true).failed, 0);
        for member in &tree.members {
            // SAFETY: the handle is open with SYNCHRONIZE for the snapshot's life;
            // the wait is only a hang guard.
            let waited = unsafe { WaitForSingleObject(member.handle.0, HANG_GUARD_MS) };
            assert_eq!(
                waited, WAIT_OBJECT_0,
                "hung: member {} still runs after the hang guard",
                member.row.pid
            );
        }
        for ping in &rig.pings {
            assert!(!ping.exited(), "a ping left out of the tree was ended");
        }
    }
}
