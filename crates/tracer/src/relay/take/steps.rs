//! What a relay that takes a listener over does next, as a pure function:
//! nothing here touches a socket, a process or a clock.
//!
//! The old relay's `yours` divides the table. Before it, any failure ends this
//! relay, and the old one serves on. After it, the old one may be dead, so this
//! relay serves whatever happens.

/// Where the takeover stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::relay) enum State {
    /// The old relay was asked for its listener.
    Asked,
    /// It offered the listener, whose copy is being opened.
    Offered,
    /// The copy is held and the old relay told so; it must say `yours`.
    Adopted,
    /// This relay accepts, and forwards nothing: the old one may still have
    /// events to send.
    Serving,
    /// This relay forwards; the old one's process is about to end.
    Parting,
    /// The old relay's process took too long to end and is being ended.
    /// `killed` once the system took that order, `forwards` once this relay
    /// forwards.
    Ending {
        killed: bool,
        forwards: bool,
    },
    /// The old relay is gone, and its channel's name is being taken.
    Naming,
    Over(End),
}

/// How the takeover ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::relay) enum End {
    /// It failed before this relay could accept, which now exits.
    Failed,
    /// This relay has the listener and the channel.
    Owner,
}

/// What can happen during a takeover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::relay) enum Event {
    /// The old relay said `offer`.
    Offer,
    /// It said `refused`.
    Refused,
    /// It said `yours`.
    Yours,
    /// It said `drained`.
    Drained,
    /// It said anything else.
    Wrong,
    /// The link is closed, or a message could not be written to it.
    Closed,
    /// The wait that was last started ran out.
    WaitOver,
    /// The copy of the listener is open, checked and ready to accept.
    Held,
    /// The copy cannot be used.
    Unusable,
    /// The old relay's process has ended. Told only once nothing it said is
    /// left to read.
    OldEnded,
    /// The system took the order to end the old relay's process.
    Killed,
    /// The system refused that order.
    KillFailed,
    /// This relay has the channel's name.
    Named,
    /// The channel's name is not to be had yet.
    NameHeld,
}

/// What to do, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::relay) enum Action {
    /// Starts a wait, in place of any other.
    Wait(Wait),
    SendTake,
    /// Opens and checks the copy, and readies everything that could fail.
    Adopt,
    SendAdopted,
    /// Stamps above what `yours` promised.
    StartStamps,
    SendServing,
    Accept,
    /// Reads nothing more of what the old relay says.
    StopReading,
    /// Lets the queued events go.
    Forward,
    /// Closes the link.
    HangUp,
    /// Ends the old relay's process.
    Kill,
    TakeName,
}

/// What a wait is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::relay) enum Wait {
    /// The old relay's next answer, the writing of the question included.
    Answer,
    /// The writing of `serving`.
    Serving,
    /// The end of the old relay's process, from `serving` on.
    OldEnd,
    /// The end of a process that was to be ended, before it is given up on.
    KilledEnd,
    /// The next try for the channel's name.
    Name,
}

