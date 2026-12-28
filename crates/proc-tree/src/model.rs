//! The model test of the selection: [`Reference`] is a second, plain
//! implementation of the same rules that names every process by its pid and
//! creation stamp, so a reused pid cannot mislead it. The test runs it beside
//! the crate's own over small random worlds.

use std::collections::HashSet;

use crate::{Known, Protected, Row, fenced, grow, release_from, remember, select};

/// A process, whatever its pid names later.
type Id = (u32, u64);

fn id(row: &Row) -> Id {
    (row.pid, row.created)
}

/// How many worlds the test runs, one per seed.
const WORLDS: u64 = 40_000;

/// The pids a world gives out: few, so they are soon reused.
const PIDS: std::ops::Range<u32> = 10..24;

/// A parent no world lists.
const OUTSIDE: u32 = 2;

/// A seeded sequence of random numbers (the `SplitMix64` generator).
struct Dice(u64);

impl Dice {
    /// A number below `sides`.
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        let sides = u64::try_from(sides).expect("a small number");
        usize::try_from(mixed % sides).expect("a small number")
    }

    /// True once in `sides` times.
    fn one_in(&mut self, sides: usize) -> bool {
        self.roll(sides) == 0
    }

    /// One of `from`; `None` when it is empty.
    fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.roll(from.len())])
    }
}

/// A running process: its row as a listing shows it now, and the console host
/// it is on, which its row names only once it has recorded it.
#[derive(Clone, Copy)]
struct Process {
    row: Row,
    console: Option<u32>,
}

/// The processes that run, and the pids held open by a pin, which are not
/// given out again.
struct World {
    dice: Dice,
    now: u64,
    running: Vec<Process>,
    held: HashSet<u32>,
}

impl World {
    fn new(seed: u64) -> Self {
        let mut world = Self {
            dice: Dice(seed),
            now: 100,
            running: Vec::new(),
            held: HashSet::new(),
        };
        for _ in 0..4 {
            world.birth();
        }
        world
    }

    /// Starts a process with a free pid under `parent`, on console `console`.
    fn start(&mut self, parent: u32, console: Option<u32>) -> Option<u32> {
        let free: Vec<u32> = PIDS
            .filter(|pid| !self.held.contains(pid))
            .filter(|&pid| self.running.iter().all(|process| process.row.pid != pid))
            .collect();
        let pid = self.dice.pick(&free)?;
        self.now += 10;
        let row = Row {
            pid,
            parent: Some(parent),
            created: self.now,
            console_host: None,
            session: None,
            undecided: true,
        };
        self.running.push(Process { row, console });
        // Half of them have recorded their console by the first listing.
        if self.dice.one_in(2) {
            self.record_at(self.running.len() - 1);
        }
        Some(pid)
    }

    /// A process starts: a child of a running one or of one no listing
    /// shows, on its parent's console or on one of its own, whose host is its
    /// own child and starts after it.
    fn birth(&mut self) {
        let running = self.running.clone();
        let parent = self.dice.pick(&running).filter(|_| !self.dice.one_in(5));
        let pid = parent.map_or(OUTSIDE, |parent| parent.row.pid);
        let inherited = parent.and_then(|parent| parent.console);
        let Some(child) = self.start(pid, inherited) else {
            return;
        };
        if self.dice.one_in(3)
            && let Some(host) = self.start(child, None)
        {
            for process in &mut self.running {
                if process.row.pid == child {
                    process.console = Some(host);
                    process.row.console_host = None;
                    process.row.undecided = true;
                }
            }
        }
    }

    /// A process records the console host it is on.
    fn record(&mut self) {
        let undecided: Vec<usize> = (0..self.running.len())
            .filter(|&at| self.running[at].row.undecided)
            .collect();
        if let Some(at) = self.dice.pick(&undecided) {
            self.record_at(at);
        }
    }

    fn record_at(&mut self, at: usize) {
        let process = &mut self.running[at];
        process.row.console_host = process.console;
        process.row.undecided = false;
    }

