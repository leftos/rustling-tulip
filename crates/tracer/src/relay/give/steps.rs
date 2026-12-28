//! What a relay that gives its listener away does next, as a pure function:
//! nothing here touches a socket, a process or a clock.
//!
//! Two rules shape the table. This relay accepts whenever the new one may not,
//! and the new one may from `yours` on until its process has ended.

/// Where a handover stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum State {
    /// The new relay has a copy of the listener and must say it adopted it.
    Offered,
    /// It has adopted the copy; the accept loop here is ending.
    Stopping,
    /// The handover failed while the accept loop was ending.
    Returning,
    /// The new relay may accept and must say that it serves.
    Promised,
    /// The new relay serves; what was accepted here is being finished.
    Draining,
    /// Everything is finished, and the new relay is being told.
    Leaving,
    /// The handover failed when the new relay could already accept, so nothing
    /// is accepted here before its process ends. `killed` once the system took
    /// the order to end it.
    Ending {
        killed: bool,
    },
    Over(End),
}

/// How a handover ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum End {
    /// It failed, and this relay serves on.
    ServingOn,
    /// The new relay has the listener, and this one exits.
    Gone,
}

/// What can happen during a handover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Event {
    /// The new relay said `adopted`.
    Adopted,
    /// The new relay said `serving`.
    Serving,
    /// The new relay said anything else.
    Wrong,
    /// The link is closed, or a message could not be written to it.
    Closed,
    /// The wait that was last started ran out.
    WaitOver,
    /// The accept loop has really ended.
    AcceptEnded,
    /// The new relay's process has ended.
    PeerEnded,
    /// Every accepted connection is answered and the queues are empty.
    Drained,
    /// `drained` was written.
    Told,
    /// The system took the order to end the new relay's process.
    Killed,
    /// The system refused that order.
    KillFailed,
}

/// What to do, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    /// Starts a wait, in place of any other.
    Wait(Wait),
    SendOffer,
    StopAccepting,
    FreezeStamps,
    SendYours,
    StartDrain,
    StopDrain,
    SendDrained,
    /// Ends the new relay's process.
    Kill,
    /// Stamps by the clock again.
    UseClock,
    Accept,
}

/// What a wait is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    /// `adopted`, the offer's own writing included.
    Adopted,
    /// `serving`, the writing of `yours` included.
    Serving,
    /// The writing of `drained`.
    Told,
    /// The end of a process, before it is given up on.
    PeerEnd,
}

