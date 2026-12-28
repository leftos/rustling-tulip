//! An installer asks a running client to quit for the update by setting the
//! named manual-reset event [`update_core::QUIT_FOR_UPDATE_EVENT`]. The
//! client then quits as Restart to update does: no exit dialog, and the
//! daemon and its sessions keep running. A client started while the event is
//! still set, such as the one the update relaunches, waits for it to clear
//! first, so it never quits on a signal meant for the client before it.

use std::time::Duration;

use futures::channel::oneshot;
use gpui::{App, Context, Entity};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::PCWSTR;

use crate::RootView;

/// How often a client that started with the event set looks again for it to
/// clear.
const CLEAR_POLL: Duration = Duration::from_millis(250);

/// Where a client stands on the quit signal, from the reads of the event it
/// has made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum QuitSignal {
    /// No read yet, or every read found the event set: a set counts only
    /// once the event has been seen clear.
    #[default]
    WaitingForClear,
    /// The event was seen clear, so the next set is meant for this client.
    Armed,
    /// The event was set after it was seen clear: the client quits.
    Fired,
}

impl QuitSignal {
    /// Takes one read of the event, `signalled` when it is set; true only on
    /// the read that fires.
    pub(crate) fn observe(&mut self, signalled: bool) -> bool {
        let next = match (*self, signalled) {
            (Self::WaitingForClear, false) => Self::Armed,
            (Self::Armed, true) => Self::Fired,
            (state, _) => state,
        };
        let fired = next == Self::Fired && *self != Self::Fired;
        *self = next;
        fired
    }
}

/// A named manual-reset event, closed on drop.
struct Event(HANDLE);

impl Event {
    /// Creates the manual-reset event `name`, not set, or opens it when it
    /// exists.
    fn create(name: &str) -> windows::core::Result<Self> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated UTF-16 that outlives the call.
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR(wide.as_ptr())) }?;
        Ok(Self(handle))
    }

    /// Whether the event is set, waiting up to `timeout_ms` for it.
    fn signalled(&self, timeout_ms: u32) -> windows::core::Result<bool> {
        // SAFETY: `self.0` is the live event handle this value owns.
        let waited = unsafe { WaitForSingleObject(self.0, timeout_ms) };
        if waited == WAIT_OBJECT_0 {
            Ok(true)
        } else if waited == WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(windows::core::Error::from_win32())
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateEventW`, and this value owns it
        // alone and closes it once.
        if let Err(err) = unsafe { CloseHandle(self.0) } {
            tracing::warn!("update: closing the quit-for-update event: {err}");
        }
    }
}

/// Waits on `event` until it fires for this client, telling `seen` each
/// state the signal moves to.
fn wait_for_quit(event: &Event, mut seen: impl FnMut(QuitSignal)) -> windows::core::Result<()> {
    let mut signal = QuitSignal::default();
    loop {
        let timeout = if signal == QuitSignal::Armed {
            INFINITE
        } else {
            0
        };
        let set = event.signalled(timeout)?;
        let before = signal;
        let fired = signal.observe(set);
        if signal != before {
            seen(signal);
        }
        if fired {
            return Ok(());
        }
        if signal == QuitSignal::WaitingForClear {
            std::thread::sleep(CLEAR_POLL);
        }
    }
}

/// Starts a thread that waits on the event `name` and answers the returned
/// receiver once the signal fires for this client; the receiver ends
/// cancelled when the wait cannot run.
fn listen(name: &str, seen: impl FnMut(QuitSignal) + Send + 'static) -> oneshot::Receiver<()> {
    let (fired, receiver) = oneshot::channel();
    let name = name.to_owned();
    let spawned = std::thread::Builder::new()
        .name("update-quit".to_owned())
        .spawn(move || {
            match Event::create(&name).and_then(|event| wait_for_quit(&event, seen)) {
                // The receiver is gone only when the app is already going.
                Ok(()) => {
                    let _ = fired.send(());
                }
                Err(err) => {
                    tracing::warn!("update: not listening for an installer's quit signal: {err}");
                }
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("update: starting the quit-for-update listener: {err}");
    }
    receiver
}

/// Listens for an installer's quit signal and, when it fires, quits `root`
/// as Restart to update does, keeping the daemon and its sessions running.
pub(crate) fn watch(root: &Entity<RootView>, cx: &mut App) {
    let fired = listen(update_core::QUIT_FOR_UPDATE_EVENT, |state| {
        tracing::debug!(?state, "update: quit-for-update signal");
    });
    let root = root.downgrade();
    cx.spawn(async move |cx| {
        if fired.await.is_err() {
            return;
        }
        if root.update(cx, RootView::on_installer_quit).is_err() {
            tracing::debug!("update: the window closed before the quit signal");
        }
    })
    .detach();
}

impl RootView {
    /// An installer asked this client to quit: it does as Restart to update
    /// does, keeping sessions running. The listener calls this, and the specs
    /// do in its place, since the event is one per login session.
    pub fn on_installer_quit(&mut self, cx: &mut Context<Self>) {
        tracing::info!("update: an installer asked this client to quit; keeping sessions running");
        self.request_quit_for_update(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, QuitSignal, listen};
    use std::time::Duration;
    use windows::Win32::System::Threading::SetEvent;

    /// The state after `reads`, and how many of them fired.
    fn run(reads: &[bool]) -> (QuitSignal, usize) {
        let mut signal = QuitSignal::default();
        let fires = reads.iter().filter(|&&set| signal.observe(set)).count();
        (signal, fires)
    }

    #[test]
    fn a_signal_seen_at_start_is_ignored_until_it_clears() {
        assert_eq!(run(&[true, true, true]), (QuitSignal::WaitingForClear, 0));
        assert_eq!(run(&[true, true, false, true]), (QuitSignal::Fired, 1));
    }

    #[test]
    fn a_signal_after_a_clear_fires_once() {
        assert_eq!(
            run(&[false, true, true, false, true]),
            (QuitSignal::Fired, 1)
        );
    }

    #[test]
    fn no_signal_never_fires() {
        assert_eq!(run(&[false; 5]), (QuitSignal::Armed, 0));
    }

    #[test]
    fn a_real_event_set_after_start_fires() {
        let name = format!(r"Local\rustling-tulip-quit-test-{}", std::process::id());
        let (states_tx, states) = std::sync::mpsc::channel();
        let fired = listen(&name, move |state| {
            let _ = states_tx.send(state);
        });
        let wait = Duration::from_secs(30);
        assert_eq!(states.recv_timeout(wait), Ok(QuitSignal::Armed));
        let event = Event::create(&name);
        assert!(
            event.is_ok(),
            "open the test event: {:?}",
            event.as_ref().err()
        );
        let Ok(event) = event else { return };
        // SAFETY: `event.0` is the live event handle `event` owns.
        let set = unsafe { SetEvent(event.0) };
        assert!(set.is_ok(), "set the test event: {set:?}");
        assert_eq!(states.recv_timeout(wait), Ok(QuitSignal::Fired));
        assert!(
            futures::executor::block_on(fired).is_ok(),
            "the receiver hears the signal"
        );
    }
}