    /// A process exits. A console host does not while a program is on its
    /// console, unless a kill ends it (see [`Self::kill`]).
    fn exit(&mut self) {
        let hosts: HashSet<u32> = self.running.iter().filter_map(|p| p.console).collect();
        let free: Vec<u32> = self
            .running
            .iter()
            .map(|process| process.row.pid)
            .filter(|pid| !hosts.contains(pid))
            .collect();
        if let Some(pid) = self.dice.pick(&free) {
            self.running.retain(|process| process.row.pid != pid);
        }
    }

    /// Up to `most` things happen.
    fn pass(&mut self, most: usize) {
        for _ in 0..self.dice.roll(most + 1) {
            match self.dice.roll(6) {
                0..=2 => self.birth(),
                3 => self.record(),
                _ => self.exit(),
            }
        }
    }

    /// Every process of `pinned` ends.
    fn kill(&mut self, pinned: &[Id]) {
        self.running
            .retain(|process| !pinned.contains(&id(&process.row)));
    }

    fn listing(&self) -> Vec<Row> {
        self.running.iter().map(|process| process.row).collect()
    }

    fn running(&self) -> HashSet<Id> {
        self.running
            .iter()
            .map(|process| id(&process.row))
            .collect()
    }

    /// Up to two running processes to spare, `root` never by choice: by pid
    /// and stamp, by pid alone, or by a stamp that is no process's.
    fn protected(&mut self, root: u32) -> Vec<Protected> {
        let rows: Vec<Row> = self.listing();
        let others: Vec<Row> = rows.into_iter().filter(|row| row.pid != root).collect();
        (0..self.dice.roll(3))
            .filter_map(|_| {
                let row = self.dice.pick(&others)?;
                Some(match self.dice.roll(5) {
                    0 => (row.pid, None),
                    1 => (row.pid, Some(row.created - 5)),
                    _ => (row.pid, Some(row.created)),
                })
            })
            .collect()
    }
}

/// The reference selection.
struct Reference {
    root: Row,
    /// Every process ever listed, each once, on the latest console host any
    /// listing named for it.
    known: Vec<Row>,
    pinned: Vec<Id>,
}

impl Reference {
    fn new(root: Row) -> Self {
        Self {
            root,
            known: vec![root],
            pinned: vec![id(&root)],
        }
    }

    fn learn(&mut self, rows: &[Row]) {
        for row in rows {
            match self.known.iter_mut().find(|known| id(known) == id(row)) {
                Some(known) => {
                    known.console_host = row.console_host.or(known.console_host);
                    known.undecided = row.undecided;
                }
                None => self.known.push(*row),
            }
        }
        // Only a process this listing shows can still be on any console.
        let listed: HashSet<Id> = rows.iter().map(id).collect();
        for known in &mut self.known {
            known.undecided &= listed.contains(&id(known));
        }
    }

    /// Pins what joins the pinned processes in the listing `rows` and still
    /// runs.
    fn take(&mut self, rows: &[Row], running: &HashSet<Id>, protected: &[Protected]) {
        let mut listed = rows.to_vec();
        for known in &self.known {
            let gone = rows.iter().all(|row| id(row) != id(known));
            if gone && self.pinned.contains(&id(known)) {
                listed.push(*known);
            }
        }
        let joined = Tree::grown(&listed, &self.pinned).kept(protected, rows);
        self.pinned
            .extend(joined.into_iter().filter(|joined| running.contains(joined)));
        self.learn(rows);
    }

    /// Lets go of every pinned process a protected one claims in the tree of
    /// all known ones. The root itself is never protected in a world.
    fn release(&mut self, protected: &[Protected]) {
        let root = id(&self.root);
        let kept = Tree::grown(&self.known, &[root]).kept(protected, &self.known);
        self.pinned
            .retain(|pinned| *pinned == root || kept.contains(pinned));
    }
}

/// A process below the tree's anchors, and what put it there.
struct Below<'a> {
    row: &'a Row,
    through: Id,
    by_console: bool,
}

/// What hangs below a set of anchors among `processes`.
struct Tree<'a> {
    processes: &'a [Row],
    anchors: Vec<&'a Row>,
    below: Vec<Below<'a>>,
}

