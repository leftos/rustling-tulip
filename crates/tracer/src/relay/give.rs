//! Giving the listener to a newer relay that asks for it on the control channel.
//!
//! `steps` decides what happens next; this module checks the request, carries
//! the decisions out and reports what came of them. At no moment do both relays
//! accept, and this one accepts again when the new one fails before this
//! process has exited.

mod steps;

use super::control::{Answer, Link};
use super::peer::Peer;
use super::{Shared, Timing, listen, lock};
use crate::hook;
use serde::Serialize;
use serde_json::Value;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use steps::{Action, End, Event, State, Wait};
use tokio::net::TcpListener;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};
use tracing::{info, warn};

/// The version of the handover this relay speaks.
pub(super) const PROTOCOL: u32 = 1;

/// The most characters of the new relay's own name for its build that are
/// logged.
const BUILD_SHOWN: usize = 64;

/// Why a request is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Refusal {
    /// It is for another config folder.
    ConfigDir,
    /// It is for another version of the handover.
    Protocol,
    /// A handover is under way.
    Busy,
    /// This relay was asked to quit.
    Quitting,
    /// The process that asks cannot be watched and ended, or the listener
    /// cannot be shared with it.
    Process,
}

/// What becomes of the control connection after a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    Listen,
    HangUp,
}

/// Answers the `take` in `message`: refuses it, or sees the handover through to
/// its end.
pub(super) async fn give(link: &mut Link, message: &Value, shared: &Arc<Shared>) -> After {
    let build = message.get("build").and_then(Value::as_str);
    let build: String = build
        .unwrap_or_default()
        .chars()
        .take(BUILD_SHOWN)
        .collect();
    let pid = link.peer_pid();
    let mut giving = match Giving::prepare(link, message, shared) {
        Ok(giving) => giving,
        Err(reason) => {
            info!(?pid, build, ?reason, "relay: refused to hand over");
            return match link.send(&Answer::Refused { reason }).await {
                Ok(()) => After::Listen,
                Err(_) => After::HangUp,
            };
        }
    };
    info!(?pid, build, "relay: handing over");
    let end = giving.run().await;
    // Nothing is awaited from here on, so the claim cannot be dropped before it
    // was told how the handover ended.
    giving.claim.settle(end);
    drop(giving);
    match end {
        End::ServingOn => {
            info!(?pid, build, "relay: serving on after a failed handover");
        }
        End::Gone => {
            info!(?pid, build, "relay: handed over");
            shared.leave();
        }
    }
    After::HangUp
}

/// Checks what `message` says of the new relay.
fn check(message: &Value, config_dir: &Path) -> Result<(), Refusal> {
    let protocol = message.get("protocol").and_then(Value::as_u64);
    if protocol != Some(u64::from(PROTOCOL)) {
        return Err(Refusal::Protocol);
    }
    let theirs = message.get("config_dir").and_then(Value::as_str);
    let theirs = theirs.ok_or(Refusal::ConfigDir)?;
    match is_same_folder(Path::new(theirs), config_dir) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Refusal::ConfigDir),
        Err(err) => {
            warn!(?err, "relay: could not compare the config folders");
            Err(Refusal::ConfigDir)
        }
    }
}

fn is_same_folder(one: &Path, other: &Path) -> io::Result<bool> {
    Ok(std::fs::canonicalize(one)? == std::fs::canonicalize(other)?)
}

/// The relay's claim on itself for one handover. When it is dropped before the
/// handover has ended, as by a panic, it ends the new relay and has this one
/// serve again.
struct Claim {
    shared: Arc<Shared>,
    /// The new relay's process, once it may have the listener.
    offered_to: Option<Arc<Peer>>,
    is_settled: bool,
}

impl Claim {
    fn new(shared: &Arc<Shared>) -> Result<Self, Refusal> {
        shared.begin_handover()?;
        Ok(Self {
            shared: Arc::clone(shared),
            offered_to: None,
            is_settled: false,
        })
    }

