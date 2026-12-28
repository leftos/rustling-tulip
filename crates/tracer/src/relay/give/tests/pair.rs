//! Both sides of a handover against each other: the two step functions, in every
//! order in which their messages, waits, failures and deaths can fall.
//!
//! The model keeps what the two carriers (`give` and `take`) promise: messages
//! arrive in order and before the end of the link, a dead process is only ever
//! seen dead, and a process the system agreed to end runs no more code.

use crate::relay::give::steps as old;
use crate::relay::take::steps as new;
use std::collections::{HashMap, HashSet, VecDeque};

/// How many connections a run accepts, over both relays.
const CONNECTIONS: u8 = 3;
/// How far the promised stamp is above the last one given, which leaves room
/// for every connection the old relay can have open.
const ROOM: u8 = CONNECTIONS;
/// What the wall clock may say at any moment: it can be set back.
const CLOCKS: [u8; 2] = [1, 100];

/// One relay's process.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own, and most combinations occur"
)]
struct Process<State, Event> {
    state: State,
    runs: bool,
    /// It died: by itself, or because the other ended it.
    died: bool,
    hung_up: bool,
    /// Messages that arrived and were not read.
    inbox: VecDeque<Event>,
    /// What came of its last action.
    outcome: Option<Event>,
    /// Whether it still reads the link, and watches the other's process.
    reads: bool,
    watches: bool,
    waits: bool,
    accepts: bool,
    /// The last stamp it gave.
    stamp: u8,
}

impl<State, Event> Process<State, Event> {
    fn new(state: State) -> Self {
        Self {
            state,
            runs: true,
            died: false,
            hung_up: false,
            inbox: VecDeque::new(),
            outcome: None,
            reads: true,
            watches: true,
            waits: false,
            accepts: false,
            stamp: 0,
        }
    }

    fn end(&mut self) {
        self.runs = false;
        self.accepts = false;
        self.hung_up = true;
    }

    fn die(&mut self) {
        self.end();
        self.died = true;
    }

    fn is_reachable(&self) -> bool {
        self.runs && !self.hung_up
    }

    fn is_accepting(&self) -> bool {
        self.runs && self.accepts
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own, and most combinations occur"
)]
struct World {
    old: Process<old::State, old::Event>,
    new: Process<new::State, new::Event>,
    /// The old accept loop was told to end and has not ended.
    old_stops: bool,
    old_drains: bool,
    old_frozen: bool,
    /// Connections the old relay accepted and has not answered.
    old_open: u8,
    /// How many more connections come.
    to_come: u8,
    promised: u8,
    /// `yours` reached a new relay that ran.
    yours_told: bool,
    drained_told: bool,
    new_forwards: bool,
    /// The first stamp the new relay gave.
    new_first: Option<u8>,
}

impl World {
    /// Every way in which a handover can begin: the new relay has asked.
    fn starts() -> Vec<Self> {
        let (old_state, old_actions) = old::begin();
        let (new_state, _) = new::begin();
        let mut world = Self {
            old: Process::new(old_state),
            new: Process::new(new_state),
            old_stops: false,
            old_drains: false,
            old_frozen: false,
            old_open: 0,
            to_come: CONNECTIONS,
            promised: 0,
            yours_told: false,
            drained_told: false,
            new_forwards: false,
            new_first: None,
        };
        world.old.accepts = true;
        world.new.waits = true;
        let mut refused = world.clone();
        refused.old.state = old::State::Over(old::End::ServingOn);
        refused.old.hung_up = true;
        refused.new.inbox.push_back(new::Event::Refused);
        let mut starts = world.old_does(old_actions);
        starts.push(refused);
        starts
    }

    /// Every world that one more thing happening makes of this one.
    fn next(&self) -> Vec<Self> {
        let mut worlds = Vec::new();
        for event in self.old_events() {
            worlds.extend(self.clone().old_steps(event));
        }
        for event in self.new_events() {
            worlds.extend(self.clone().new_steps(event));
        }
        if self.old.runs && !matches!(self.old.state, old::State::Over(_)) {
            let mut world = self.clone();
            world.old.die();
            worlds.push(world);
        }
        if self.new.runs && !matches!(self.new.state, new::State::Over(_)) {
            let mut world = self.clone();
            world.new.die();
            worlds.push(world);
        }
        worlds.extend(self.traffic());
        worlds
    }

