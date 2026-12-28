//! The process at the other end of a control connection: how a relay that gives
//! its listener away watches that process and, when the handover fails, ends it.

pub(super) use system::Peer;

use std::time::Duration;

/// How often a process is looked at while its end is awaited.
const POLL: Duration = Duration::from_millis(20);

impl Peer {
    /// Waits until the process has ended.
    pub(super) async fn ended(&self) {
        while !self.has_ended() {
            tokio::time::sleep(POLL).await;
        }
    }
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };

    /// A process, held by a handle, so its id cannot come to mean another one.
    pub(in crate::relay) struct Peer(OwnedHandle);

    impl Peer {
        /// Opens the process `pid` with the right to wait for it and to end it.
        pub(in crate::relay) fn open(pid: u32) -> io::Result<Self> {
            // SAFETY: plain values in; the returned handle is owned below.
            let handle =
                unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) }?;
            // SAFETY: the call above returned this handle to us alone.
            Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
        }

        fn handle(&self) -> HANDLE {
            HANDLE(self.0.as_raw_handle())
        }

        /// Whether the process has ended; `false` when the system cannot tell.
        pub(in crate::relay) fn has_ended(&self) -> bool {
            // SAFETY: the handle is open with the right to wait, and a zero
            // timeout only reads the state.
            (unsafe { WaitForSingleObject(self.handle(), 0) }) == WAIT_OBJECT_0
        }

        /// Asks the system to end the process. `Ok` means that it runs no more
        /// code, though its end may still take a moment.
        pub(in crate::relay) fn kill(&self) -> io::Result<()> {
            // SAFETY: the handle is open with the right to end the process.
            unsafe { TerminateProcess(self.handle(), 1) }?;
            Ok(())
        }
    }
}

#[cfg(unix)]
mod system {
    use std::io;
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

    /// A process, known by its id and start time: the id alone could come to
    /// mean another one.
    pub(in crate::relay) struct Peer {
        pid: libc::pid_t,
        start_time: u64,
    }

    impl Peer {
        /// Finds the process `pid` and checks that this one may end it.
        pub(in crate::relay) fn open(pid: u32) -> io::Result<Self> {
            let id = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
            let peer = Self {
                pid: id,
                start_time: look_up(id)
                    .filter(|entry| entry.start_time != 0 && !entry.is_zombie)
                    .ok_or(io::ErrorKind::NotFound)?
                    .start_time,
            };
            peer.signal(0)?;
            Ok(peer)
        }

        /// Whether the process has ended; `false` when the system cannot tell. A
        /// zombie has: whoever started it may never collect it.
        pub(in crate::relay) fn has_ended(&self) -> bool {
            is_over(self.start_time, look_up(self.pid), is_gone(self.pid))
        }

        /// Asks the system to end the process. `Ok` means that it runs no more
        /// code, though its end may still take a moment.
        pub(in crate::relay) fn kill(&self) -> io::Result<()> {
            // Without a matching entry the id may be another process's by now.
            let entry = look_up(self.pid).filter(|entry| !entry.is_zombie);
            if entry.is_none_or(|entry| entry.start_time != self.start_time) {
                return Err(io::ErrorKind::NotFound.into());
            }
            self.signal(libc::SIGKILL)
        }

