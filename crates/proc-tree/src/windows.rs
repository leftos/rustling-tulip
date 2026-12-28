//! The Windows side: list processes with their creation times, pin a proven
//! root's tree with open handles, and end it through those handles. A pid is
//! only ever touched through a handle opened while its creation time matched,
//! and a pid cannot be reused while a handle to it is open.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_FILES, FILETIME, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::core::{s, w};

use crate::{
    Counts, Known, Protected, Row, candidates, grow, release_from, remember, select,
    spares_undecided, stamp_matches,
};

/// The rights a member is pinned with: its times, its end, and a wait on it.
const PIN_ACCESS: PROCESS_ACCESS_RIGHTS = PROCESS_ACCESS_RIGHTS(
    PROCESS_QUERY_LIMITED_INFORMATION.0 | PROCESS_TERMINATE.0 | PROCESS_SYNCHRONIZE.0,
);

/// `ProcessConsoleHostProcess`, an undocumented `PROCESSINFOCLASS` value: the
/// value [`console`] decodes.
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

/// `ProcessImageInformation`, an undocumented `PROCESSINFOCLASS` value whose
/// answer is an [`ImageInformation`].
const PROCESS_IMAGE_INFORMATION: u32 = 37;

/// `SECTION_IMAGE_INFORMATION` as ntdll lays it out.
#[repr(C)]
#[derive(Default)]
struct ImageInformation {
    transfer_address: usize,
    zero_bits: u32,
    maximum_stack_size: usize,
    committed_stack_size: usize,
    subsystem: u32,
    subsystem_version: u32,
    operating_system_version: u32,
    image_characteristics: u16,
    dll_characteristics: u16,
    machine: u16,
    image_contains_code: u8,
    image_flags: u8,
    loader_flags: u32,
    image_file_size: u32,
    checksum: u32,
}

/// `IMAGE_SUBSYSTEM_WINDOWS_CUI`: a console program's subsystem.
const CONSOLE_SUBSYSTEM: u32 = 3;

/// The most listings one re-walk takes while a process is a candidate (see
/// [`candidates`]).
const MAX_LISTINGS: usize = 40;

/// How long a re-walk waits before it lists again, for a candidate to record
/// its console host.
const LISTING_GAP: Duration = Duration::from_millis(10);

/// How long after its start a re-walk lists again at the latest, whatever the
/// machine's load.
const REWALK_BACKSTOP: Duration = Duration::from_secs(5);

/// The exit code a member ended here exits with.
const ENDED_EXIT_CODE: u32 = 1;

/// `NtQueryInformationProcess` as `ntdll.dll` exports it.
type NtQueryInformationProcess =
    unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> i32;

/// What a process's console host value says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Console {
    /// Nothing yet: a console program records its host a moment after it
    /// starts. A program of another kind can stay so for good.
    Undecided,
    /// It is on no console.
    None,
    /// The pid of the console host it is on.
    Host(u32),
}

impl Console {
    /// The console host's pid, when the process has recorded one.
    fn host(self) -> Option<u32> {
        match self {
            Self::Host(pid) => Some(pid),
            Self::Undecided | Self::None => None,
        }
    }
}

/// What `value`, a process's `ProcessConsoleHostProcess` answer, says. Its
/// low bit is set once the process has decided; before that the rest is its
/// creator's pid. The two low bits are flags, no part of the host's pid.
fn console(value: usize) -> Console {
    if value & 1 == 0 {
        return Console::Undecided;
    }
    match u32::try_from(value & !3) {
        Ok(pid) if pid != 0 => Console::Host(pid),
        _ => Console::None,
    }
}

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

    /// What the process has recorded of its console host; `None` when the
    /// query fails.
    fn console(&self, query: NtQueryInformationProcess) -> Option<Console> {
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
        (status >= 0).then(|| console(value))
    }

    /// Whether the process runs a console program; `false` when the query
    /// fails.
    fn is_console_program(&self, query: NtQueryInformationProcess) -> bool {
        let mut info = ImageInformation::default();
        let mut written = 0u32;
        let Ok(size) = u32::try_from(size_of::<ImageInformation>()) else {
            return false;
        };
        // SAFETY: the handle is open with query rights; `info` is a live,
        // writable `SECTION_IMAGE_INFORMATION` of `size` bytes and `written`
        // a live local.
        let status = unsafe {
            query(
                self.0,
                PROCESS_IMAGE_INFORMATION,
                (&raw mut info).cast(),
                size,
                &raw mut written,
            )
        };
        status >= 0 && info.subsystem == CONSOLE_SUBSYSTEM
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
    root_created: u64,
    members: Vec<Pinned>,
    /// Every process any listing of the snapshot's life held: links for
    /// [`Self::release`] only, never pinned or ended for being here.
    known: Known,
    /// How many candidates the last re-walk left (see [`candidates`]); 1 when
    /// it failed, 0 before one.
    unsettled: usize,
}