    /// Connections that come, and events that are stamped.
    fn traffic(&self) -> Vec<Self> {
        let mut worlds = Vec::new();
        if self.to_come > 0 && self.old.is_accepting() {
            let mut world = self.clone();
            world.to_come -= 1;
            world.old_open += 1;
            worlds.push(world);
        }
        for clock in CLOCKS {
            if self.old.runs && self.old_open > 0 {
                worlds.push(self.clone().old_stamps(clock));
            }
            if self.to_come > 0 && self.new.is_accepting() {
                worlds.push(self.clone().new_stamps(clock));
            }
        }
        worlds
    }

    fn old_stamps(mut self, clock: u8) -> Self {
        let next = self.old.stamp + 1;
        self.old.stamp = if self.old_frozen {
            next
        } else {
            clock.max(next)
        };
        self.old_open -= 1;
        // The new relay's events count while they can still be sent, or were.
        if self.new.runs || self.new_forwards {
            let is_below = self.new_first.is_none_or(|first| self.old.stamp < first);
            assert!(is_below, "a stamp falls: {self:?}");
        }
        self
    }

    fn new_stamps(mut self, clock: u8) -> Self {
        self.to_come -= 1;
        self.new.stamp = clock.max(self.new.stamp + 1);
        self.new_first.get_or_insert(self.new.stamp);
        assert!(self.new.stamp > self.old.stamp, "a stamp falls: {self:?}");
        self
    }

    fn old_events(&self) -> Vec<old::Event> {
        use old::Event;
        let old = &self.old;
        if !old.runs || matches!(old.state, old::State::Over(_)) {
            return Vec::new();
        }
        if let Some(outcome) = old.outcome {
            return vec![outcome];
        }
        let mut events = Vec::new();
        if old.reads {
            events.extend(old.inbox.front());
            if old.inbox.is_empty() && self.new.hung_up {
                events.push(Event::Closed);
            }
        }
        let others = [
            (old.watches && !self.new.runs, Event::PeerEnded),
            (self.old_stops, Event::AcceptEnded),
            (self.old_drains && self.old_open == 0, Event::Drained),
            (old.waits, Event::WaitOver),
        ];
        events.extend(others.iter().filter(|(is, _)| *is).map(|(_, event)| *event));
        events
    }

    fn old_steps(mut self, event: old::Event) -> Vec<Self> {
        use old::{End, State};
        if self.old.outcome.take().is_none() {
            self.old_meets(event);
        }
        let (next, actions) = old::step(self.old.state, event);
        self.old.waits &= next == self.old.state;
        self.old.state = next;
        let mut worlds = self.old_does(actions);
        for world in &mut worlds {
            match world.old.state {
                State::Over(End::Gone) => world.old.end(),
                State::Over(End::ServingOn) => world.old.hung_up = true,
                _ => {}
            }
        }
        worlds
    }

    /// `event` happens, so that it does not happen again.
    fn old_meets(&mut self, event: old::Event) {
        use old::Event;
        match event {
            Event::PeerEnded => self.old.watches = false,
            Event::Closed => self.old.reads = false,
            Event::AcceptEnded => (self.old_stops, self.old.accepts) = (false, false),
            Event::Drained => self.old_drains = false,
            Event::WaitOver => self.old.waits = false,
            _ => drop(self.old.inbox.pop_front()),
        }
    }

    /// The worlds that can come of `actions` of the old relay.
    fn old_does(self, actions: &[old::Action]) -> Vec<Self> {
        let mut worlds = vec![self];
        for action in actions {
            let does = |world: Self| world.old_acts(*action);
            worlds = worlds.into_iter().flat_map(does).collect();
            for world in &worlds {
                world.assert_one_accepts();
            }
        }
        worlds
    }

