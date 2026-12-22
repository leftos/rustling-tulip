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

/// The tree of `root` (see [`select`]) pinned with handles, or `None` when
/// `root` cannot be opened or its creation time is not `root_created`.
///
/// Every live process is listed with its parent and creation time, both read
/// through a handle held while they are read (one that cannot be opened is
/// left out); an orphan, a process whose parent is not listed or was created
/// after it, also gets its console host. A selected member is kept only when
/// it opens and its creation time still matches.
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
    /// (see [`release`]): fenced, under a fenced row, or on the path to one;
    /// the root stays unless it is fenced itself.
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
/// parent and, for an orphan, its console host, each read through the handle
/// held while it is read, so a pid reused after the process list was taken
/// is read whole as the new process. A process whose parent cannot be read
/// has no parent link.
fn list() -> Vec<Row> {
    let mut pids = Vec::new();
    walk(|entry| pids.push(entry.th32ProcessID));
    let query = nt_query();
    let opened: Vec<(Row, Handle)> = pids
        .into_iter()
        .filter_map(|pid| {
            let handle = Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            let created = handle.created()?;
            let row = Row {
                pid,
                parent: query.and_then(|query| handle.parent(query)),
                created,
                console_host: None,
                session: None,
            };
            Some((row, handle))
        })
        .collect();
    let created: HashMap<u32, u64> = opened
        .iter()
        .map(|(row, _)| (row.pid, row.created))
        .collect();
    opened
        .into_iter()
        .map(|(mut row, handle)| {
            let orphan = row
                .parent
                .and_then(|parent| created.get(&parent))
                .is_none_or(|&stamp| stamp > row.created);
            if orphan && let Some(query) = query {
                row.console_host = handle.console_host(query);
            }
            row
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

    /// The rig and the marker ping it leaves behind; dropping it ends both,
    /// the rig's tree by the root's pid (held by `child`, so never reused)
    /// and the marker through its own handle.
    struct Rig {
        child: Child,
        marker: Option<Handle>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            if let Some(marker) = &self.marker {
                let _ = marker.end();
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

    /// A ping.exe created after the root, not the root's child, whose parent
    /// has exited and whose console host is a child of the root: the marker
    /// ping the rig's inner `cmd` started with `start /b`.
    fn marker_ping(root: u32, root_created: u64) -> Option<u32> {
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
        let rows = list();
        let parent_of = |pid: u32| {
            rows.iter()
                .find(|row| row.pid == pid)
                .and_then(|row| row.parent)
        };
        rows.iter()
            .filter(|row| {
                pings.contains(&row.pid) && row.parent != Some(root) && row.created >= root_created
            })
            .find(|row| {
                row.console_host
                    .is_some_and(|host| parent_of(host) == Some(root))
            })
            .map(|row| row.pid)
    }

    #[test]
    fn a_tree_is_pinned_and_ended_with_its_orphan_found_through_its_console_host() {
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
            marker: None,
        };
        let root = rig.child.id();
        let created = Handle::open(root, PIN_ACCESS)
            .and_then(|handle| handle.created())
            .expect("the root's creation time");
        let deadline = Instant::now() + Duration::from_secs(60);
        let marker = loop {
            if let Some(pid) = marker_ping(root, created) {
                break pid;
            }
            assert!(
                Instant::now() < deadline,
                "hung: no marker ping joined the root's console within 60 s"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        rig.marker = Some(Handle::open(marker, PIN_ACCESS).expect("the marker ping opens"));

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
}
