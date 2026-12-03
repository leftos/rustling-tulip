//! The usage scan task: one task per hub, beside the poll driver, that has
//! the account service scan the agent's records into its hourly usage
//! weights ([`agent_api::AccountsService::scan_usage`]) once at start and
//! then every [`USAGE_SCAN_EVERY`], whether or not a client is connected.
//!
//! Each scan runs on a blocking thread and is awaited before the next, so one
//! scan runs at a time. A failed scan is warned of once per run of failures.
//! When the shutdown watch flips the task ends, leaving a scan in flight to
//! finish on its thread: its files are written atomically.

use super::SharedAccounts;
use agent_api::AccountsError;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};

/// The wait between two usage scans.
pub(crate) const USAGE_SCAN_EVERY: Duration = Duration::from_secs(300);

/// Start the usage scan of `service` for the daemon's life; it ends when
/// `shutdown` flips.
pub(crate) fn spawn(
    service: SharedAccounts,
    shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(run(service, shutdown))
}

async fn run(service: SharedAccounts, mut shutdown: watch::Receiver<bool>) {
    let mut ticks = tokio::time::interval(USAGE_SCAN_EVERY);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    // Whether the last scan failed, so a run of failures warns once.
    let mut failing = false;
    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => break,
            _ = ticks.tick() => {}
        }
        let scanning = Arc::clone(&service);
        let joined = tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => break,
            joined = tokio::task::spawn_blocking(move || scanning.scan_usage()) => joined,
        };
        let scanned = joined.unwrap_or_else(|err| {
            Err(AccountsError::new(format!("the usage scan stopped: {err}")))
        });
        match scanned {
            Ok(read) => {
                if failing {
                    info!("the usage scan runs again");
                    failing = false;
                }
                debug!(lines = read.lines, files = read.files, "the usage scan ran");
            }
            Err(err) => {
                if !failing {
                    warn!(%err, "the usage scan failed; it is tried again every five minutes");
                    failing = true;
                }
            }
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use agent_api::accounts::UsageScan;
    use agent_api::{AccountsService, AccountsSnapshot, PollReport, PollScope};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;

    /// A step-count guard on a paused clock, far past any passing wait.
    const GUARD: Duration = Duration::from_hours(7 * 24);

    /// A wait far past any scan the tests schedule.
    const A_DAY: Duration = Duration::from_hours(24);

    /// An account service that counts its usage scans and signals each one.
    struct Counting {
        scans: AtomicUsize,
        signal: mpsc::UnboundedSender<()>,
    }

    impl AccountsService for Counting {
        fn snapshot(&self) -> Result<AccountsSnapshot, AccountsError> {
            Ok(AccountsSnapshot::default())
        }

        fn poll(&self, _scope: PollScope) -> Result<PollReport, AccountsError> {
            Ok(PollReport::default())
        }

        fn begin_shutdown(&self, _bound: Duration) -> bool {
            true
        }

        fn scan_usage(&self) -> Result<UsageScan, AccountsError> {
            self.scans.fetch_add(1, Ordering::SeqCst);
            let _ = self.signal.send(());
            Ok(UsageScan::default())
        }
    }

    struct Rig {
        fake: Arc<Counting>,
        calls: mpsc::UnboundedReceiver<()>,
        shutdown: watch::Sender<bool>,
        task: tokio::task::JoinHandle<()>,
    }

    fn rig() -> Rig {
        let (signal, calls) = mpsc::unbounded_channel();
        let fake = Arc::new(Counting {
            scans: AtomicUsize::new(0),
            signal,
        });
        let (shutdown, shutdown_rx) = watch::channel(false);
        let task = spawn(Arc::clone(&fake) as SharedAccounts, shutdown_rx);
        Rig {
            fake,
            calls,
            shutdown,
            task,
        }
    }

    impl Rig {
        fn scans(&self) -> usize {
            self.fake.scans.load(Ordering::SeqCst)
        }

        /// Wait for the next scan's signal.
        async fn next_scan(&mut self) {
            tokio::time::timeout(GUARD, self.calls.recv())
                .await
                .expect("a scan came")
                .expect("the fake is alive");
        }
    }

    /// Let the tasks run; yields only, so a passing run takes no wall time.
    async fn settle() {
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_usage_scan_runs_at_start_and_every_five_minutes() {
        let mut rig = rig();
        rig.next_scan().await;
        assert_eq!(rig.scans(), 1, "a scan at start");

        tokio::time::sleep(USAGE_SCAN_EVERY.saturating_sub(Duration::from_secs(1))).await;
        settle().await;
        assert_eq!(rig.scans(), 1, "no scan before five minutes");
        tokio::time::sleep(Duration::from_secs(1)).await;
        rig.next_scan().await;
        assert_eq!(rig.scans(), 2, "a scan at five minutes");

        tokio::time::sleep(USAGE_SCAN_EVERY).await;
        rig.next_scan().await;
        assert_eq!(rig.scans(), 3, "a scan at ten minutes");
        rig.task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn the_usage_scan_stops_on_shutdown() {
        let mut rig = rig();
        rig.next_scan().await;

        rig.shutdown.send_replace(true);
        tokio::time::timeout(GUARD, &mut rig.task)
            .await
            .expect("the scan loop ended")
            .expect("the scan loop did not panic");

        tokio::time::sleep(A_DAY).await;
        settle().await;
        assert_eq!(rig.scans(), 1, "no scan after shutdown");
    }
}