impl<'a> Tree<'a> {
    /// The process `pid` named when `row` was created.
    fn at_birth(processes: &'a [Row], pid: Option<u32>, row: &Row) -> Option<&'a Row> {
        processes
            .iter()
            .filter(|process| Some(process.pid) == pid && process.created <= row.created)
            .max_by_key(|process| process.created)
    }

    fn parent(processes: &'a [Row], row: &Row) -> Option<&'a Row> {
        Self::at_birth(processes, row.parent, row)
    }

    /// The console host `row` is on: the one it started for itself, else the
    /// one that ran before it.
    fn host(processes: &'a [Row], row: &Row) -> Option<&'a Row> {
        let host = row.console_host;
        processes
            .iter()
            .filter(|process| Some(process.pid) == host)
            .filter(|process| Self::parent(processes, process).map(id) == Some(id(row)))
            .max_by_key(|process| process.created)
            .or_else(|| Self::at_birth(processes, host, row))
    }

    /// Everything that reaches an anchor through parents and older console
    /// hosts; a process whose parent does hangs below that parent.
    fn grown(processes: &'a [Row], anchors: &[Id]) -> Self {
        let older_host =
            |row: &Row| Self::host(processes, row).filter(|host| host.created <= row.created);
        let mut inside: HashSet<Id> = anchors.iter().copied().collect();
        loop {
            let before = inside.len();
            for row in processes {
                let links = [Self::parent(processes, row), older_host(row)];
                if links
                    .into_iter()
                    .flatten()
                    .any(|to| inside.contains(&id(to)))
                {
                    inside.insert(id(row));
                }
            }
            if inside.len() == before {
                break;
            }
        }
        let inside_only = |row: Option<&Row>| row.map(id).filter(|to| inside.contains(to));
        let below = processes
            .iter()
            .filter(|row| !anchors.contains(&id(row)))
            .filter_map(|row| {
                let parent = inside_only(Self::parent(processes, row));
                let host = inside_only(older_host(row));
                Some(Below {
                    row,
                    through: parent.or(host)?,
                    by_console: parent.is_none(),
                })
            })
            .collect();
        let anchors = processes
            .iter()
            .filter(|row| anchors.contains(&id(row)))
            .collect();
        Self {
            processes,
            anchors,
            below,
        }
    }

    fn host_id(&self, row: &Row) -> Option<Id> {
        Self::host(self.processes, row).map(id)
    }

    /// Every process above a protected one.
    fn above(&self, protected: &[Protected]) -> HashSet<Id> {
        let mut above: HashSet<Id> = HashSet::new();
        for below in &self.below {
            let mut at = Some(below).filter(|below| fenced(below.row, protected));
            while let Some(under) = at {
                at = self
                    .below
                    .iter()
                    .find(|below| id(below.row) == under.through);
                above.extend(at.map(|higher| id(higher.row)));
            }
        }
        above
    }

    /// Whether one of `out` has not recorded its console host.
    fn unrecorded(&self, out: &HashSet<Id>) -> bool {
        self.below
            .iter()
            .any(|below| below.row.undecided && out.contains(&id(below.row)))
    }

    /// Protected, below a claimed one, or in the tree only by a console a
    /// claimed one is on; by any console once one that leaves may be on any.
    fn claimed(&self, protected: &[Protected], above: &HashSet<Id>) -> HashSet<Id> {
        let mut claimed: HashSet<Id> = HashSet::new();
        loop {
            let any = self.unrecorded(&claimed) || self.unrecorded(above);
            let consoles: HashSet<Id> = self
                .below
                .iter()
                .filter(|below| claimed.contains(&id(below.row)))
                .filter_map(|below| self.host_id(below.row))
                .collect();
            let before = claimed.len();
            for below in &self.below {
                let by_console = below.by_console && (any || consoles.contains(&below.through));
                if by_console || fenced(below.row, protected) || claimed.contains(&below.through) {
                    claimed.insert(id(below.row));
                }
            }
            if claimed.len() == before {
                return claimed;
            }
        }
    }

    /// What of it no protected process claims; an anchor is on a console
    /// only while `listed` holds it.
    fn kept(&self, protected: &[Protected], listed: &[Row]) -> Vec<Id> {
        let present: HashSet<Id> = listed.iter().map(id).collect();
        // Spared alone: every process above a protected one, and the console
        // host of each claimed process and of each of those; every console
        // host when one of them all may be on any.
        let spared = self.above(protected);
        let claimed = self.claimed(protected, &spared);
        let any = self.unrecorded(&claimed) || self.unrecorded(&spared);
        let left = |row: &&Row| claimed.contains(&id(row)) || spared.contains(&id(row));
        let consoles: HashSet<Id> = self
            .below
            .iter()
            .map(|below| below.row)
            .filter(|row| any || left(row))
            .chain(
                self.anchors
                    .iter()
                    .copied()
                    .filter(|row| any && present.contains(&id(row))),
            )
            .filter_map(|row| self.host_id(row))
            .collect();
        self.below
            .iter()
            .map(|below| id(below.row))
            .filter(|id| !claimed.contains(id) && !spared.contains(id) && !consoles.contains(id))
            .collect()
    }
}

/// The crate's selection, driven as a snapshot drives it.
struct Tested {
    root: Row,
    members: Vec<Row>,
    known: Known,
}

impl Tested {
    fn new(root: Row) -> Self {
        Self {
            root,
            members: vec![root],
            known: Known::new(),
        }
    }

    fn pinned(&self) -> Vec<Id> {
        sorted(self.members.iter().map(id).collect())
    }

    fn take(&mut self, rows: &[Row], running: &HashSet<Id>, protected: &[Protected]) {
        let pids = if self.known.is_empty() {
            select(rows, self.root.pid, protected)
        } else {
            grow(rows, &self.members, protected)
        };
        let joined = rows.iter().filter(|row| pids.contains(&row.pid));
        let pinned = joined.filter(|row| row.pid != self.root.pid && running.contains(&id(row)));
        self.members.extend(pinned);
        remember(&mut self.known, rows);
    }

    fn release(&mut self, protected: &[Protected]) {
        let kept = release_from(&self.members, &self.known, self.root.pid, protected);
        self.members.retain(|member| kept.contains(&member.pid));
    }
}

fn sorted(mut ids: Vec<Id>) -> Vec<Id> {
    ids.sort_unstable();
    ids
}

/// Runs the world of `seed` and compares the pinned sets after every
/// listing and every release; how many processes the releases kept and let
/// go.
///
/// An entry that protects a pid without a stamp spares every process that
/// had the pid, in both: which of them it means cannot be told, and sparing
/// is the safe answer.
fn run(seed: u64) -> (usize, usize) {
    let mut world = World::new(seed);
    world.pass(8);
    let running = world.listing();
    let Some(root) = world.dice.pick(&running) else {
        return (0, 0);
    };
    let mut reference = Reference::new(root);
    let mut tested = Tested::new(root);
    let mut told = vec![format!("seed {seed}, root {root:?}")];
    let (mut kept, mut released) = (0, 0);

    for round in 0..=1 + world.dice.roll(2) {
        let protected = world.protected(root.pid);
        told.push(format!("round {round}, protected {protected:?}"));
        let listings = if round == 0 {
            1
        } else {
            1 + world.dice.roll(3)
        };
        for _ in 0..listings {
            world.held = reference.pinned.iter().map(|&(pid, _)| pid).collect();
            let rows = world.listing();
            world.pass(3);
            let running = world.running();
            told.push(format!("listed {rows:#?}\nran at the pin {running:?}"));
            reference.take(&rows, &running, &protected);
            tested.take(&rows, &running, &protected);
            let pinned = sorted(reference.pinned.clone());
            assert_eq!(
                tested.pinned(),
                pinned,
                "pinned otherwise: {}",
                told.join("\n")
            );
            world.held = pinned.iter().map(|&(pid, _)| pid).collect();
            world.pass(4);
        }
        if round == 0 {
            if world.dice.one_in(2) {
                world.kill(&reference.pinned);
            }
            continue;
        }
        let before = reference.pinned.len();
        reference.release(&protected);
        tested.release(&protected);
        let pinned = sorted(reference.pinned.clone());
        assert_eq!(
            tested.pinned(),
            pinned,
            "released otherwise: {}",
            told.join("\n")
        );
        kept += pinned.len();
        released += before - pinned.len();
    }
    (kept, released)
}

#[test]
fn the_selection_agrees_with_one_that_links_processes_by_identity() {
    let (mut kept, mut released) = (0, 0);
    for seed in 0..WORLDS {
        let (stayed, left) = run(seed);
        kept += stayed;
        released += left;
    }
    assert!(kept > 0 && released > 0, "kept {kept}, released {released}");
}
