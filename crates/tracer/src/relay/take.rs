//! Taking the listener over from the relay of another build that serves.
//!
//! `steps` decides what happens next; this module carries the decisions out and
//! reports what came of them. Until the old relay says `yours` a failure ends
//! this process and costs nothing. From then on this relay serves, and all that
//! is left (the old one's last events, its end and its channel's name) happens
//! beside that.

pub(super) mod steps;

use super::control::{self, Channel, Link};
use super::give::PROTOCOL;
use super::peer::Peer;
use super::{Args, Count, Deliver, Exit, Shared, Start, Stop, Timing, serve_beside, transfer};
use anyhow::{Context as _, anyhow, ensure};
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use steps::{Action, Event, FAILED, State, Wait};
use tokio::net::TcpListener;
use tokio::time::{Instant, sleep_until, timeout_at};
use tracing::{info, warn};

/// The most characters of what the old relay says that are logged.
const REASON_SHOWN: usize = 64;

/// What the new relay says.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Message<'a> {
    Take {
        protocol: u32,
        build: &'a str,
        config_dir: &'a str,
    },
    Adopted,
    Serving,
}

/// Takes the port over from the relay that has it, and serves until told to
/// end. The start lock is let go once this relay has the control channel, and
/// only then is a full log set aside. `pid` is the process that relay says it is.
pub(super) async fn take_over(
    config: Args,
    start: Start,
    pid: Option<u32>,
    timing: Timing,
    deliver: Deliver,
) -> Result<Exit, Stop> {
    let not_handed_over = |cause| Stop {
        exit: Exit::NotHandedOver,
        cause,
    };
    let taking = Taking::begin(config, pid, timing, deliver).await;
    let mut taking = taking.map_err(not_handed_over)?;
    let copy = match taking.hear_yours().await {
        Ok(copy) => copy,
        Err(cause) => {
            taking.keep_link();
            return Err(not_handed_over(cause));
        }
    };
    let shared = Arc::clone(&copy.shared);
    let control = async move {
        let channel = taking.own_the_name().await;
        drop(taking);
        let Start { lock, log, .. } = start;
        drop(lock);
        if let Some(Err(err)) = log.map(|log| log.set_aside_when_full()) {
            warn!(?err, "relay: could not set the full log aside");
        }
        info!("relay: took over");
        control::serve(channel, shared).await;
    };
    Ok(serve_beside(control, copy.listener, copy.shared).await)
}

/// This relay's copy of the listener, and all it needs to serve from it.
#[derive(Clone)]
struct Copy {
    listener: Arc<TcpListener>,
    shared: Arc<Shared>,
}

/// What this side has to work with during a takeover.
struct Taking {
    config: Args,
    timing: Timing,
    deliver: Deliver,
    /// The connection to the old relay, until it is hung up.
    link: Option<Link>,
    /// Whether what the old relay says still counts.
    reads: bool,
    old: Peer,
    old_lives: bool,
    /// The old relay's `offer`.
    offer: Value,
    copy: Option<Copy>,
    /// The highest stamp the old relay may still give.
    last_stamp: u128,
    channel: Option<Channel>,
    name_held: Count,
    kills: Count,
    /// Why the takeover fails, when the event alone does not tell.
    failure: Option<anyhow::Error>,
    state: State,
    /// What came of the last action, when that is an event of its own.
    outcome: Option<Event>,
    deadline: Option<Instant>,
}

impl Taking {
    /// Gets hold of the old relay's process and asks it for its listener.
    /// It says that it is the process `said`, and the system must say so too:
    /// this one may have to end that process.
    async fn begin(
        config: Args,
        said: Option<u32>,
        timing: Timing,
        deliver: Deliver,
    ) -> anyhow::Result<Self> {
        let link = control::dial(config.port, timing.find).await;
        let link = link.context("reach the relay that serves")?;
        let named = link.peer_pid();
        let pid = named.context("the system does not name the relay that serves")?;
        ensure!(
            said == named,
            "the system names process {pid} as the relay that serves, which says it is {said:?}"
        );
        ensure!(pid != std::process::id(), "this process serves already");
        let old = Peer::open(pid).context("open the process of the relay that serves")?;
        // The process was named when the link was made, and its id could be
        // another's by now. While it holds the link it lives, so what was opened
        // is the relay.
        let is_there = link.is_waiting().context("look at the relay that serves")?;
        ensure!(is_there, "the relay that serves has just left");
        info!(pid, "relay: asking the relay that serves for its listener");
        let (state, first) = steps::begin();
        let mut taking = Self {
            config,
            timing,
            deliver,
            link: Some(link),
            reads: true,
            old,
            old_lives: true,
            offer: Value::Null,
            copy: None,
            last_stamp: 0,
            channel: None,
            name_held: Count::default(),
            kills: Count::default(),
            failure: None,
            state,
            outcome: None,
            deadline: None,
        };
        taking.outcome = taking.carry_out(first).await;
        Ok(taking)
    }