/// The creation `FILETIME` of the process `pid` names, as one number: the
/// stamp [`snapshot`] takes; `None` when it cannot be opened or read. The
/// caller must know the pid is still its process: it holds a handle to it
/// open or has not reaped it.
#[must_use]
pub fn created(pid: u32) -> Option<u64> {
    Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?.created()
}

/// The tree of `root` (see [`select`]) pinned with handles, or `Ok(None)` when
/// `root` cannot be opened or its creation time is not `root_created`.
///
/// Every live process is listed with its parent, creation time and console
/// host, all read through a handle held while they are read (one that cannot
/// be opened is left out). A selected member is kept only when it opens and
/// its creation time still matches.
///
/// # Errors
///
/// When the processes cannot be listed; the error names the call that failed.
pub fn snapshot(
    root: u32,
    root_created: u64,
    protected: &[Protected],
) -> io::Result<Option<Snapshot>> {
    let Some(handle) = Handle::open(root, PIN_ACCESS).filter(|handle| {
        handle
            .created()
            .is_some_and(|created| stamp_matches(created, root_created))
    }) else {
        return Ok(None);
    };
    let mut rows = list()?;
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
            undecided: false,
        });
    rows.retain(|other| other.pid != root);
    rows.push(row);
    let mut tree = Snapshot {
        root,
        root_created,
        members: vec![Pinned { row, handle }],
        known: Known::new(),
        unsettled: 0,
    };
    let pids = select(&rows, root, protected);
    tree.pin(&rows, pids.into_iter().filter(|&pid| pid != root));
    remember(&mut tree.known, &rows);
    Ok(Some(tree))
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
    /// listing is remembered for [`Self::release`].
    ///
    /// While a listing holds candidates (see [`candidates`]), or a row spared
    /// with every console for being undecided (see [`select`]), it lists again,
    /// up to [`MAX_LISTINGS`] times, [`LISTING_GAP`] apart, and no more once
    /// [`REWALK_BACKSTOP`] has passed. A candidate is never pinned for being
    /// one; those left are counted by [`Self::kill`]. A spared row still
    /// undecided then is not: it is left alone, not lost.
    ///
    /// # Errors
    ///
    /// When the processes cannot be listed; the error names the call that
    /// failed. The members and the last listing stay as they were, and
    /// [`Self::kill`] counts one unsettled process.
    pub fn rewalk(&mut self, protected: &[Protected]) -> io::Result<()> {
        self.rewalk_with(protected, || std::thread::sleep(LISTING_GAP))
    }

    /// [`Self::rewalk`] with `between` run between two listings.
    fn rewalk_with(
        &mut self,
        protected: &[Protected],
        mut between: impl FnMut(),
    ) -> io::Result<()> {
        let started = Instant::now();
        let mut listings = 0;
        loop {
            let mut awaited = false;
            let left = list().map(|rows| {
                let members: Vec<Row> = self.members.iter().map(|member| member.row).collect();
                awaited = spares_undecided(&rows, &members, protected);
                self.take_listing(&rows, protected)
            });
            self.unsettled = unsettled_after(&left);
            left?;
            listings += 1;
            if (self.unsettled == 0 && !awaited)
                || listings >= MAX_LISTINGS
                || started.elapsed() >= REWALK_BACKSTOP
            {
                return Ok(());
            }
            between();
        }
    }

    /// One listing of a re-walk, `rows`: pins what joins the pinned members and
    /// answers how many candidates are left.
    fn take_listing(&mut self, rows: &[Row], protected: &[Protected]) -> usize {
        let members: Vec<Row> = self.members.iter().map(|member| member.row).collect();
        let pids = grow(rows, &members, protected);
        self.pin(rows, pids.into_iter());
        remember(&mut self.known, rows);
        let members: Vec<Row> = self.members.iter().map(|member| member.row).collect();
        candidates(rows, self.root_created, &members, protected).len()
    }

    /// Unpins every member the selection from the root over every process
    /// listed so far leaves out with `protected`
    /// (see [`release_from`]): fenced, under a fenced row, on the path to one, or
    /// its console host; the root stays unless it is fenced itself.
    ///
    /// Once pinned, a process leaves the tree only because a protected
    /// process claims it, never because a row that linked it is gone.
    pub fn release(&mut self, protected: &[Protected]) {
        let rows: Vec<Row> = self.members.iter().map(|member| member.row).collect();
        let kept: HashSet<u32> = release_from(&rows, &self.known, self.root, protected)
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
    /// when `include_root`. What the last re-walk left unsettled is counted
    /// too, and is not ended.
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
        counts.with_unsettled(self.unsettled)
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

/// How many processes a re-walk's listing leaves unsettled: the candidates it
/// answered, or one when it failed, since what it would have found is unknown.
fn unsettled_after(left: &io::Result<usize>) -> usize {
    left.as_ref().map_or(1, |&left| left)
}

/// Every live process that opens for a query, with its creation time, its
/// parent, its console host and whether it is a console program still
/// undecided about one, each read through the handle held while it
/// is read, so a pid reused after the process list was taken is read whole as
/// the new process. A process whose parent or console host cannot be read has
/// no such link. An error when the process list cannot be read whole.
fn list() -> io::Result<Vec<Row>> {
    let mut pids = Vec::new();
    walk(|entry| pids.push(entry.th32ProcessID))?;
    let query = nt_query();
    let rows = pids
        .into_iter()
        .filter_map(|pid| {
            let handle = Handle::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            let console = query.and_then(|query| handle.console(query));
            Some(Row {
                pid,
                parent: query.and_then(|query| handle.parent(query)),
                created: handle.created()?,
                console_host: console.and_then(Console::host),
                session: None,
                undecided: console == Some(Console::Undecided)
                    && query.is_some_and(|query| handle.is_console_program(query)),
            })
        })
        .collect();
    Ok(rows)
}

/// Calls `each` with every entry of a `ToolHelp` process list; an error naming
/// the call that failed when the list cannot be taken or read to its end.
fn walk(mut each: impl FnMut(&PROCESSENTRY32W)) -> io::Result<()> {
    // SAFETY: plain values in; the returned handle is owned and closed on drop.
    let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|err| failed_call("CreateToolhelp32Snapshot", &err))?;
    let list = Handle(list);
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..PROCESSENTRY32W::default()
    };
    // SAFETY: the list handle is live; `entry` is a live local with its size set.
    unsafe { Process32FirstW(list.0, &raw mut entry) }
        .map_err(|err| failed_call("Process32FirstW", &err))?;
    loop {
        each(&entry);
        // SAFETY: as for `Process32FirstW` above.
        match unsafe { Process32NextW(list.0, &raw mut entry) } {
            Ok(()) => {}
            Err(err) if err.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(()),
            Err(err) => return Err(failed_call("Process32NextW", &err)),
        }
    }
}

