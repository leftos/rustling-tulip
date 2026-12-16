//! Windows Job-object grouping for the PTY child + descendants.
//!
//! Why this exists: portable-pty's `Child::kill()` translates to
//! `TerminateProcess`, which only kills the immediate child of the
//! `ConPTY`. Anything the agent (or the user's shell) spawned —
//! `node.exe` from `pnpm install`, cargo from a `cargo build`, dev
//! servers, GUI editors opened via `code .` — keeps running with its
//! cwd still pointing inside the worktree. Those open handles wedge
//! the `git worktree remove` / `fs::remove_dir_all` cleanup that
//! runs immediately after.
//!
//! The job-object pattern (used by VS, the GitHub CLI, and most
//! modern launchers) attaches every descendant to one kernel "job"
//! and configures the job to terminate everything when the last
//! handle to it is closed. Stopping a session terminates the job
//! itself, ending the child and every descendant at once. When the
//! tracer exits by any path — normally via the shutdown path, or
//! violently via the daemon killing it — closing the handle fires the
//! kill and takes whatever remains in the tree.
//!
//! Best-effort: every step can fail (insufficient privilege, the
//! child already exited, etc.). On failure the caller logs and
//! proceeds without grouping — the legacy "just `TerminateProcess`
//! the immediate child" behavior is what we had before this module.

use std::io;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
use windows::core::PCWSTR;

/// RAII guard that owns the job-object handle. Drop closes the
/// handle; with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` set, that
/// triggers termination of every process still in the job.
pub struct JobGuard {
    handle: HANDLE,
}

impl Drop for JobGuard {
    fn drop(&mut self) {
        // SAFETY: handle came from CreateJobObjectW and hasn't been
        // closed yet (guard is owned). Failure here is non-actionable;
        // the OS will reap the handle when the process exits anyway.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
    }
}

impl JobGuard {
    /// Terminate every process in the job with exit code `1`, the code a
    /// direct kill gives the child today. The handle stays open until the
    /// guard drops.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: `self.handle` is a live job-object handle owned by this
        // guard; TerminateJobObject takes the handle by value and returns
        // before the processes have exited.
        unsafe { TerminateJobObject(self.handle, 1) }
            .map_err(|e| io::Error::other(format!("TerminateJobObject: {e}")))
    }
}

// Job handles are not Send/Sync by default in the bindings, but a
// HANDLE is just an opaque kernel handle that the OS makes safe to
// pass across threads. The supervisor holds the guard inside a
// long-lived async task, so we manually assert these.
//
// SAFETY: kernel HANDLEs to job objects are usable from any thread —
// CloseHandle, AssignProcessToJobObject, SetInformationJobObject all
// take a HANDLE by value and are documented thread-safe.
unsafe impl Send for JobGuard {}
unsafe impl Sync for JobGuard {}

/// RAII wrapper for a process handle from `OpenProcess`. Used inside
/// [`assign_kill_on_close`] so an early `?` return doesn't leak the
/// transient handle the assignment needed.
struct ChildHandle(HANDLE);

impl Drop for ChildHandle {
    fn drop(&mut self) {
        // SAFETY: handle from OpenProcess, not yet closed.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Create an anonymous job object, configure it with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, open the target process for
/// `SET_QUOTA | TERMINATE` (the rights `AssignProcessToJobObject`
/// requires), and bind it. Returns a [`JobGuard`] that owns the job
/// handle for the rest of the tracer's lifetime.
pub fn assign_kill_on_close(child_pid: u32) -> io::Result<JobGuard> {
    // SAFETY: nullable lpJobAttributes + null lpName → anonymous
    // job. The call returns INVALID_HANDLE_VALUE / 0 on failure;
    // we check via Result conversion below.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
        .map_err(|e| io::Error::other(format!("CreateJobObjectW: {e}")))?;
    let guard = JobGuard { handle: job };

    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    let info_size = u32::try_from(std::mem::size_of_val(&info))
        .map_err(|_| io::Error::other("JOBOBJECT_EXTENDED_LIMIT_INFORMATION too large for u32"))?;
    // SAFETY: info is a stack-allocated valid struct of the documented
    // size; the API copies out of it synchronously.
    unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_mut::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(&mut info).cast(),
            info_size,
        )
        .map_err(|e| io::Error::other(format!("SetInformationJobObject: {e}")))?;
    }