/// The next state, and what to do on the way there.
type Step = (State, &'static [Action]);

pub(in crate::relay) const FAILED: State = State::Over(End::Failed);
const OWNER: State = State::Over(End::Owner);

/// How forwarding opens, by whichever of its three reasons comes first.
const FORWARD: &[Action] = &[Action::Forward, Action::HangUp];
/// The same, once the old relay has ended too.
const FORWARD_AND_NAME: &[Action] = &[Action::Forward, Action::HangUp, Action::TakeName];

/// The first step.
pub(in crate::relay) fn begin() -> Step {
    let actions = &[Action::Wait(Wait::Answer), Action::SendTake];
    (State::Asked, actions)
}

/// The step from `state` on `event`. An event that means nothing in a state
/// changes nothing.
pub(in crate::relay) fn step(state: State, event: Event) -> Step {
    match state {
        State::Asked => asked(event),
        State::Offered => offered(event),
        State::Adopted => adopted(event),
        State::Serving => serving(event),
        State::Parting => parting(event),
        State::Ending { killed, forwards } => ending(killed, forwards, event),
        State::Naming => naming(event),
        State::Over(end) => (State::Over(end), &[]),
    }
}

fn asked(event: Event) -> Step {
    match event {
        Event::Offer => (State::Offered, &[Action::Adopt]),
        event if ends_the_wait(event) => (FAILED, &[]),
        _ => (State::Asked, &[]),
    }
}

fn offered(event: Event) -> Step {
    match event {
        Event::Held => {
            let actions = &[Action::Wait(Wait::Answer), Action::SendAdopted];
            (State::Adopted, actions)
        }
        Event::Unusable => (FAILED, &[]),
        event if ends_the_wait(event) => (FAILED, &[]),
        _ => (State::Offered, &[]),
    }
}

/// A `serving` that cannot be written changes nothing: this relay may accept,
/// and the old one either has ended or ends this one.
fn adopted(event: Event) -> Step {
    match event {
        Event::Yours => (
            State::Serving,
            &[
                Action::StartStamps,
                Action::Wait(Wait::Serving),
                Action::SendServing,
                Action::Wait(Wait::OldEnd),
                Action::Accept,
            ],
        ),
        event if ends_the_wait(event) => (FAILED, &[]),
        _ => (State::Adopted, &[]),
    }
}

/// Whether `event`, in place of the one answer that is waited for, means that
/// the old relay will not hand over.
fn ends_the_wait(event: Event) -> bool {
    is_message(event) || matches!(event, Event::Closed | Event::WaitOver | Event::OldEnded)
}

fn is_message(event: Event) -> bool {
    matches!(
        event,
        Event::Offer | Event::Refused | Event::Yours | Event::Drained | Event::Wrong
    )
}

fn serving(event: Event) -> Step {
    match event {
        Event::Drained => (State::Parting, FORWARD),
        Event::OldEnded => (State::Naming, FORWARD_AND_NAME),
        Event::WaitOver => {
            let next = State::Ending {
                killed: false,
                forwards: false,
            };
            (next, &[Action::Kill])
        }
        event if is_message(event) => (State::Serving, &[Action::StopReading]),
        _ => (State::Serving, &[]),
    }
}

fn parting(event: Event) -> Step {
    match event {
        Event::OldEnded => (State::Naming, &[Action::TakeName]),
        Event::WaitOver => {
            let next = State::Ending {
                killed: false,
                forwards: true,
            };
            (next, &[Action::Kill])
        }
        _ => (State::Parting, &[]),
    }
}

/// A process the system would not end is tried again until it is gone. One it
/// agreed to end runs no more code, so it is not waited for beyond the wait.
fn ending(killed: bool, forwards: bool, event: Event) -> Step {
    let wait = &[Action::Wait(Wait::KilledEnd)];
    let same = State::Ending { killed, forwards };
    match event {
        Event::OldEnded => (State::Naming, last_steps(forwards)),
        Event::WaitOver if killed => (State::Naming, last_steps(forwards)),
        Event::WaitOver => (same, &[Action::Kill]),
        Event::Killed => {
            let killed = true;
            (State::Ending { killed, forwards }, wait)
        }
        Event::KillFailed => (same, wait),
        _ if forwards => (same, &[]),
        event => ending_unheard(killed, event),
    }
}

/// What the old relay says while it is being ended still counts until this one
/// forwards.
fn ending_unheard(killed: bool, event: Event) -> Step {
    let ending = |forwards| State::Ending { killed, forwards };
    match event {
        Event::Drained => (ending(true), FORWARD),
        event if is_message(event) => (ending(false), &[Action::StopReading]),
        _ => (ending(false), &[]),
    }
}

fn last_steps(forwards: bool) -> &'static [Action] {
    if forwards {
        &[Action::TakeName]
    } else {
        FORWARD_AND_NAME
    }
}