    /// The handover ended by itself: this relay serves already, or has nothing
    /// left to do.
    fn settle(&mut self, end: End) {
        if end == End::ServingOn {
            self.shared.end_handover();
        }
        self.is_settled = true;
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.is_settled {
            return;
        }
        let Some(peer) = self.offered_to.take() else {
            self.shared.end_handover();
            return;
        };
        warn!("relay: a handover was cut short");
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(recover(peer, Arc::clone(&self.shared)));
            }
            Err(err) => warn!(?err, "relay: no runtime is left to serve on"),
        }
    }
}

/// Ends the new relay, then has this one serve again, whatever state the
/// handover was cut short in.
async fn recover(peer: Arc<Peer>, shared: Arc<Shared>) {
    loop {
        let is_killed = peer.kill().is_ok();
        let ended = timeout(shared.timing.peer_end, peer.ended()).await;
        // As in `steps`: a process that was not killed may accept until it ends.
        if is_killed || ended.is_ok() {
            break;
        }
    }
    lock(&shared.queues).thaw();
    shared.accept_again();
    shared.end_handover();
    info!("relay: serving on after a handover that was cut short");
}

/// What this side has to work with during a handover.
struct Giving<'a> {
    link: &'a mut Link,
    shared: &'a Arc<Shared>,
    claim: Claim,
    peer: Arc<Peer>,
    listener: Arc<TcpListener>,
    offer: Answer<'static>,
    /// The highest stamp an event accepted here can still get.
    last_stamp: u128,
    peer_lives: bool,
    link_is_open: bool,
    accept_loop_ends: bool,
    drain: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    deadline: Option<Instant>,
}

impl<'a> Giving<'a> {
    /// Checks the request, claims the relay for this handover and gets hold of
    /// the new relay's process and of the listener.
    fn prepare(
        link: &'a mut Link,
        message: &Value,
        shared: &'a Arc<Shared>,
    ) -> Result<Self, Refusal> {
        check(message, &shared.config.config_dir)?;
        let claim = Claim::new(shared)?;
        Self::open(link, shared, claim).map_err(|err| {
            warn!(?err, "relay: cannot hand over to the process that asks");
            Refusal::Process
        })
    }