    /// Goes on until this relay may accept, and does.
    async fn hear_yours(&mut self) -> anyhow::Result<Copy> {
        while matches!(self.state, State::Asked | State::Offered | State::Adopted) {
            self.advance().await;
        }
        if self.state == FAILED {
            let failure = self.failure.take();
            return Err(failure.unwrap_or_else(|| anyhow!("the handover failed")));
        }
        self.copy.clone().context("no copy of the listener is held")
    }

    /// Leaves the link open until this process has ended. The old relay ends a
    /// new one that hangs up, which could then not say why it failed.
    #[expect(
        clippy::mem_forget,
        reason = "only the end of the process may close the link"
    )]
    fn keep_link(&mut self) {
        std::mem::forget(self.link.take());
    }

    /// Goes on until this relay has the control channel, for as long as that
    /// takes.
    async fn own_the_name(&mut self) -> Channel {
        loop {
            if let Some(channel) = self.channel.take() {
                return channel;
            }
            self.advance().await;
        }
    }

    /// Takes the next step.
    async fn advance(&mut self) {
        let event = match self.outcome.take() {
            Some(event) => event,
            None => self.next_event().await,
        };
        let (next, actions) = steps::step(self.state, event);
        if next == FAILED && self.failure.is_none() {
            let state = self.state;
            self.failure = Some(anyhow!("the handover failed: {event:?} while {state:?}"));
        }
        self.state = next;
        self.outcome = self.carry_out(actions).await;
    }

    /// Does `actions` and returns what came of the last one, when that is an
    /// event of its own.
    async fn carry_out(&mut self, actions: &[Action]) -> Option<Event> {
        let mut outcome = None;
        for action in actions {
            outcome = match action {
                Action::SendTake | Action::SendAdopted | Action::SendServing => {
                    self.send(*action).await
                }
                Action::Adopt => Some(self.adopt()),
                Action::Kill => Some(self.kill()),
                Action::TakeName => Some(self.take_name()),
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
        let deadline = self.deadline.unwrap_or_else(Instant::now);
        let line = match self.line(action) {
            Ok(line) => line,
            Err(err) => {
                self.failure = Some(err);
                return Some(Event::Closed);
            }
        };
        let link = self.link.as_mut()?;
        match timeout_at(deadline, link.send_line(&line)).await {
            Ok(Ok(())) => None,
            Ok(Err(err)) => {
                warn!(?err, ?action, "relay: could not write to the old relay");
                Some(Event::Closed)
            }
            Err(_) => Some(Event::WaitOver),
        }
    }

    /// The line that `action` sends.
    fn line(&self, action: Action) -> anyhow::Result<Vec<u8>> {
        let message = match action {
            Action::SendTake => Message::Take {
                protocol: PROTOCOL,
                build: &self.config.build,
                config_dir: self
                    .config
                    .config_dir
                    .to_str()
                    .context("the config folder's name is not Unicode")?,
            },
            Action::SendAdopted => Message::Adopted,
            _ => Message::Serving,
        };
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        Ok(line)
    }

    fn adopt(&mut self) -> Event {
        match self.open_copy() {
            Ok(copy) => {
                self.copy = Some(copy);
                Event::Held
            }
            Err(err) => {
                self.failure = Some(err.context("use the listener that was offered"));
                Event::Unusable
            }
        }
    }

    /// Opens the offered listener and readies everything to serve from it, so
    /// that nothing can fail once the old relay has let go. Nothing is accepted
    /// from it, not even to try it: until then every connection is the old
    /// relay's.
    fn open_copy(&mut self) -> anyhow::Result<Copy> {
        let link = self.link.as_mut().context("the link is closed")?;
        let listener = link.adopt(&self.offer).context("open the copy")?;
        transfer::check_listener(&listener, self.config.port)?;
        let listener = TcpListener::from_std(listener).context("register the copy")?;
        let listener = Arc::new(listener);
        let shared = Shared::waiting(
            self.config.clone(),
            self.timing,
            Arc::clone(&self.deliver),
            Arc::downgrade(&listener),
        );
        Ok(Copy {
            listener,
            shared: Arc::new(shared),
        })
    }

    fn kill(&self) -> Event {
        let killed = self.old.kill();
        if let Some(count) = self.kills.add() {
            warn!(
                count,
                ?killed,
                "relay: the old relay is late to end; ending it"
            );
        }
        match killed {
            Ok(()) => Event::Killed,
            Err(_) => Event::KillFailed,
        }
    }

    /// Whatever keeps the name from this relay, it serves on without it.
    fn take_name(&mut self) -> Event {
        match control::open(self.config.port) {
            Ok(channel) => {
                self.channel = Some(channel);
                Event::Named
            }
            Err(err) => {
                if let Some(count) = self.name_held.add() {
                    warn!(count, ?err, "relay: the control channel is still held");
                }
                Event::NameHeld
            }
        }
    }

    /// Does what takes no time and cannot fail.
    fn set(&mut self, action: Action) {
        match action {
            Action::Wait(wait) => {
                self.deadline = Some(Instant::now() + length(wait, &self.timing));
            }
            Action::StopReading => self.reads = false,
            Action::HangUp => {
                self.link = None;
                self.reads = false;
            }
            Action::StartStamps | Action::Accept | Action::Forward => self.set_serving(action),
            Action::SendTake
            | Action::Adopt
            | Action::SendAdopted
            | Action::SendServing
            | Action::Kill
            | Action::TakeName => {}
        }
    }

    /// Changes how the copy is served; there is one from `Held` on.
    fn set_serving(&self, action: Action) {
        let Some(Copy { shared, .. }) = &self.copy else {
            return;
        };
        match action {
            Action::StartStamps => shared.stamp_above(self.last_stamp),
            Action::Accept => {
                shared.accept_again();
                shared.announce();
            }
            _ => {
                info!("relay: the old relay has sent its last event; forwarding");
                shared.open_forwarding();
            }
        }
    }

    /// Waits for whatever happens next. What the old relay said before it ended
    /// comes before its end: a `yours` it left behind is still a promise.
    async fn next_event(&mut self) -> Event {
        let awaits_offer = self.state == State::Asked;
        tokio::select! {
            biased;
            line = next_line(&mut self.link, awaits_offer), if self.reads => {
                self.reads = line.is_some();
                line.map_or(Event::Closed, |line| self.read(&line))
            }
            () = self.old.ended(), if self.old_lives && !self.reads => {
                self.old_lives = false;
                Event::OldEnded
            }
            () = reached(self.deadline) => {
                self.deadline = None;
                Event::WaitOver
            }
        }
    }

    /// What a line from the old relay says.
    fn read(&mut self, line: &[u8]) -> Event {
        let message = control::parse(line);
        match message.get("type").and_then(Value::as_str) {
            Some("offer") => {
                self.offer = message;
                Event::Offer
            }
            Some("refused") => {
                let reason = message.get("reason").and_then(Value::as_str);
                let reason = reason.unwrap_or("no reason").chars().take(REASON_SHOWN);
                let reason: String = reason.collect();
                self.failure = Some(anyhow!("the relay that serves refused: {reason:?}"));
                Event::Refused
            }
            Some("yours") => match message.get("last_stamp").and_then(Value::as_u64) {
                Some(last_stamp) => {
                    self.last_stamp = u128::from(last_stamp);
                    Event::Yours
                }
                None => Event::Wrong,
            },
            Some("drained") => Event::Drained,
            _ => Event::Wrong,
        }
    }
}

fn length(wait: Wait, timing: &Timing) -> Duration {
    match wait {
        Wait::Answer => timing.answer,
        Wait::Serving => timing.serving,
        Wait::OldEnd => timing.old_end,
        Wait::KilledEnd => timing.peer_end,
        Wait::Name => timing.name,
    }
}

/// The next line on `link`; never one when there is no link.
async fn next_line(link: &mut Option<Link>, awaits_offer: bool) -> Option<Vec<u8>> {
    match link {
        Some(link) if awaits_offer => link.next_offer().await,
        Some(link) => link.next_line().await,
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
mod tests;