fn naming(event: Event) -> Step {
    match event {
        Event::Named => (OWNER, &[]),
        Event::NameHeld => (State::Naming, &[Action::Wait(Wait::Name)]),
        Event::WaitOver => (State::Naming, &[Action::TakeName]),
        _ => (State::Naming, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENTS: [Event; 14] = [
        Event::Offer,
        Event::Refused,
        Event::Yours,
        Event::Drained,
        Event::Wrong,
        Event::Closed,
        Event::WaitOver,
        Event::Held,
        Event::Unusable,
        Event::OldEnded,
        Event::Killed,
        Event::KillFailed,
        Event::Named,
        Event::NameHeld,
    ];

    /// Asserts the row of `state`: `steps` by their events, and nothing done on
    /// any other event.
    fn assert_row(state: State, steps: &[(&[Event], State, &[Action])]) {
        for event in EVENTS {
            let named = steps.iter().find(|(events, ..)| events.contains(&event));
            let expected = named.map_or((state, &[][..]), |&(_, next, actions)| (next, actions));
            assert_eq!(step(state, event), expected, "{state:?} on {event:?}");
        }
    }

    fn ending(killed: bool, forwards: bool) -> State {
        State::Ending { killed, forwards }
    }

    #[test]
    fn before_yours_anything_but_the_awaited_answer_ends_this_relay() {
        use Event::{
            Closed, Drained, Held, Offer, OldEnded, Refused, Unusable, WaitOver, Wrong, Yours,
        };
        let first: &[Action] = &[Action::Wait(Wait::Answer), Action::SendTake];
        assert_eq!(begin(), (State::Asked, first));
        let failures: &[Event] = &[Refused, Yours, Drained, Wrong, Closed, WaitOver, OldEnded];
        assert_row(
            State::Asked,
            &[
                (&[Offer], State::Offered, &[Action::Adopt]),
                (failures, FAILED, &[]),
            ],
        );
        let told: &[Action] = &[Action::Wait(Wait::Answer), Action::SendAdopted];
        assert_row(
            State::Offered,
            &[
                (&[Held], State::Adopted, told),
                (&[Unusable, Offer], FAILED, &[]),
                (failures, FAILED, &[]),
            ],
        );
        let serve: &[Action] = &[
            Action::StartStamps,
            Action::Wait(Wait::Serving),
            Action::SendServing,
            Action::Wait(Wait::OldEnd),
            Action::Accept,
        ];
        assert_row(
            State::Adopted,
            &[
                (&[Yours], State::Serving, serve),
                (&[Offer], FAILED, &[]),
                (failures, FAILED, &[]),
            ],
        );
        assert_row(FAILED, &[]);
    }

    #[test]
    fn after_yours_this_relay_serves_on_and_forwards_once() {
        use Action::{Forward, HangUp, Kill, StopReading, TakeName};
        use Event::{
            Drained, KillFailed, Killed, NameHeld, Named, Offer, OldEnded, Refused, WaitOver,
            Wrong, Yours,
        };
        let unexpected: &[Event] = &[Offer, Refused, Yours, Wrong];
        assert_row(
            State::Serving,
            &[
                (&[Drained], State::Parting, &[Forward, HangUp]),
                (&[OldEnded], State::Naming, &[Forward, HangUp, TakeName]),
                (&[WaitOver], ending(false, false), &[Kill]),
                (unexpected, State::Serving, &[StopReading]),
            ],
        );
        assert_row(
            State::Parting,
            &[
                (&[OldEnded], State::Naming, &[TakeName]),
                (&[WaitOver], ending(false, true), &[Kill]),
            ],
        );
        let wait: &[Action] = &[Action::Wait(Wait::KilledEnd)];
        for killed in [false, true] {
            let last: &[Action] = &[Forward, HangUp, TakeName];
            let over = |last| {
                if killed {
                    (State::Naming, last)
                } else {
                    (ending(false, last == [TakeName]), &[Kill][..])
                }
            };
            let (next, actions) = over(last);
            assert_row(
                ending(killed, false),
                &[
                    (&[OldEnded], State::Naming, last),
                    (&[WaitOver], next, actions),
                    (&[Killed], ending(true, false), wait),
                    (&[KillFailed], ending(killed, false), wait),
                    (&[Drained], ending(killed, true), &[Forward, HangUp]),
                    (unexpected, ending(killed, false), &[StopReading]),
                ],
            );
            let last: &[Action] = &[TakeName];
            let (next, actions) = over(last);
            assert_row(
                ending(killed, true),
                &[
                    (&[OldEnded], State::Naming, last),
                    (&[WaitOver], next, actions),
                    (&[Killed], ending(true, true), wait),
                    (&[KillFailed], ending(killed, true), wait),
                ],
            );
        }
        assert_row(
            State::Naming,
            &[
                (&[Named], OWNER, &[]),
                (&[NameHeld], State::Naming, &[Action::Wait(Wait::Name)]),
                (&[WaitOver], State::Naming, &[TakeName]),
            ],
        );
        assert_row(OWNER, &[]);
    }
}