/// The error of the Windows call named `call`.
fn failed_call(call: &str, err: &windows::core::Error) -> io::Error {
    io::Error::other(format!("{call} failed: {err}"))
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
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::windows::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
        WaitForSingleObject,
    };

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

    /// The tree of `root`, which must still be the process created at
    /// `created`.
    fn proven(root: u32, created: u64, protected: &[Protected]) -> Snapshot {
        snapshot(root, created, protected)
            .expect("the process list")
            .expect("the root is proven")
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
        })
        .expect("the process list");
        pings
    }

    /// A ping.exe created after the root, not the root's child, whose parent
    /// has exited and whose console host is a child of the root: the marker
    /// ping the rig's inner `cmd` started with `start /b`.
    fn marker_ping(root: u32, root_created: u64) -> Option<u32> {
        let pings = pings();
        let rows = list().expect("the process list");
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
            .expect("the process list")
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

    /// How many members a kill failed to end. After a re-walk `failed` counts
    /// the unsettled too, and those can be any program that has just started
    /// on this machine, another job's included.
    fn members_failed(counts: Counts) -> usize {
        counts.failed - counts.unsettled
    }

    /// What the helper process prints before its leaf's pid.
    const LEAF: &str = "leaf=";

    /// The helper process's test, by its full name.
    const HELPER_TEST: &str = "windows::tests::helper_parent_that_exits_before_its_leaf_runs";

    /// Set for the helper process only, so a run of every ignored test leaves
    /// no process behind.
    const HELPER: &str = "PROC_TREE_TEST_HELPER";

    #[test]
    #[ignore = "a helper process of suspended_orphan, which starts it with HELPER set"]
    #[expect(
        clippy::zombie_processes,
        reason = "the leaf must outlive this process; the test that started it ends the leaf"
    )]
    fn helper_parent_that_exits_before_its_leaf_runs() {
        if std::env::var_os(HELPER).is_none() {
            return;
        }
        let leaf = Command::new("ping.exe")
            .args(["-n", "601", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_SUSPENDED.0)
            .spawn()
            .expect("the leaf is created");
        writeln!(std::io::stdout(), "\n{LEAF}{}", leaf.id()).expect("the leaf is named");
    }

    /// A root whose console holds a leaf created suspended by a process that
    /// has exited: the rig with the leaf pinned, the root's creation time and
    /// the leaf's pid.
    fn suspended_orphan() -> (Rig, u64, u32) {
        let exe = std::env::current_exe().expect("the test binary's path");
        let child = Command::new("cmd.exe")
            .raw_arg(format!(
                r#"/d /c ""{}" --exact {HELPER_TEST} --ignored --nocapture & echo parent-exited& ping -n 601 127.0.0.1 >nul""#,
                exe.display()
            ))
            .env(HELPER, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .expect("cmd.exe starts");
        let mut rig = Rig {
            child,
            pings: Vec::new(),
        };
        let mut lines = BufReader::new(rig.child.stdout.take().expect("the root's output"))
            .lines()
            .map(|line| line.expect("a line of text"));
        let leaf: u32 = lines
            .find_map(|line| line.strip_prefix(LEAF)?.trim().parse().ok())
            .expect("the helper names the leaf");
        rig.pings
            .push(Handle::open(leaf, PIN_ACCESS).expect("the leaf opens"));
        assert!(
            lines.any(|line| line.trim() == "parent-exited"),
            "the leaf's parent exited"
        );
        let root = rig.child.id();
        let created = Handle::open(root, PIN_ACCESS)
            .and_then(|handle| handle.created())
            .expect("the root's creation time");
        (rig, created, leaf)
    }

    /// An orphan that has not recorded a console host yet has no link to the
    /// tree. A Stop that ends without it must say so, never report a whole
    /// kill. The leaf is created suspended, so it stays undecided for as long
    /// as the Stop looks.
    #[test]
    fn an_orphan_with_no_console_decision_yet_is_never_a_whole_stop() {
        let (rig, created, leaf) = suspended_orphan();
        let mut tree = proven(rig.child.id(), created, &[]);
        let first = tree.kill(true);
        tree.rewalk(&[]).expect("the process list");
        tree.release(&[]);
        let second = tree.kill(true);

        assert_eq!(first.failed, 0, "{first:?}");
        assert!(!rig.pings[0].exited(), "the suspended leaf was not ended");
        assert_eq!(
            second.failed, 1,
            "leaf {leaf} still exists and the Stop reports {second:?}"
        );
    }

    #[test]
    fn a_console_value_is_undecided_until_its_low_bit_is_set() {
        assert_eq!(console(0), Console::Undecided);
        assert_eq!(console(0x0001_2994), Console::Undecided);
        assert_eq!(console(0x0001_2994 | 2), Console::Undecided);
        assert_eq!(console(1), Console::None);
        assert_eq!(console(0x0001_2994 | 1), Console::Host(0x0001_2994));
        assert_eq!(console(0x0001_2994 | 3), Console::Host(0x0001_2994));
    }

    /// The marker ping stands for a child whose starter was listed once,
    /// exited before it could be pinned, and is in no later listing.
    #[test]
    fn a_member_whose_starter_was_listed_once_and_never_pinned_is_ended() {
        const STARTER: u32 = 0xFFFF_FFF0;
        let (rig, created, marker) = start_rig();
        let mut tree = proven(rig.child.id(), created, &[]);
        let root = tree.members[0].row;
        tree.members.truncate(1);
        tree.known.clear();
        remember(&mut tree.known, &[root]);
        let starter = Row {
            pid: STARTER,
            parent: Some(root.pid),
            console_host: None,
            ..root
        };
        let child = Row {
            pid: marker,
            parent: Some(STARTER),
            created: rig.pings[0].created().expect("the ping's creation time"),
            console_host: None,
            session: None,
            undecided: true,
        };

        tree.take_listing(&[root, starter, child], &[]);
        assert_eq!(tree.pids(), [root.pid, marker]);
        tree.take_listing(&[root, child], &[]);
        tree.release(&[]);

        assert_eq!(tree.pids(), [root.pid, marker]);
        // The root is left to the rig, which ends what the test's rows leave out.
        let counts = tree.kill(false);
        assert_eq!((counts.ended, counts.failed), (1, 0), "{counts:?}");
    }

    #[test]
    fn a_failed_listing_leaves_one_process_unsettled() {
        assert_eq!(unsettled_after(&Ok(0)), 0);
        assert_eq!(unsettled_after(&Ok(2)), 2);
        let failed = failed_call("Process32NextW", &windows::core::Error::empty());
        assert!(failed.to_string().starts_with("Process32NextW failed"));
        assert_eq!(unsettled_after(&Err(failed)), 1);
    }

    #[test]
    fn an_orphan_that_records_its_host_between_two_listings_is_ended() {
        let (rig, created, leaf) = suspended_orphan();
        let mut tree = proven(rig.child.id(), created, &[]);
        let host = tree.members[0].row.console_host;
        assert!(host.is_some(), "the root's console host");
        let mut resumed = false;
        tree.rewalk_with(&[], || {
            if !std::mem::replace(&mut resumed, true) {
                resume(leaf);
                wait_for("the leaf recorded no console host", || {
                    let console = rig.pings[0].console(nt_query()?)?;
                    console.host().filter(|&pid| Some(pid) == host)
                });
            }
        })
        .expect("the process list");
        assert!(tree.pids().contains(&leaf), "the leaf joined the tree");
        let counts = tree.kill(true);
        assert_eq!(members_failed(counts), 0, "{counts:?}");
    }

    /// Lets the suspended process `pid` run.
    fn resume(pid: u32) {
        let mut entry = THREADENTRY32 {
            dwSize: u32::try_from(size_of::<THREADENTRY32>()).expect("a small size"),
            ..THREADENTRY32::default()
        };
        // SAFETY: plain values in; each handle is owned and closed on drop,
        // and `entry` is a live local with its size set.
        unsafe {
            let threads =
                Handle(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).expect("the thread list"));
            let mut more = Thread32First(threads.0, &raw mut entry);
            while more.is_ok() && entry.th32OwnerProcessID != pid {
                more = Thread32Next(threads.0, &raw mut entry);
            }
            more.expect("the leaf's only thread");
            let thread = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID);
            let thread = Handle(thread.expect("the leaf's thread opens"));
            assert_eq!(ResumeThread(thread.0), 1, "the leaf was suspended once");
        }
    }

    #[test]
    fn a_tree_is_pinned_and_ended_with_its_orphan_found_through_its_console_host() {
        let (rig, created, marker) = start_rig();
        let root = rig.child.id();

        let unproven = snapshot(root, created + 1, &[]).expect("the process list");
        assert!(unproven.is_none());
        let tree = proven(root, created, &[]);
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

    /// The helper root's test, by its full name.
    const ROOT_HELPER_TEST: &str = "windows::tests::helper_root_that_holds_a_suspended_child";

    /// The value of HELPER that gives the suspended child a console of its own.
    const OWN_CONSOLE: &str = "own-console";

    #[test]
    #[ignore = "a helper process of holding_rig, which starts it with HELPER set"]
    fn helper_root_that_holds_a_suspended_child() {
        let Some(console) = std::env::var_os(HELPER) else {
            return;
        };
        let flags = if console == OWN_CONSOLE {
            CREATE_SUSPENDED | CREATE_NO_WINDOW
        } else {
            CREATE_SUSPENDED
        };
        Command::new("cmd.exe")
            .raw_arg("/d /c start /b ping -n 600 -w 24741 127.0.0.1 >nul")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("the marker is started");
        let mut leaf = Command::new("ping.exe")
            .args(["-n", "601", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags.0)
            .spawn()
            .expect("the leaf is created");
        writeln!(std::io::stdout(), "\n{LEAF}{}", leaf.id()).expect("the leaf is named");
        // Stays the leaf's live parent until the test ends the leaf.
        leaf.wait().expect("the leaf is waited on");
    }

    /// A root with an orphan marker ping on its console and a child created
    /// suspended, on the console `console` names: the rig with that child and
    /// the marker pinned, in that order, the root's creation time, the child's
    /// pid and the marker's.
    fn holding_rig(console: &str) -> (Rig, u64, u32, u32) {
        let child = Command::new(std::env::current_exe().expect("the test binary's path"))
            .args(["--exact", ROOT_HELPER_TEST, "--ignored", "--nocapture"])
            .env(HELPER, console)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .expect("the helper root starts");
        let mut rig = Rig {
            child,
            pings: Vec::new(),
        };
        let leaf: u32 = BufReader::new(rig.child.stdout.take().expect("the root's output"))
            .lines()
            .map(|line| line.expect("a line of text"))
            .find_map(|line| line.strip_prefix(LEAF)?.trim().parse().ok())
            .expect("the helper names the leaf");
        rig.pings
            .push(Handle::open(leaf, PIN_ACCESS).expect("the leaf opens"));
        let root = rig.child.id();
        let created = Handle::open(root, PIN_ACCESS)
            .and_then(|handle| handle.created())
            .expect("the root's creation time");
        let marker = wait_for("no marker ping joined the root's console", || {
            marker_ping(root, created)
        });
        rig.pings
            .push(Handle::open(marker, PIN_ACCESS).expect("the marker ping opens"));
        (rig, created, leaf, marker)
    }

    /// The row the latest listing gives `pid`.
    fn listed(pid: u32) -> Row {
        list()
            .expect("the process list")
            .into_iter()
            .find(|row| row.pid == pid)
            .expect("the process is listed")
    }

    #[test]
    fn a_protected_child_with_no_console_decision_yet_spares_the_roots_console() {
        let (rig, created, leaf, marker) = holding_rig("shared");
        let root = rig.child.id();
        let host = listed(root).console_host.expect("the root's console host");
        let host_handle = Handle::open(host, PIN_ACCESS).expect("the console host opens");
        assert!(listed(leaf).undecided, "the suspended leaf is undecided");
        let spared = [(leaf, rig.pings[0].created())];

        let mut tree = proven(root, created, &spared);
        tree.rewalk(&spared).expect("the process list");
        tree.release(&spared);

        let pids = tree.pids();
        assert!(!pids.contains(&leaf), "protected {leaf} in {pids:?}");
        assert!(!pids.contains(&marker), "marker {marker} in {pids:?}");
        assert!(!pids.contains(&host), "console host {host} in {pids:?}");
        let counts = tree.kill(true);
        assert_eq!(members_failed(counts), 0, "{counts:?}");
        assert!(!host_handle.exited(), "the console host was ended");
        for ping in &rig.pings {
            assert!(!ping.exited(), "a ping left out of the tree was ended");
        }
    }

    #[test]
    fn a_protected_child_that_records_another_console_between_two_listings_spares_no_more() {
        let (rig, created, leaf, marker) = holding_rig(OWN_CONSOLE);
        let root = rig.child.id();
        let host = listed(root).console_host.expect("the root's console host");
        assert!(listed(leaf).undecided, "the suspended leaf is undecided");
        let spared = [(leaf, rig.pings[0].created())];
        let mut tree = proven(root, created, &spared);
        let mut resumed = false;

        tree.rewalk_with(&spared, || {
            if !std::mem::replace(&mut resumed, true) {
                resume(leaf);
                wait_for("the leaf recorded no console host", || {
                    let console = rig.pings[0].console(nt_query()?)?;
                    console.host().filter(|&pid| pid != host)
                });
            }
        })
        .expect("the process list");
        tree.release(&spared);

        let pids = tree.pids();
        assert!(pids.contains(&marker), "marker {marker} not in {pids:?}");
        assert!(!pids.contains(&leaf), "protected {leaf} in {pids:?}");
        let counts = tree.kill(true);
        assert_eq!(members_failed(counts), 0, "{counts:?}");
        // SAFETY: the handle is open with SYNCHRONIZE for the rig's life; the
        // wait is only a hang guard.
        let waited = unsafe { WaitForSingleObject(rig.pings[1].0, HANG_GUARD_MS) };
        assert_eq!(waited, WAIT_OBJECT_0, "hung: the marker still runs");
        assert!(!rig.pings[0].exited(), "the protected leaf was ended");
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
            .expect("the process list")
            .iter()
            .find(|row| row.pid == root)
            .and_then(|row| row.console_host)
            .expect("the root's console host");

        let tree = proven(root, created, &[(sibling, Some(stamp))]);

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