        fn signal(&self, signal: libc::c_int) -> io::Result<()> {
            // SAFETY: the call only takes two numbers.
            if unsafe { libc::kill(self.pid, signal) } == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// What the system's list of processes says of one.
    #[derive(Clone, Copy)]
    struct Entry {
        start_time: u64,
        is_zombie: bool,
    }

    /// Whether the process that started at `start_time` has ended.
    ///
    /// Only what the system states counts: that no such process exists
    /// (`is_gone`), or that the one it lists is a zombie or another one that got
    /// the id. A list that could not be read has no entry for a process that
    /// runs, and a start time that could not be read is 0.
    fn is_over(start_time: u64, seen: Option<Entry>, is_gone: bool) -> bool {
        let is_another = |seen: Entry| seen.start_time != 0 && seen.start_time != start_time;
        is_gone || seen.is_some_and(|seen| seen.is_zombie || is_another(seen))
    }

    /// Whether the system says that no process `pid` exists. Unlike a signal,
    /// which macOS still takes for a zombie, this finds none there.
    fn is_gone(pid: libc::pid_t) -> bool {
        // SAFETY: the call only takes a number.
        let session = unsafe { libc::getsid(pid) };
        session == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    /// The entry of the process `pid`; `None` when there is none or the list
    /// could not be read.
    fn look_up(pid: libc::pid_t) -> Option<Entry> {
        let pid = Pid::from_u32(u32::try_from(pid).ok()?);
        let mut system = System::new();
        let only = [pid];
        let which = ProcessesToUpdate::Some(&only);
        system.refresh_processes_specifics(which, true, ProcessRefreshKind::new());
        let process = system.process(pid)?;
        Some(Entry {
            start_time: process.start_time(),
            is_zombie: process.status() == ProcessStatus::Zombie,
        })
    }

    #[cfg(test)]
    #[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
    mod tests {
        use super::*;

        #[test]
        fn only_what_the_system_says_makes_a_process_ended() {
            let entry = |start_time, is_zombie| {
                Some(Entry {
                    start_time,
                    is_zombie,
                })
            };
            for (seen, is_gone, ended) in [
                (entry(7, false), false, false),
                (None, false, false),
                (None, true, true),
                (entry(7, true), false, true),
                (entry(8, false), false, true),
                // The system could not read when it started.
                (entry(0, false), false, false),
            ] {
                let seen_as = seen.map(|entry| (entry.start_time, entry.is_zombie));
                assert_eq!(is_over(7, seen, is_gone), ended, "{seen_as:?} {is_gone}");
            }
        }

        #[test]
        fn a_process_that_nobody_collected_is_known_to_have_ended() {
            let mut child = std::process::Command::new("cat")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .expect("start a process");
            let pid = libc::pid_t::try_from(child.id()).expect("a process id");
            assert!(!is_gone(pid));
            drop(child.stdin.take());
            // Waits for its end and leaves it uncollected.
            let mut info: libc::siginfo_t = unsafe_zeroed();
            let id = libc::id_t::try_from(pid).expect("a process id");
            // SAFETY: `info` is writable for the call.
            let waited = unsafe {
                libc::waitid(
                    libc::P_PID,
                    id,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            assert_eq!(waited, 0, "wait for the process");
            // SAFETY: signal 0 is only a question.
            let answers = unsafe { libc::kill(pid, 0) } == 0;
            assert!(answers, "a zombie still has its id");
            // macOS has no session for a zombie, Linux lists it as one.
            if cfg!(target_os = "macos") {
                assert!(is_gone(pid));
            }
            let start_time = look_up(pid).map_or(0, |entry| entry.start_time);
            assert!(is_over(start_time, look_up(pid), is_gone(pid)));
            child.wait().expect("collect the process");
        }

        fn unsafe_zeroed() -> libc::siginfo_t {
            // SAFETY: `siginfo_t` is plain data for which zeroes are valid.
            unsafe { std::mem::zeroed() }
        }
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    /// A process that runs until it is ended, which dropping this does.
    struct Idle(Child);

    impl Idle {
        fn start() -> Self {
            let mut command = if cfg!(windows) {
                Command::new("cmd")
            } else {
                Command::new("cat")
            };
            // Both read their standard input until its end, which stays open.
            let child = command.stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
            Self(child.expect("start a process"))
        }
    }

    impl Drop for Idle {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[tokio::test]
    async fn an_ended_process_that_nobody_collected_has_ended() {
        let idle = Idle::start();
        let peer = Peer::open(idle.0.id()).expect("open the process");
        assert!(!peer.has_ended());

        peer.kill().expect("end the process");

        // On Unix it stays a zombie for as long as `idle` is not waited for.
        peer.ended().await;
        assert!(peer.kill().is_err(), "nothing is left to end");
    }

    #[test]
    fn a_process_that_is_gone_cannot_be_opened() {
        let mut idle = Idle::start();
        let pid = idle.0.id();
        let held = Peer::open(pid).expect("open the process");
        idle.0.kill().expect("end the process");
        idle.0.wait().expect("collect the process");
        assert!(held.has_ended());
        #[cfg(unix)]
        assert!(Peer::open(pid).is_err());
    }
}