    fn old_acts(mut self, action: old::Action) -> Vec<Self> {
        use old::Action;
        self.old.outcome = None;
        match action {
            Action::SendOffer => return self.old_sends(new::Event::Offer),
            Action::SendYours => {
                assert!(self.old_frozen, "a promised stamp can move: {self:?}");
                return self.old_sends(new::Event::Yours);
            }
            Action::SendDrained => return self.old_sends(new::Event::Drained),
            Action::Kill => return self.old_kills(),
            Action::Wait(_) => self.old.waits = true,
            Action::StopAccepting => self.old_stops = true,
            Action::FreezeStamps => {
                self.old_frozen = true;
                self.promised = self.old.stamp + ROOM;
            }
            Action::StartDrain => self.old_drains = true,
            Action::StopDrain => self.old_drains = false,
            Action::UseClock => self.old_frozen = false,
            Action::Accept => self.old.accepts = true,
        }
        vec![self]
    }

    /// The message is written, or its wait runs out first, or nobody is there.
    fn old_sends(self, message: new::Event) -> Vec<Self> {
        let mut late = self.clone();
        late.old.outcome = Some(old::Event::WaitOver);
        let mut sent = self;
        if sent.new.is_reachable() {
            sent.new.inbox.push_back(message);
            sent.yours_told |= message == new::Event::Yours;
            if message == new::Event::Drained {
                sent.drained_told = true;
                sent.old.outcome = Some(old::Event::Told);
            }
        } else {
            sent.old.outcome = Some(old::Event::Closed);
        }
        vec![sent, late]
    }

    fn old_kills(self) -> Vec<Self> {
        let mut refused = self.clone();
        refused.old.outcome = Some(old::Event::KillFailed);
        let mut killed = self;
        killed.old.outcome = Some(old::Event::Killed);
        if killed.new.runs {
            killed.new.die();
        }
        vec![killed, refused]
    }

    fn new_events(&self) -> Vec<new::Event> {
        use new::Event;
        let new = &self.new;
        if !new.runs || matches!(new.state, new::State::Over(_)) {
            return Vec::new();
        }
        if let Some(outcome) = new.outcome {
            return vec![outcome];
        }
        // What has arrived is read before a wait is looked at.
        if let Some(message) = new.inbox.front().filter(|_| new.reads) {
            return vec![*message];
        }
        let others = [
            (new.reads && self.old.hung_up, Event::Closed),
            (new.watches && !new.reads && !self.old.runs, Event::OldEnded),
            (new.waits, Event::WaitOver),
        ];
        let possible = others.iter().filter(|(is, _)| *is);
        possible.map(|(_, event)| *event).collect()
    }

    fn new_steps(mut self, event: new::Event) -> Vec<Self> {
        if self.new.outcome.take().is_none() {
            self.new_meets(event);
        }
        let (next, actions) = new::step(self.new.state, event);
        self.new.state = next;
        if next == new::FAILED {
            assert!(!self.new.accepts, "it accepted and gives up: {self:?}");
            self.new.end();
        }
        let mut worlds = vec![self];
        for action in actions {
            let does = |world: Self| world.new_acts(*action);
            worlds = worlds.into_iter().flat_map(does).collect();
            for world in &worlds {
                world.assert_one_accepts();
            }
        }
        worlds
    }

    /// `event` happens, so that it does not happen again.
    fn new_meets(&mut self, event: new::Event) {
        use new::Event;
        match event {
            Event::OldEnded => self.new.watches = false,
            Event::Closed => self.new.reads = false,
            Event::WaitOver => self.new.waits = false,
            _ => drop(self.new.inbox.pop_front()),
        }
    }