    // SAFETY: OpenProcess returns a handle the caller must close; we
    // wrap it in a small RAII shim (defined above so it precedes
    // statements per Clippy's items_after_statements lint) so an
    // early return doesn't leak it.
    let child_handle =
        unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, child_pid) }
            .map_err(|e| io::Error::other(format!("OpenProcess({child_pid}): {e}")))?;
    let child_handle = ChildHandle(child_handle);

    // SAFETY: both handles are live (guard not yet dropped, ChildHandle
    // owns the child handle and won't drop until the end of this fn).
    unsafe {
        AssignProcessToJobObject(job, child_handle.0)
            .map_err(|e| io::Error::other(format!("AssignProcessToJobObject: {e}")))?;
    }

    Ok(guard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;
    use std::io::Write as _;
    use std::mem::offset_of;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::JobObjects::{
        JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList, QueryInformationJobObject,
    };
    use windows::Win32::System::Threading::{PROCESS_SYNCHRONIZE, WaitForSingleObject};

    /// Hang guard only: a wait that has not seen its condition by then fails.
    const HANG_GUARD: Duration = Duration::from_secs(120);
    const POLL_INTERVAL: Duration = Duration::from_millis(20);
    const MAX_JOB_PIDS: usize = 16;

    /// A process handle opened by the test, closed when dropped.
    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by this test and is closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// Owns the started `cmd.exe` and its job, killing the child and any
    /// descendant when the test leaves early.
    struct TestTree {
        child: Option<Child>,
        job: Option<JobGuard>,
    }

    impl TestTree {
        /// Starts `cmd.exe` with a piped stdin and no command, so it waits at
        /// its prompt until the test writes a command.
        fn spawn() -> io::Result<Self> {
            let child = Command::new("cmd.exe")
                .arg("/k")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            Ok(Self {
                child: Some(child),
                job: None,
            })
        }

        fn pid(&self) -> io::Result<u32> {
            self.child
                .as_ref()
                .map(Child::id)
                .ok_or_else(|| io::Error::other("the child is gone"))
        }

        /// Binds the started child to a kill-on-close job.
        fn bind(&mut self) -> io::Result<()> {
            let job = assign_kill_on_close(self.pid()?)?;
            self.job = Some(job);
            Ok(())
        }

        /// Sends the background-ping command to the waiting `cmd.exe`.
        fn start_background_ping(&mut self) -> io::Result<()> {
            let child = self
                .child
                .as_mut()
                .ok_or_else(|| io::Error::other("the child is gone"))?;
            let stdin = child
                .stdin
                .as_mut()
                .ok_or_else(|| io::Error::other("the child has no stdin pipe"))?;
            stdin.write_all(b"start /b ping -n 600 127.0.0.1 >nul\r\n")?;
            stdin.flush()
        }
    }

    impl Drop for TestTree {
        fn drop(&mut self) {
            if let Some(job) = self.job.as_ref() {
                let _ = job.terminate();
            }
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    /// The pids currently assigned to `job`.
    fn process_ids_in_job(job: &JobGuard) -> io::Result<Vec<u32>> {
        // Two u32 header fields followed by MAX_JOB_PIDS usize entries: on
        // 64-bit Windows the header occupies one usize word.
        let mut storage = vec![0usize; 1 + MAX_JOB_PIDS];
        let size = u32::try_from(storage.len() * std::mem::size_of::<usize>())
            .map_err(|e| io::Error::other(format!("job pid buffer: {e}")))?;
        // SAFETY: storage is aligned for `usize` and holds at least the
        // JOBOBJECT_BASIC_PROCESS_ID_LIST header plus MAX_JOB_PIDS entries;
        // the call fills it synchronously.
        unsafe {
            QueryInformationJobObject(
                Some(job.handle),
                JobObjectBasicProcessIdList,
                storage.as_mut_ptr().cast(),
                size,
                None,
            )
        }
        .map_err(|e| io::Error::other(format!("QueryInformationJobObject: {e}")))?;
        // SAFETY: the call succeeded, so storage holds the documented header.
        let list = unsafe { &*storage.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
        let count = usize::try_from(list.NumberOfProcessIdsInList)
            .map_err(|e| io::Error::other(format!("job pid count: {e}")))?;
        if count > MAX_JOB_PIDS {
            return Err(io::Error::other(format!("job pid list overflow: {count}")));
        }
        // SAFETY: count pids were written at ProcessIdList inside storage,
        // which is alive and big enough for MAX_JOB_PIDS entries.
        let first_pid_word = offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList)
            / std::mem::size_of::<usize>();
        let pids =
            unsafe { std::slice::from_raw_parts(storage.as_ptr().add(first_pid_word), count) };
        pids.iter()
            .map(|&pid| u32::try_from(pid))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| io::Error::other(format!("job pid: {e}")))
    }

    /// Waits for a process other than `child_pid` to join the job.
    fn wait_for_process_in_job(job: &JobGuard, child_pid: u32) -> anyhow::Result<u32> {
        let started = Instant::now();
        loop {
            let pids = process_ids_in_job(job)?;
            if let Some(&pid) = pids.iter().find(|&&pid| pid != child_pid) {
                return Ok(pid);
            }
            anyhow::ensure!(
                started.elapsed() < HANG_GUARD,
                "hung: no process joined the job within {HANG_GUARD:?}; pids {pids:?}"
            );
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    /// Opens `pid` with wait rights.
    fn open_for_wait(pid: u32) -> io::Result<OwnedHandle> {
        // SAFETY: OpenProcess returns a new handle owned by the caller, which
        // OwnedHandle closes.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }
            .map_err(|e| io::Error::other(format!("OpenProcess({pid}): {e}")))?;
        Ok(OwnedHandle(handle))
    }

    /// Waits for `handle` to be signalled under the hang guard.
    fn wait_signalled(handle: HANDLE, what: &str) -> anyhow::Result<()> {
        let timeout_ms = u32::try_from(HANG_GUARD.as_millis())?;
        // SAFETY: handle is a live process handle opened with SYNCHRONIZE.
        let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
        anyhow::ensure!(
            wait.0 == WAIT_OBJECT_0.0,
            "hung: {what} was not signalled within {HANG_GUARD:?} (wait {:#x})",
            wait.0
        );
        Ok(())
    }

    #[test]
    fn terminate_ends_the_child_and_every_descendant_in_the_job() -> anyhow::Result<()> {
        let mut tree = TestTree::spawn()?;
        let child_pid = tree.pid()?;
        tree.bind()?;
        tree.start_background_ping()?;
        let job = tree
            .job
            .as_ref()
            .context("the child was not bound to a job")?;
        let grandchild_pid = wait_for_process_in_job(job, child_pid)?;
        let child_handle = open_for_wait(child_pid)?;
        let grandchild_handle = open_for_wait(grandchild_pid)?;
        job.terminate()?;
        wait_signalled(child_handle.0, "the child")?;
        wait_signalled(grandchild_handle.0, "the grandchild")?;
        drop(tree);
        Ok(())
    }
}