/// The next state, and what to do on the way there.
type Step = (State, &'static [Action]);

const SERVE_ON: State = State::Over(End::ServingOn);
const ENDING: State = State::Ending { killed: false };

/// How accepting starts again once the new relay's process was seen to have
/// ended. It is ended all the same: that costs nothing when it is gone, and were
/// the sight ever wrong, two relays would accept.
const KILL_AND_ACCEPT: &[Action] = &[Action::Kill, Action::UseClock, Action::Accept];

impl State {
    /// Whether the handover has failed by now.
    pub(super) fn has_failed(self) -> bool {
        matches!(self, Self::Returning | Self::Ending { .. } | SERVE_ON)
    }
}

/// The first step, once the new relay's request was found good.
pub(super) fn begin() -> Step {
    let actions = &[Action::Wait(Wait::Adopted), Action::SendOffer];
    (State::Offered, actions)
}

/// The step from `state` on `event`. An event that means nothing in a state
/// changes nothing.
pub(super) fn step(state: State, event: Event) -> Step {
    match state {
        State::Offered => offered(event),
        State::Stopping => stopping(event),
        State::Returning => returning(event),
        State::Promised => promised(event),
        State::Draining => draining(event),
        State::Leaving => leaving(event),
        State::Ending { killed } => ending(killed, event),
        State::Over(end) => (State::Over(end), &[]),
    }
}

fn offered(event: Event) -> Step {
    match event {
        Event::Adopted => (State::Stopping, &[Action::StopAccepting]),
        Event::Serving | Event::Wrong | Event::Closed | Event::WaitOver | Event::PeerEnded => {
            (SERVE_ON, &[Action::Kill])
        }
        _ => (State::Offered, &[]),
    }
}

fn stopping(event: Event) -> Step {
    match event {
        Event::AcceptEnded => (
            State::Promised,
            &[
                Action::FreezeStamps,
                Action::Wait(Wait::Serving),
                Action::SendYours,
            ],
        ),
        Event::Adopted | Event::Serving | Event::Wrong | Event::Closed | Event::PeerEnded => {
            (State::Returning, &[Action::Kill])
        }
        _ => (State::Stopping, &[]),
    }
}

/// The new relay never heard `yours`, so its end need not be waited for.
fn returning(event: Event) -> Step {
    match event {
        Event::AcceptEnded => (SERVE_ON, &[Action::Accept]),
        _ => (State::Returning, &[]),
    }
}

fn promised(event: Event) -> Step {
    match event {
        Event::Serving => (State::Draining, &[Action::StartDrain]),
        Event::Adopted | Event::Wrong | Event::Closed | Event::WaitOver => {
            (ENDING, &[Action::Kill])
        }
        Event::PeerEnded => (SERVE_ON, KILL_AND_ACCEPT),
        _ => (State::Promised, &[]),
    }
}

fn draining(event: Event) -> Step {
    match event {
        Event::Drained => (
            State::Leaving,
            &[Action::Wait(Wait::Told), Action::SendDrained],
        ),
        Event::Adopted | Event::Serving | Event::Wrong | Event::Closed => {
            (ENDING, &[Action::StopDrain, Action::Kill])
        }
        Event::PeerEnded => (
            SERVE_ON,
            &[
                Action::StopDrain,
                Action::Kill,
                Action::UseClock,
                Action::Accept,
            ],
        ),
        _ => (State::Draining, &[]),
    }
}

fn leaving(event: Event) -> Step {
    match event {
        Event::Told => (State::Over(End::Gone), &[]),
        Event::Adopted | Event::Serving | Event::Wrong | Event::Closed | Event::WaitOver => {
            (ENDING, &[Action::Kill])
        }
        Event::PeerEnded => (SERVE_ON, KILL_AND_ACCEPT),
        _ => (State::Leaving, &[]),
    }
}

/// A process the system would not end is tried again until it is gone: while it
/// lives, it may accept.
fn ending(killed: bool, event: Event) -> Step {
    match (event, killed) {
        (Event::PeerEnded, false) => (SERVE_ON, KILL_AND_ACCEPT),
        (Event::PeerEnded | Event::WaitOver, true) => {
            (SERVE_ON, &[Action::UseClock, Action::Accept])
        }
        (Event::WaitOver, false) => (ENDING, &[Action::Kill]),
        (Event::Killed, _) => (
            State::Ending { killed: true },
            &[Action::Wait(Wait::PeerEnd)],
        ),
        (Event::KillFailed, false) => (ENDING, &[Action::Wait(Wait::PeerEnd)]),
        _ => (State::Ending { killed }, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const EVENTS: [Event; 11] = [
        Event::Adopted,
        Event::Serving,
        Event::Wrong,
        Event::Closed,
        Event::WaitOver,
        Event::AcceptEnded,
        Event::PeerEnded,
        Event::Drained,
        Event::Told,
        Event::Killed,
        Event::KillFailed,
    ];
    const KILLED: State = State::Ending { killed: true };
    const GONE: State = State::Over(End::Gone);

    /// Asserts the row of `state`: `steps` by their events, and nothing done on
    /// any other event.
    fn assert_row(state: State, steps: &[(&[Event], State, &[Action])]) {
        for event in EVENTS {
            let named = steps.iter().find(|(events, ..)| events.contains(&event));
            let expected = named.map_or((state, &[][..]), |&(_, next, actions)| (next, actions));
            assert_eq!(step(state, event), expected, "{state:?} on {event:?}");
        }
    }

    #[test]
    fn before_the_accept_loop_ended_a_failure_costs_nothing() {
        use Action::{Accept, FreezeStamps, Kill, SendOffer, SendYours, StopAccepting};
        use Event::{AcceptEnded, Adopted, Closed, PeerEnded, Serving, WaitOver, Wrong};
        let first: &[Action] = &[Action::Wait(Wait::Adopted), SendOffer];
        assert_eq!(begin(), (State::Offered, first));
        assert_row(
            State::Offered,
            &[
                (&[Adopted], State::Stopping, &[StopAccepting]),
                (&[Serving, Wrong, Closed, WaitOver], SERVE_ON, &[Kill]),
                (&[PeerEnded], SERVE_ON, &[Kill]),
            ],
        );
        let promise = &[FreezeStamps, Action::Wait(Wait::Serving), SendYours];
        assert_row(
            State::Stopping,
            &[
                (&[AcceptEnded], State::Promised, promise),
                (
                    &[Adopted, Serving, Wrong, Closed],
                    State::Returning,
                    &[Kill],
                ),
                (&[PeerEnded], State::Returning, &[Kill]),
            ],
        );
        assert_row(State::Returning, &[(&[AcceptEnded], SERVE_ON, &[Accept])]);
    }

    #[test]
    fn after_yours_a_failure_waits_for_the_end_of_the_new_relay() {
        use Action::{Accept, Kill, SendDrained, StartDrain, StopDrain, UseClock};
        use Event::{
            Adopted, Closed, Drained, KillFailed, Killed, PeerEnded, Serving, Told, WaitOver, Wrong,
        };
        assert_row(
            State::Promised,
            &[
                (&[Serving], State::Draining, &[StartDrain]),
                (&[Adopted, Wrong, Closed, WaitOver], ENDING, &[Kill]),
                (&[PeerEnded], SERVE_ON, &[Kill, UseClock, Accept]),
            ],
        );
        let tell = &[Action::Wait(Wait::Told), SendDrained];
        assert_row(
            State::Draining,
            &[
                (&[Drained], State::Leaving, tell),
                (
                    &[Adopted, Serving, Wrong, Closed],
                    ENDING,
                    &[StopDrain, Kill],
                ),
                (&[PeerEnded], SERVE_ON, &[StopDrain, Kill, UseClock, Accept]),
            ],
        );
        assert_row(
            State::Leaving,
            &[
                (&[Told], GONE, &[]),
                (
                    &[Adopted, Serving, Wrong, Closed, WaitOver],
                    ENDING,
                    &[Kill],
                ),
                (&[PeerEnded], SERVE_ON, &[Kill, UseClock, Accept]),
            ],
        );
        let wait: &[Action] = &[Action::Wait(Wait::PeerEnd)];
        assert_row(
            ENDING,
            &[
                (&[PeerEnded], SERVE_ON, &[Kill, UseClock, Accept]),
                (&[WaitOver], ENDING, &[Kill]),
                (&[Killed], KILLED, wait),
                (&[KillFailed], ENDING, wait),
            ],
        );
        assert_row(
            KILLED,
            &[
                (&[PeerEnded, WaitOver], SERVE_ON, &[UseClock, Accept]),
                (&[Killed], KILLED, wait),
            ],
        );
        assert_row(SERVE_ON, &[]);
        assert_row(GONE, &[]);
    }

    /// What the actions so far have made of the two relays.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[expect(
        clippy::struct_excessive_bools,
        reason = "each is a fact of its own, and most combinations occur"
    )]
    struct World {
        old_accepts: bool,
        /// The accept loop was told to end and has not ended.
        old_stops: bool,
        /// The new relay heard `yours` and is not known to be dead.
        new_may_accept: bool,
        /// A kill was ordered and its result is not in.
        kill_ordered: bool,
        /// Any kill was ordered so far.
        kill_was_ordered: bool,
        /// The system took a kill.
        killed: bool,
        stamps_frozen: bool,
        draining: bool,
        waiting: bool,
    }

    impl World {
        /// Whether `event` can happen now.
        fn allows(self, event: Event) -> bool {
            match event {
                Event::WaitOver => self.waiting,
                Event::AcceptEnded => self.old_stops,
                Event::Drained => self.draining,
                Event::Killed | Event::KillFailed => self.kill_ordered,
                _ => true,
            }
        }

        fn after(mut self, event: Event, actions: &[Action]) -> Self {
            match event {
                Event::AcceptEnded => {
                    self.old_accepts = false;
                    self.old_stops = false;
                }
                Event::PeerEnded => self.new_may_accept = false,
                // A process that was killed this long ago runs no more code.
                Event::WaitOver => {
                    self.waiting = false;
                    self.new_may_accept &= !self.killed;
                }
                Event::Drained => self.draining = false,
                Event::Killed => (self.kill_ordered, self.killed) = (false, true),
                Event::KillFailed => self.kill_ordered = false,
                _ => {}
            }
            for action in actions {
                self.act(*action);
                assert!(!(self.old_accepts && self.new_may_accept), "{self:?}");
            }
            self
        }

        fn act(&mut self, action: Action) {
            match action {
                Action::Wait(_) => self.waiting = true,
                Action::StopAccepting => self.old_stops = true,
                Action::FreezeStamps => {
                    assert!(!self.old_accepts, "frozen before the loop ended");
                    self.stamps_frozen = true;
                }
                Action::SendYours => {
                    assert!(self.stamps_frozen, "promised a stamp that can move");
                    self.new_may_accept = true;
                }
                Action::StartDrain => self.draining = true,
                Action::StopDrain => self.draining = false,
                Action::Kill => (self.kill_ordered, self.kill_was_ordered) = (true, true),
                Action::UseClock => self.stamps_frozen = false,
                Action::Accept => {
                    assert!(
                        self.kill_was_ordered,
                        "accepts beside a new relay: {self:?}"
                    );
                    self.old_accepts = true;
                }
                Action::SendOffer | Action::SendDrained => {}
            }
        }
    }

    #[test]
    fn in_every_order_of_events_the_old_relay_accepts_exactly_when_it_may() {
        let start = World {
            old_accepts: true,
            old_stops: false,
            new_may_accept: false,
            kill_ordered: false,
            kill_was_ordered: false,
            killed: false,
            stamps_frozen: false,
            draining: false,
            waiting: true,
        };
        let mut open = vec![(begin().0, start)];
        let mut seen = HashSet::new();
        let mut states = HashSet::new();
        // Every place that any order of events, however long, can lead to.
        while let Some((state, world)) = open.pop() {
            if !seen.insert((state, world)) {
                continue;
            }
            states.insert(state);
            if let State::Over(end) = state {
                let serves_on = end == End::ServingOn;
                assert_eq!(world.old_accepts, serves_on, "{world:?}");
                assert_eq!(world.kill_was_ordered, serves_on, "{world:?}");
                assert_eq!(world.stamps_frozen, !serves_on, "{world:?}");
                continue;
            }
            let may_not = world.new_may_accept || state == ENDING || state == KILLED;
            assert_eq!(world.old_accepts, !may_not, "{state:?} {world:?}");
            for event in EVENTS.into_iter().filter(|event| world.allows(*event)) {
                let (next, actions) = step(state, event);
                open.push((next, world.after(event, actions)));
            }
        }
        assert_eq!(states.len(), 10, "every state is reached: {states:?}");
    }
}