    fn open(link: &'a mut Link, shared: &'a Arc<Shared>, claim: Claim) -> io::Result<Self> {
        let pid = link.peer_pid().ok_or(io::ErrorKind::NotFound)?;
        if pid == std::process::id() {
            return Err(io::Error::other("the request came from this process"));
        }
        let peer = Arc::new(Peer::open(pid)?);
        // The process was named when the link was accepted, and its id could be
        // another's by now. While it holds the link it lives, so what was opened
        // is the one that asks.
        if !link.is_waiting()? {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let listener = shared.listener.upgrade().ok_or(io::ErrorKind::NotFound)?;
        let offer = Answer::offer(&listener, pid)?;
        Ok(Self {
            link,
            shared,
            claim,
            peer,
            listener,
            offer,
            last_stamp: 0,
            peer_lives: true,
            link_is_open: true,
            accept_loop_ends: false,
            drain: None,
            deadline: None,
        })
    }

    async fn run(&mut self) -> End {
        let (mut state, first) = steps::begin();
        let mut outcome = self.carry_out(first).await;
        loop {
            if let State::Over(end) = state {
                return end;
            }
            let event = match outcome.take() {
                Some(event) => event,
                None => self.next_event().await,
            };
            let (next, actions) = steps::step(state, event);
            if next.has_failed() && !state.has_failed() {
                warn!(?state, ?event, "relay: the handover failed");
            }
            if next != state {
                // Each wait belongs to the state it was started for.
                self.deadline = None;
            }
            state = next;
            outcome = self.carry_out(actions).await;
        }
    }

    /// Does `actions` and returns what came of the last one, when that is an
    /// event of its own.
    async fn carry_out(&mut self, actions: &[Action]) -> Option<Event> {
        let mut outcome = None;
        for action in actions {
            outcome = match action {
                Action::SendOffer | Action::SendYours | Action::SendDrained => {
                    self.send(*action).await
                }
                Action::Kill => Some(self.kill()),
                other => {
                    self.set(*other);
                    None
                }
            };
        }
        outcome
    }

    /// Writes one message within the wait that was started for it.
    async fn send(&mut self, action: Action) -> Option<Event> {
        if action == Action::SendOffer {
            self.claim.offered_to = Some(Arc::clone(&self.peer));
        }
        let yours = Answer::Yours {
            last_stamp: self.last_stamp,
        };
        let (listener, link) = (&self.listener, &mut *self.link);
        let writing = async {
            match action {
                Action::SendOffer => link.send_offer(&self.offer, listener).await,
                Action::SendYours => link.send(&yours).await,
                _ => link.send(&Answer::Drained).await,
            }
        };
        let deadline = self.deadline.unwrap_or_else(Instant::now);
        match timeout_at(deadline, writing).await {
            Ok(Ok(())) => (action == Action::SendDrained).then_some(Event::Told),
            Ok(Err(err)) => {
                warn!(?err, ?action, "relay: could not write to the new relay");
                Some(Event::Closed)
            }
            Err(_) => Some(Event::WaitOver),
        }
    }

    fn kill(&self) -> Event {
        match self.peer.kill() {
            Ok(()) => Event::Killed,
            Err(err) => {
                if !self.peer.has_ended() {
                    warn!(?err, "relay: could not end the new relay");
                }
                Event::KillFailed
            }
        }
    }

    /// Does what takes no time and cannot fail.
    fn set(&mut self, action: Action) {
        match action {
            Action::Wait(wait) => {
                self.deadline = Some(Instant::now() + length(wait, &self.shared.timing));
            }
            Action::StopAccepting => {
                self.shared.stop_accepting();
                self.accept_loop_ends = true;
            }
            Action::FreezeStamps => {
                let last = lock(&self.shared.queues).freeze(hook::unix_nanos());
                self.last_stamp = last + u128::from(listen::CONNECTION_LIMIT);
            }
            Action::StartDrain => {
                let shared = Arc::clone(self.shared);
                self.drain = Some(Box::pin(async move { shared.finish_accepted().await }));
            }
            Action::StopDrain => self.drain = None,
            Action::UseClock => lock(&self.shared.queues).thaw(),
            Action::Accept => self.shared.accept_again(),
            Action::SendOffer | Action::SendYours | Action::SendDrained | Action::Kill => {}
        }
    }

    /// Waits for whatever happens next. Each thing that stays true once it has
    /// happened is told once.
    async fn next_event(&mut self) -> Event {
        tokio::select! {
            biased;
            () = self.peer.ended(), if self.peer_lives => {
                self.peer_lives = false;
                Event::PeerEnded
            }
            line = self.link.next_line(), if self.link_is_open => {
                self.link_is_open = line.is_some();
                line.map_or(Event::Closed, |line| read(&line))
            }
            () = self.shared.accept_loop_ended(), if self.accept_loop_ends => {
                self.accept_loop_ends = false;
                Event::AcceptEnded
            }
            () = finished(&mut self.drain) => {
                self.drain = None;
                Event::Drained
            }
            () = reached(self.deadline) => {
                self.deadline = None;
                Event::WaitOver
            }
        }
    }
}

/// What a line from the new relay says.
fn read(line: &[u8]) -> Event {
    match super::control::parse(line)
        .get("type")
        .and_then(Value::as_str)
    {
        Some("adopted") => Event::Adopted,
        Some("serving") => Event::Serving,
        _ => Event::Wrong,
    }
}

fn length(wait: Wait, timing: &Timing) -> std::time::Duration {
    match wait {
        Wait::Adopted => timing.adopted,
        Wait::Serving | Wait::Told => timing.serving,
        Wait::PeerEnd => timing.peer_end,
    }
}

/// Waits for the end of `drain`; forever when there is none.
async fn finished(drain: &mut Option<Pin<Box<dyn Future<Output = ()> + Send>>>) {
    match drain {
        Some(drain) => drain.await,
        None => std::future::pending().await,
    }
}

/// Waits until `deadline`; forever when there is none.
async fn reached(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
pub(super) mod tests;