    fn new_acts(mut self, action: new::Action) -> Vec<Self> {
        use new::{Action, Event};
        self.new.outcome = None;
        match action {
            Action::SendTake => unreachable!("only the start sends it"),
            Action::Adopt => return self.new_tries(Event::Held, Event::Unusable),
            Action::SendAdopted => return self.new_sends(old::Event::Adopted),
            Action::SendServing => return self.new_sends(old::Event::Serving),
            Action::Kill => return self.new_kills(),
            Action::TakeName => {
                assert!(self.new.hung_up, "it still holds its link: {self:?}");
                assert!(!self.old.runs, "the old relay has the name: {self:?}");
                return self.new_tries(Event::Named, Event::NameHeld);
            }
            Action::Wait(_) => self.new.waits = true,
            Action::StartStamps => self.new.stamp = self.promised,
            Action::Accept => {
                assert!(self.yours_told, "it was promised nothing: {self:?}");
                self.new.accepts = true;
            }
            Action::StopReading => self.new.reads = false,
            Action::Forward => {
                let may = self.drained_told || !self.old.runs;
                assert!(may, "the old relay still sends: {self:?}");
                assert!(!self.new_forwards, "opened twice: {self:?}");
                self.new_forwards = true;
            }
            Action::HangUp => (self.new.hung_up, self.new.reads) = (true, false),
        }
        vec![self]
    }

    fn new_tries(self, good: new::Event, bad: new::Event) -> Vec<Self> {
        let with = |outcome| {
            let mut world = self.clone();
            world.new.outcome = Some(outcome);
            world
        };
        vec![with(good), with(bad)]
    }

    fn new_sends(self, message: old::Event) -> Vec<Self> {
        let mut late = self.clone();
        late.new.outcome = Some(new::Event::WaitOver);
        let mut sent = self;
        if sent.old.is_reachable() {
            sent.old.inbox.push_back(message);
        } else {
            sent.new.outcome = Some(new::Event::Closed);
        }
        vec![sent, late]
    }

    fn new_kills(self) -> Vec<Self> {
        let mut refused = self.clone();
        refused.new.outcome = Some(new::Event::KillFailed);
        let mut killed = self;
        killed.new.outcome = Some(new::Event::Killed);
        if killed.old.runs {
            killed.old.die();
        }
        vec![killed, refused]
    }

    fn assert_one_accepts(&self) {
        let both = self.old.is_accepting() && self.new.is_accepting();
        assert!(!both, "two relays accept: {self:?}");
    }

    /// Asserts what must hold once nothing more can happen.
    fn assert_well_ended(&self) {
        let old_is_done = !self.old.runs || matches!(self.old.state, old::State::Over(_));
        let new_is_done = !self.new.runs || matches!(self.new.state, new::State::Over(_));
        assert!(old_is_done && new_is_done, "stuck: {self:?}");
        if self.new.runs {
            assert!(self.new_forwards, "it keeps its events: {self:?}");
        }
        let one_accepts = self.old.is_accepting() || self.new.is_accepting();
        assert!(one_accepts || self.is_excused(), "nobody accepts: {self:?}");
    }

    /// Whether nobody may be left to accept: both died, or the old relay before
    /// `yours`, or the new one after `drained`.
    fn is_excused(&self) -> bool {
        if self.old.died {
            self.new.died || !self.yours_told
        } else {
            self.new.died && self.drained_told
        }
    }
}

#[test]
fn in_every_order_of_events_and_deaths_one_relay_accepts_and_order_holds() {
    let mut open = World::starts();
    let mut seen: HashSet<World> = open.iter().cloned().collect();
    // Which worlds lead to each world, by the hash set's own values.
    let mut before: HashMap<World, Vec<World>> = HashMap::new();
    let mut ended = Vec::new();
    while let Some(world) = open.pop() {
        let next = world.next();
        if next.is_empty() {
            world.assert_well_ended();
            ended.push(world);
            continue;
        }
        for after in next {
            before.entry(after.clone()).or_default().push(world.clone());
            if seen.insert(after.clone()) {
                open.push(after);
            }
        }
    }

    // A kill can be refused and a name be held any number of times, but no order
    // of events leads to where there is no way to an end.
    let mut ends: HashSet<World> = HashSet::new();
    while let Some(world) = ended.pop() {
        if ends.insert(world.clone()) {
            ended.extend(before.remove(&world).unwrap_or_default());
        }
    }
    assert_eq!(ends.len(), seen.len(), "some worlds never end");
    let owned = new::State::Over(new::End::Owner);
    assert!(seen.iter().any(|world| world.new.state == owned));
    let failed_late = |world: &World| world.yours_told && world.old.is_accepting();
    assert!(seen.iter().any(failed_late), "the old relay accepts again");
}
