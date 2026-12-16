//! The Plan board's hub: one task owns the board every watching connection is
//! sent, the last good read of it and the wait between two reads.
//!
//! [`PlanHub`] is the handle the message handlers and the connections hold: it
//! only sends commands, so a connection's watch, unwatch and close are applied
//! in the order they were made. The owner ([`owner`]) awaits nothing but its
//! inputs: a read of Linear, with the git reads that resolve the repos' teams,
//! runs as a task of its own ([`pass`]) and hands its result back with the
//! inputs it began with, and a result whose inputs changed meanwhile is
//! dropped. What a board shows is worked out in [`board`].

mod asks;
mod board;
mod owner;
mod pass;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use protocol::DaemonMessage;
use tokio::sync::{broadcast, mpsc};
use tracing::error;

use crate::plan_teams::PlanTeams;
use crate::server::StateEvent;
use crate::server::linear::{Clock, LinearHub};
use crate::session::SessionRegistry;
use crate::state::AppState;

/// What the owner task is asked to do.
pub(crate) enum Command {
    /// Send `connection` the board now and on every change.
    Watch {
        connection: u64,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    },
    /// Stop sending `connection` the board.
    Unwatch { connection: u64 },
    /// `connection` closed: drop its watch and every ask it waits on.
    Closed { connection: u64 },
    /// Answer `connection` with one team's backlog.
    Backlog {
        connection: u64,
        team_key: String,
        request_id: Option<String>,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    },
    /// Answer `connection` with one issue's detail.
    Issue {
        connection: u64,
        identifier: String,
        request_id: Option<String>,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    },
    /// A repo's Linear team was saved or forgotten.
    TeamSaved,
    /// Answer once every input that came before was handled.
    #[cfg(test)]
    Settle(tokio::sync::oneshot::Sender<()>),
}

/// The owner task is gone, so nothing serves the board until the daemon
/// restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the Plan board stopped; restart the host's daemon")]
pub(crate) struct OwnerGone;

/// The handle to the Plan board's owner task.
#[derive(Debug, Clone)]
pub(crate) struct PlanHub {
    commands: mpsc::UnboundedSender<Command>,
}

/// What the owner task reads and, through `events`, what a read of Linear
/// tells the clients.
pub(crate) struct Sources {
    pub(crate) state: Arc<AppState>,
    pub(crate) sessions: Arc<SessionRegistry>,
    pub(crate) linear: Arc<LinearHub>,
    pub(crate) events: broadcast::Sender<StateEvent>,
    pub(crate) teams: Arc<PlanTeams>,
    pub(crate) clock: Clock,
}

impl PlanHub {
    /// A handle and the commands sent through it, for [`spawn`].
    pub(crate) fn new() -> (Self, mpsc::UnboundedReceiver<Command>) {
        let (commands, inbox) = mpsc::unbounded_channel();
        (Self { commands }, inbox)
    }

    /// Send `connection` the board now and on every change, on `out_tx`; a
    /// second watch on one connection is the same one subscription.
    ///
    /// # Errors
    ///
    /// The owner task is gone.
    pub(crate) fn watch(
        &self,
        connection: u64,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    ) -> Result<(), OwnerGone> {
        self.send(Command::Watch { connection, out_tx })
    }

    /// Stop sending `connection` the board.
    ///
    /// # Errors
    ///
    /// The owner task is gone.
    pub(crate) fn unwatch(&self, connection: u64) -> Result<(), OwnerGone> {
        self.send(Command::Unwatch { connection })
    }

    /// `connection` closed: stop its watch and drop every ask it waits on.
    ///
    /// # Errors
    ///
    /// The owner task is gone.
    pub(crate) fn close(&self, connection: u64) -> Result<(), OwnerGone> {
        self.send(Command::Closed { connection })
    }

    /// Answer `connection` with the backlog of `team_key`, on `out_tx`.
    ///
    /// # Errors
    ///
    /// The owner task is gone.
    pub(crate) fn backlog(
        &self,
        connection: u64,
        team_key: String,
        request_id: Option<String>,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    ) -> Result<(), OwnerGone> {
        self.send(Command::Backlog {
            connection,
            team_key,
            request_id,
            out_tx,
        })
    }

    /// Answer `connection` with the detail of `identifier`, on `out_tx`.
    ///
    /// # Errors
    ///
    /// The owner task is gone.
    pub(crate) fn issue(
        &self,
        connection: u64,
        identifier: String,
        request_id: Option<String>,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
    ) -> Result<(), OwnerGone> {
        self.send(Command::Issue {
            connection,
            identifier,
            request_id,
            out_tx,
        })
    }

    /// Say that a repo's Linear team was saved or forgotten.
    ///
    /// # Errors
    ///
    /// The owner task is gone.
    pub(crate) fn team_saved(&self) -> Result<(), OwnerGone> {
        self.send(Command::TeamSaved)
    }

    /// Wait until every input that came before this call was handled.
    #[cfg(test)]
    pub(crate) async fn settled(&self) {
        let (done, settled) = tokio::sync::oneshot::channel();
        let _ = self.send(Command::Settle(done));
        let _ = settled.await;
    }

    /// A guard that stops `connection` watching when dropped, so the owner
    /// never holds a closed connection's sender.
    pub(crate) fn watch_guard(&self, connection: u64) -> WatchGuard {
        WatchGuard {
            hub: self.clone(),
            connection,
        }
    }

    fn send(&self, command: Command) -> Result<(), OwnerGone> {
        self.commands.send(command).map_err(|_| {
            error!("plan board: the owner task is gone; a command was dropped");
            OwnerGone
        })
    }
}

/// Stops its connection watching and drops its asks when dropped.
pub(crate) struct WatchGuard {
    hub: PlanHub,
    connection: u64,
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        // `send` logged a failure, and a gone owner holds no watcher.
        let _ = self.hub.close(self.connection);
    }
}

/// Start the owner task over `sources`, serving the commands of `inbox`
/// until every handle is dropped. It subscribes before it returns, so no
/// change after this call is missed.
pub(crate) fn spawn(
    inbox: mpsc::UnboundedReceiver<Command>,
    sources: Sources,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(owner::Owner::new(inbox, sources).run())
}
