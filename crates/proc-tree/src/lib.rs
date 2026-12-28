//! A process's descendant tree, selected only through links that prove
//! descent: a parent link to a member with the child created no earlier than
//! the parent, a console host that is a member, or a session a member leads.
//! On Windows the members are pinned with open handles and ended through
//! them, so a reused pid is never touched; on Unix each member is signalled
//! by pid only while its start time is still the one recorded.

/// One process as listed: its pid, its parent pid, an opaque creation stamp
/// (the creation `FILETIME` on Windows, the start time in whole seconds
/// since the epoch on Unix), its console host's pid, masked with `& !3`
/// (Windows, whatever its parent; `None` when it has none or it cannot be
/// read), its session id (Unix), and whether it is a console program that
/// has not recorded yet which console host it is on (Windows; always `false`
/// on Unix).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub pid: u32,
    pub parent: Option<u32>,
    pub created: u64,
    pub console_host: Option<u32>,
    pub session: Option<u32>,
    pub undecided: bool,
}

use std::collections::{BTreeMap, HashMap, HashSet};

#[cfg(test)]
#[expect(clippy::expect_used, reason = "the model's own numbers are small")]
mod model;
#[cfg(unix)]
pub mod unix;
#[cfg(windows)]
pub mod windows;

/// What a kill did: how many members it ended, how many had already exited,
/// how many it failed to end, and how many processes the last re-walk could
/// not tell from the tree's own (see [`candidates`]; one for a re-walk that
/// failed). `failed` counts the unsettled too, so a kill is whole only when
/// it is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub ended: usize,
    pub gone: usize,
    pub failed: usize,
    pub unsettled: usize,
}

impl Counts {
    /// These counts with `unsettled` processes left undecided, each counted
    /// as failed too.
    #[must_use]
    pub fn with_unsettled(self, unsettled: usize) -> Self {
        Self {
            failed: self.failed + unsettled,
            unsettled,
            ..self
        }
    }
}

/// A process spared with everything under it: its pid, and the creation
/// stamp it must still have to count (`None`: by pid alone).
pub type Protected = (u32, Option<u64>);

/// Whether a live process created at `created` is the one `stamp` names:
/// the same creation `FILETIME`.
#[cfg(windows)]
#[must_use]
pub fn stamp_matches(created: u64, stamp: u64) -> bool {
    created == stamp
}

/// Whether a live process started at `created` is the one `stamp` names:
/// `stamp` is no earlier than the start and at most two seconds after it
/// (both in whole seconds since the epoch), since the start time read can
/// fall a second low and a stamp written just after the start can cross
/// into the next second.
#[cfg(not(windows))]
#[must_use]
pub fn stamp_matches(created: u64, stamp: u64) -> bool {
    created <= stamp && stamp - created <= 2
}

/// Whether a protected entry's `stamp` covers a process created at
/// `created`: the same creation `FILETIME`.
#[cfg(windows)]
fn protects(created: u64, stamp: u64) -> bool {
    created == stamp
}

/// Whether a protected entry's `stamp` covers a process started at
/// `created`: no later than one second after the stamp, since a process
/// that reused the pid always starts later than the one the stamp names.
#[cfg(not(windows))]
fn protects(created: u64, stamp: u64) -> bool {
    created <= stamp.saturating_add(1)
}

/// The pids of `root`'s tree in `rows`, top down: `root` first and every
/// member after the member it joined through.
///
/// A row joins when its parent is a member and it was created no earlier than
/// that parent, or when its console host is a member created no later than
/// it, the parent first where both hold; once those links reach a fixed point, a row also joins when its
/// session id is the pid of a member that leads its own session and was
/// created no later than it, and the two steps repeat until nothing joins.
/// The expansion never walks up from `root`.
/// Then pids 0, 4 and 1 and every row `protected` names (with its stamp,
/// when one is given) leave with their whole member subtree and every member
/// on the path from `root` down to them, and so does every row joined
/// through a session or a console host that one of the fenced rows or the
/// rows under them is on, with its own subtree. A row on such a console host
/// that joined through its parent stays, but the host itself leaves, since
/// ending it would end every program on its console; it leaves alone, sparing
/// neither its parent nor the rows under it. The rows on a path taint
/// nothing, but the console host each is on leaves alone in the same way.
/// A row that leaves for a protected one, fenced, cut or on the path, while
/// it is undecided (see [`Row`]) may be on any console: every console host a
/// joined row or a member is on then leaves alone in the same way, and every
/// row joined through a console host leaves with its subtree.
/// `root` itself stays unless it is fenced, which leaves nothing. A
/// `root` missing from `rows` gives an empty list.
#[must_use]
pub fn select(rows: &[Row], root: u32, protected: &[Protected]) -> Vec<u32> {
    select_led(rows, root, &HashSet::new(), protected)
}

/// [`select`], where each row whose pid is in `led` leads the session of its
/// own pid besides the one its row names.
fn select_led(rows: &[Row], root: u32, led: &HashSet<u32>, protected: &[Protected]) -> Vec<u32> {
    let Some(root_row) = rows.iter().find(|row| row.pid == root) else {
        return Vec::new();
    };
    if fenced(root_row, protected) {
        return Vec::new();
    }
    let mut tree = vec![root];
    tree.extend(grow_led(rows, &[*root_row], led, protected));
    tree
}

/// The pids of the rows that join `members`' tree by the links [`select`]
/// follows, top down, none of `members` among them, without the rows
/// `protected` fences (see [`select`]), the rows under them, the rows on
/// the path from `members` down to them, and the console hosts they are on. The members' own rows stand in
/// for any of `rows` listed under their pids.
#[must_use]
pub fn grow(rows: &[Row], members: &[Row], protected: &[Protected]) -> Vec<u32> {
    grow_led(rows, members, &HashSet::new(), protected)
}

/// [`grow`], with `led` as [`select_led`] takes it.
fn grow_led(
    rows: &[Row],
    members: &[Row],
    led: &HashSet<u32>,
    protected: &[Protected],
) -> Vec<u32> {
    let joined = expand(rows, members, led);
    let pids: HashSet<u32> = members.iter().map(|member| member.pid).collect();
    // A member's own row can be from before it recorded its host, and one
    // that exited is on no console: the listing says where each is.
    let member_hosts = rows
        .iter()
        .filter(|row| pids.contains(&row.pid))
        .filter_map(|row| row.console_host);
    prune(&joined, member_hosts, protected)
}

/// Whether a row of `rows` that leaves the tree of `members` for a
/// `protected` one is undecided, so that every console is spared for it (see
/// [`select`]).
#[cfg(windows)]
fn spares_undecided(rows: &[Row], members: &[Row], protected: &[Protected]) -> bool {
    let led = HashSet::new();
    let joined = expand(rows, members, &led);
    let path = path_down(&joined, protected);
    let cut = cuts(&joined, &path, protected);
    Tainted::by(&joined, &cut, &path, protected).any_console
}

/// The pids of `members` that stay, top down: the selection (see
/// [`select`]) runs from `root`, with `protected`, over the rows of the
/// first of `listings` (the snapshot's), each replaced by the row of the
/// second (the latest) under its pid and joined by the second's other rows,
/// and each member's own row (`root`'s and the rows every other member was
/// selected by) in place of any listed under its pid. A member the
/// selection leaves out (fenced, under a fenced row, on the path to one, or
/// its console host) is released; one whose only link has exited since is
/// still reached through the snapshot's listing. A member in `led` has led a
/// session of its own since it was selected: it is still reached by the row
/// it joined by, and reaches that session's rows.
#[must_use]
pub fn release(
    members: &[Row],
    led: &[u32],
    listings: [&[Row]; 2],
    root: u32,
    protected: &[Protected],
) -> Vec<u32> {
    let pids: HashSet<u32> = members.iter().map(|member| member.pid).collect();
    let mut by_pid: HashMap<u32, Row> = HashMap::new();
    for row in listings.into_iter().flatten().chain(members) {
        by_pid.insert(row.pid, *row);
    }
    let rows: Vec<Row> = by_pid.into_values().collect();
    let led = led.iter().copied().collect();
    select_led(&rows, root, &led, protected)
        .into_iter()
        .filter(|pid| pids.contains(pid))
        .collect()
}

/// A process, whatever its pid names later: its pid and creation stamp.
pub type Identity = (u32, u64);

/// Every process any listing held, each once.
pub type Known = BTreeMap<Identity, Row>;

fn identity(row: &Row) -> Identity {
    (row.pid, row.created)
}

/// Adds the listing `rows` to `known`. A process already there takes its new
/// row, and keeps its console host when the new row names none. One that
/// `rows` lacks has exited, so it is on no console and no longer undecided.
pub fn remember(known: &mut Known, rows: &[Row]) {
    for row in known.values_mut() {
        row.undecided = false;
    }
    for row in rows {
        let earlier = known.get(&identity(row)).and_then(|row| row.console_host);
        let merged = Row {
            console_host: row.console_host.or(earlier),
            ..*row
        };
        known.insert(identity(row), merged);
    }
}

/// [`release`] over every process `known` holds, whether or not it still
/// runs and whether or not its pid was reused since.
///
/// Once a member, a process is released only because a row `protected`
/// fences claims it, never because a row that linked it is gone. A known
/// process that is no member is never among the pids returned. An entry that
/// protects a pid without a stamp spares every process that had it.
#[must_use]
pub fn release_from(
    members: &[Row],
    known: &Known,
    root: u32,
    protected: &[Protected],
) -> Vec<u32> {
    let pids: HashSet<u32> = members.iter().map(|member| member.pid).collect();
    let mut processes = known.clone();
    for member in members {
        // A member no listing held is in no newest one either.
        processes.entry(identity(member)).or_insert(Row {
            undecided: false,
            ..*member
        });
    }
    let (rows, protected) = told_apart(&processes, members, protected);
    select(&rows, root, &protected)
        .into_iter()
        .filter(|pid| pids.contains(pid))
        .collect()
}

/// The rows of `processes` with a pid of its own each, every link pointing at
/// the very process it means, and `protected` for them. A member keeps its
/// pid; of the others that shared one, all but one get a pid nothing uses,
/// and the entries that protect the shared pid are repeated for it.
fn told_apart(
    processes: &Known,
    members: &[Row],
    protected: &[Protected],
) -> (Vec<Row>, Vec<Protected>) {
    let taken: HashSet<u32> = processes
        .keys()
        .map(|&(pid, _)| pid)
        .chain(protected.iter().map(|&(pid, _)| pid))
        .collect();
    let mut spare = (0..=u32::MAX).rev().filter(|pid| !taken.contains(pid));
    let mut holders: HashMap<u32, Identity> = HashMap::new();
    for process in members
        .iter()
        .map(identity)
        .chain(processes.keys().copied())
    {
        holders.entry(process.0).or_insert(process);
    }
    let pids: HashMap<Identity, u32> = processes
        .keys()
        .filter_map(|&process| {
            let holds = holders.get(&process.0) == Some(&process);
            let pid = if holds { process.0 } else { spare.next()? };
            Some((process, pid))
        })
        .collect();

    let pid_of = |row: &Row| pids.get(&identity(row)).copied();
    let rows = processes
        .values()
        .filter_map(|row| {
            Some(Row {
                pid: pid_of(row)?,
                parent: at_birth(processes, row.parent, row).and_then(pid_of),
                console_host: host_of(processes, row).and_then(pid_of),
                session: at_birth(processes, row.session, row).and_then(pid_of),
                ..*row
            })
        })
        .collect();
    let mut entries = protected.to_vec();
    for (&(shared, _), &pid) in pids.iter().filter(|&(process, &pid)| process.0 != pid) {
        let naming = protected.iter().filter(|&&(named, _)| named == shared);
        entries.extend(naming.map(|&(_, stamp)| (pid, stamp)));
    }
    (rows, entries)
}

/// The process of `processes` that `pid` named when `row` was created: the
/// latest under that pid created no later than it.
fn at_birth<'a>(processes: &'a Known, pid: Option<u32>, row: &Row) -> Option<&'a Row> {
    let pid = pid?;
    let (_, process) = processes.range((pid, 0)..=(pid, row.created)).next_back()?;
    Some(process)
}

/// The console host `row` is on: the process of that pid it is the parent of,
/// since a program's own console host starts after it, else the one that ran
/// when it was created.
fn host_of<'a>(processes: &'a Known, row: &Row) -> Option<&'a Row> {
    let host = row.console_host?;
    let is_own = |process: &&Row| {
        at_birth(processes, process.parent, process)
            .is_some_and(|parent| identity(parent) == identity(row))
    };
    processes
        .range((host, row.created)..=(host, u64::MAX))
        .rev()
        .map(|(_, process)| process)
        .find(is_own)
        .or_else(|| at_birth(processes, Some(host), row))
}

/// The pids of the rows of `rows` that may belong to the tree of a root
/// created at `root_created` but cannot be told from it yet: each is
/// undecided (see [`Row`]), created no earlier than the root, none of
/// `members`, not fenced by `protected`, and an orphan: its parent is not
/// listed, or is listed but younger than it, so its pid was reused. Its only
/// link can be the console host it has still to record.
#[must_use]
pub fn candidates(
    rows: &[Row],
    root_created: u64,
    members: &[Row],
    protected: &[Protected],
) -> Vec<u32> {
    let pinned: HashSet<u32> = members.iter().map(|member| member.pid).collect();
    let created: HashMap<u32, u64> = rows.iter().map(|row| (row.pid, row.created)).collect();
    let orphan = |row: &Row| {
        row.parent
            .and_then(|parent| created.get(&parent))
            .is_none_or(|&parent| parent > row.created)
    };
    rows.iter()
        .filter(|row| row.undecided && row.created >= root_created)
        .filter(|row| !pinned.contains(&row.pid) && !fenced(row, protected))
        .filter(|row| orphan(row))
        .map(|row| row.pid)
        .collect()
}

/// The link a row joined through: its parent, its console host or its
/// session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    Parent,
    Console,
    Session,
}

/// A row that joined, the pid it joined through, and how.
struct Joined<'a> {
    row: &'a Row,
    through: u32,
    via: Via,
}

/// The expansion's state: the members' creation stamps, those of the
/// members that lead their own session, the pids that lead one whatever their
/// rows say, and the rows joined so far.
struct Growth<'a> {
    created: HashMap<u32, u64>,
    leaders: HashMap<u32, u64>,
    led: &'a HashSet<u32>,
    joined: Vec<Joined<'a>>,
}

impl<'a> Growth<'a> {
    /// One pass over `candidates`, joining each that `link` gives a member and
    /// the way it links to it; whether any joined.
    fn admit(
        &mut self,
        candidates: &[&'a Row],
        link: impl Fn(&Self, &Row) -> Option<(u32, Via)>,
    ) -> bool {
        let before = self.joined.len();
        for &row in candidates {
            if self.created.contains_key(&row.pid) {
                continue;
            }
            if let Some((through, via)) = link(self, row) {
                self.created.insert(row.pid, row.created);
                if leads(row) || self.led.contains(&row.pid) {
                    self.leaders.insert(row.pid, row.created);
                }
                self.joined.push(Joined { row, through, via });
            }
        }
        self.joined.len() > before
    }

    /// Joins every one of `candidates` that reaches a member by parents and
    /// console hosts. One whose parent does so too waits for it and joins
    /// through it, so the order of the pids decides nothing.
    fn admit_kin(&mut self, candidates: &[&'a Row]) {
        let mut reached = self.created.clone();
        loop {
            let before = reached.len();
            for row in candidates {
                if !reached.contains_key(&row.pid) && kin_link(row, &reached).is_some() {
                    reached.insert(row.pid, row.created);
                }
            }
            if reached.len() == before {
                break;
            }
        }
        let parent_first = |growth: &Self, row: &Row| {
            kin_link(row, &growth.created)
                .filter(|&(_, via)| via == Via::Parent || parent_link(row, &reached).is_none())
        };
        // Two rows that name each other as parent would wait for ever.
        let any = |growth: &Self, row: &Row| kin_link(row, &growth.created);
        while self.admit(candidates, parent_first) || self.admit(candidates, any) {}
    }
}

/// Each row that joins `members`, in the order they joined: parent and
/// console-host links to a fixed point (see [`Growth::admit_kin`]), then one pass of session links,
/// repeated until nothing joins. A row or member in `led` leads the session of
/// its own pid.
fn expand<'a>(rows: &'a [Row], members: &[Row], led: &'a HashSet<u32>) -> Vec<Joined<'a>> {
    let mut growth = Growth {
        created: members
            .iter()
            .map(|member| (member.pid, member.created))
            .collect(),
        leaders: members
            .iter()
            .filter(|member| leads(member) || led.contains(&member.pid))
            .map(|member| (member.pid, member.created))
            .collect(),
        led,
        joined: Vec::new(),
    };
    let mut by_pid: HashMap<u32, &Row> = HashMap::new();
    for row in rows
        .iter()
        .filter(|row| !growth.created.contains_key(&row.pid))
    {
        by_pid.entry(row.pid).or_insert(row);
    }
    let mut candidates: Vec<&Row> = by_pid.into_values().collect();
    candidates.sort_unstable_by_key(|row| row.pid);
    loop {
        growth.admit_kin(&candidates);
        let by_session = |growth: &Growth<'_>, row: &Row| {
            session_link(row, &growth.leaders).map(|leader| (leader, Via::Session))
        };
        if !growth.admit(&candidates, by_session) {
            return growth.joined;
        }
    }
}

/// Whether `row` leads its own session.
fn leads(row: &Row) -> bool {
    row.session == Some(row.pid)
}

/// The member `row` joins through by kin: its parent when that is a member
/// created no later than `row`, else its console host when that is a member
/// created no later than `row`; with which of the two it was.
fn kin_link(row: &Row, created: &HashMap<u32, u64>) -> Option<(u32, Via)> {
    let parent = parent_link(row, created).map(|parent| (parent, Via::Parent));
    parent.or_else(|| older(row.console_host, row, created).map(|host| (host, Via::Console)))
}

/// `row`'s parent when that is a member created no later than `row`.
fn parent_link(row: &Row, created: &HashMap<u32, u64>) -> Option<u32> {
    older(row.parent, row, created)
}

/// `pid` when it is a member's created no later than `row`.
fn older(pid: Option<u32>, row: &Row, created: &HashMap<u32, u64>) -> Option<u32> {
    pid.filter(|pid| created.get(pid).is_some_and(|&stamp| stamp <= row.created))
}

/// The member `row` joins through by its session: the session's leader
/// when that is a member (`leaders`) created no later than `row`.
fn session_link(row: &Row, leaders: &HashMap<u32, u64>) -> Option<u32> {
    row.session
        .filter(|leader| *leader != row.pid)
        .filter(|leader| {
            leaders
                .get(leader)
                .is_some_and(|&stamp| stamp <= row.created)
        })
}

/// Whether `row` is fenced: pid 0, 4 or 1, or named in `protected` with no
/// stamp or with a stamp that covers its creation (see [`protects`]).
fn fenced(row: &Row, protected: &[Protected]) -> bool {
    matches!(row.pid, 0 | 1 | 4)
        || protected.iter().any(|&(pid, stamp)| {
            pid == row.pid && stamp.is_none_or(|stamp| protects(row.created, stamp))
        })
}

/// The pids of `joined` without the rows [`cuts`] gives, the rows on the
/// path down to a fenced row, and the console hosts any of those rows are on;
/// all the hosts of `joined`, and `member_hosts`, when one of those rows is
/// undecided.
fn prune(
    joined: &[Joined<'_>],
    member_hosts: impl Iterator<Item = u32>,
    protected: &[Protected],
) -> Vec<u32> {
    let path = path_down(joined, protected);
    let cut = cuts(joined, &path, protected);
    let tainted = Tainted::by(joined, &cut, &path, protected);
    let mut hosts = tainted.consoles;
    if tainted.any_console {
        hosts.extend(member_hosts);
        hosts.extend(joined.iter().filter_map(|joined| joined.row.console_host));
    }
    hosts.extend(
        joined
            .iter()
            .filter(|joined| path.contains(&joined.row.pid))
            .filter_map(|joined| joined.row.console_host),
    );
    joined
        .iter()
        .map(|joined| joined.row.pid)
        .filter(|pid| !cut.contains(pid) && !path.contains(pid) && !hosts.contains(pid))
        .collect()
}

/// The pids of the rows of `joined` that lead down to a fenced row.
fn path_down(joined: &[Joined<'_>], protected: &[Protected]) -> HashSet<u32> {
    let via: HashMap<u32, u32> = joined
        .iter()
        .map(|joined| (joined.row.pid, joined.through))
        .collect();
    let mut path: HashSet<u32> = HashSet::new();
    for fenced_row in joined.iter().filter(|joined| fenced(joined.row, protected)) {
        let mut at = via.get(&fenced_row.row.pid).copied();
        while let Some(pid) = at.filter(|pid| via.contains_key(pid)) {
            if !path.insert(pid) {
                break;
            }
            at = via.get(&pid).copied();
        }
    }
    path
}

/// The rows of `joined` to leave out, to a fixed point whatever their
/// order: each fenced row, each row joined through one left out, and each
/// row joined through its session or its console host when a fenced row or
/// one left out, however that one joined, is in that session or on that
/// host, or through any console host when such a row, or one of `path`, is
/// undecided. The tainted hosts themselves are not among them: [`prune`] leaves
/// them out alone, so nothing under them is cut for it.
fn cuts(joined: &[Joined<'_>], path: &HashSet<u32>, protected: &[Protected]) -> HashSet<u32> {
    let mut cut: HashSet<u32> = HashSet::new();
    loop {
        let tainted = Tainted::by(joined, &cut, path, protected);
        let before = cut.len();
        for joined in joined {
            if left_out(joined, &cut, &tainted, protected) {
                cut.insert(joined.row.pid);
            }
        }
        if cut.len() == before {
            return cut;
        }
    }
}

/// The sessions and the console hosts that hold a row of the joined ones
/// that is fenced or cut. A row joined through one is cut; such a console
/// host is itself left out, since ending it ends every program on it.
struct Tainted {
    sessions: HashSet<u32>,
    consoles: HashSet<u32>,
    /// A row that leaves is undecided, so it may be on any console.
    any_console: bool,
}

impl Tainted {
    /// What the rows of `joined` that are fenced or in `cut` taint; every
    /// console too when one of them, or of `path`, is undecided.
    fn by(
        joined: &[Joined<'_>],
        cut: &HashSet<u32>,
        path: &HashSet<u32>,
        protected: &[Protected],
    ) -> Self {
        let out: Vec<&Row> = joined
            .iter()
            .map(|joined| joined.row)
            .filter(|row| cut.contains(&row.pid) || fenced(row, protected))
            .collect();
        Self {
            sessions: out.iter().filter_map(|row| row.session).collect(),
            consoles: out.iter().filter_map(|row| row.console_host).collect(),
            any_console: out.iter().any(|row| row.undecided)
                || joined
                    .iter()
                    .any(|joined| joined.row.undecided && path.contains(&joined.row.pid)),
        }
    }

    /// Whether `joined` joined through a session or a console host tainted
    /// here.
    fn holds(&self, joined: &Joined<'_>) -> bool {
        match joined.via {
            Via::Parent => false,
            Via::Console => self.any_console || self.consoles.contains(&joined.through),
            Via::Session => self.sessions.contains(&joined.through),
        }
    }
}

/// Whether `joined` is left out: fenced, joined through a row in `cut`, or
/// joined through a `tainted` session or console host.
fn left_out(
    joined: &Joined<'_>,
    cut: &HashSet<u32>,
    tainted: &Tainted,
    protected: &[Protected],
) -> bool {
    fenced(joined.row, protected) || cut.contains(&joined.through) || tainted.holds(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, parent: u32, created: u64) -> Row {
        Row {
            pid,
            parent: Some(parent),
            created,
            console_host: None,
            session: None,
            undecided: false,
        }
    }

    /// A row in session `session`.
    fn in_session(pid: u32, parent: u32, created: u64, session: u32) -> Row {
        Row {
            session: Some(session),
            ..row(pid, parent, created)
        }
    }

    fn hosted(pid: u32, parent: u32, created: u64, console_host: u32) -> Row {
        Row {
            console_host: Some(console_host),
            ..row(pid, parent, created)
        }
    }

    #[test]
    fn an_undecided_orphan_is_a_candidate_only_while_every_condition_holds() {
        let orphan = Row {
            undecided: true,
            ..row(30, 25, 130)
        };
        let root = row(10, 2, 100);
        let found = |orphan: Row, others: &[Row], members: &[Row], protected: &[Protected]| {
            let mut rows = vec![root, orphan];
            rows.extend(others);
            candidates(&rows, root.created, members, protected)
        };
        let members = [root];
        assert_eq!(found(orphan, &[], &members, &[]), [30]);
        let none = Vec::<u32>::new();

        let decided = Row {
            undecided: false,
            ..orphan
        };
        assert_eq!(found(decided, &[], &members, &[]), none, "decided");

        let as_old_as_the_root = Row {
            created: 100,
            ..orphan
        };
        assert_eq!(found(as_old_as_the_root, &[], &members, &[]), [30]);
        let older = Row {
            created: 99,
            ..orphan
        };
        assert_eq!(found(older, &[], &members, &[]), none, "older than root");

        assert_eq!(found(orphan, &[], &[root, orphan], &[]), none, "a member");

        assert_eq!(found(orphan, &[], &members, &[(30, None)]), none, "fenced");
        assert_eq!(found(orphan, &[], &members, &[(30, Some(90))]), [30]);

        let parent = [row(25, 2, 120)];
        assert_eq!(found(orphan, &parent, &members, &[]), none, "parent runs");
        let reused = [row(25, 2, 131)];
        assert_eq!(found(orphan, &reused, &members, &[]), [30]);
    }

    #[test]
    fn unsettled_processes_count_as_failed() {
        let counts = Counts {
            ended: 2,
            gone: 1,
            failed: 0,
            unsettled: 0,
        };
        assert_eq!(counts.with_unsettled(0), counts);
        let unsettled = counts.with_unsettled(1);
        assert_eq!((unsettled.failed, unsettled.unsettled), (1, 1));
        let both = Counts {
            failed: 3,
            ..counts
        }
        .with_unsettled(2);
        assert_eq!((both.failed, both.unsettled), (5, 2));
    }

    #[test]
    fn a_plain_parent_chain_is_the_tree() {
        let rows = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(12, 11, 120),
            row(99, 2, 130),
        ];
        assert_eq!(select(&rows, 10, &[]), [10, 11, 12]);
    }

    #[test]
    fn a_child_created_before_its_parent_is_not_a_member() {
        let rows = [row(10, 2, 100), row(11, 10, 90), row(12, 11, 120)];
        assert_eq!(select(&rows, 10, &[]), [10]);
    }

    #[test]
    fn an_orphan_joins_through_a_member_console_host() {
        let rows = [row(10, 2, 100), row(20, 10, 101), hosted(30, 25, 130, 20)];
        assert_eq!(select(&rows, 10, &[]), [10, 20, 30]);
    }

    #[test]
    fn a_console_host_outside_the_tree_pulls_nothing_in() {
        let rows = [row(10, 2, 100), row(50, 2, 101), hosted(30, 25, 130, 50)];
        assert_eq!(select(&rows, 10, &[]), [10]);
    }

    #[test]
    fn a_protected_member_goes_with_its_subtree_and_its_path_and_the_root_stays() {
        let rows = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(12, 11, 120),
            row(13, 12, 130),
            row(14, 10, 140),
            row(15, 14, 150),
        ];
        assert_eq!(select(&rows, 10, &[(12, None)]), [10, 14, 15]);
    }

    #[test]
    fn pids_0_4_and_1_are_never_returned() {
        let rows = [
            row(10, 2, 100),
            row(0, 10, 110),
            row(4, 10, 110),
            row(1, 10, 110),
            row(6, 4, 120),
            row(7, 10, 130),
        ];
        assert_eq!(select(&rows, 10, &[]), [10, 7]);
    }

    #[test]
    fn a_protected_pid_outside_the_tree_changes_nothing() {
        let rows = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(77, 2, 120),
            row(78, 77, 130),
        ];
        assert_eq!(select(&rows, 10, &[(77, None)]), [10, 11]);
    }

    #[test]
    fn the_order_is_top_down() {
        let rows = [
            hosted(31, 25, 140, 21),
            row(12, 11, 120),
            row(21, 11, 130),
            row(11, 10, 110),
            row(10, 2, 100),
        ];
        let members = select(&rows, 10, &[]);
        assert_eq!(members.len(), 5);
        assert_eq!(members[0], 10);
        let at = |pid: u32| members.iter().position(|&member| member == pid);
        assert!(at(11) < at(12));
        assert!(at(11) < at(21));
        assert!(at(21) < at(31));
    }

    #[test]
    fn an_orphan_older_than_its_console_host_does_not_join() {
        let rows = [row(10, 2, 100), row(20, 10, 150), hosted(30, 25, 130, 20)];
        assert_eq!(select(&rows, 10, &[]), [10, 20]);
    }

    #[test]
    fn a_protected_entry_whose_stamp_differs_fences_nothing() {
        let rows = [row(10, 2, 100), row(11, 10, 110), row(12, 11, 120)];
        assert_eq!(select(&rows, 10, &[(11, Some(108))]), [10, 11, 12]);
    }

    #[test]
    fn a_protected_entry_whose_stamp_matches_is_fenced() {
        let rows = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(12, 11, 120),
            row(13, 10, 130),
        ];
        assert_eq!(select(&rows, 10, &[(12, Some(120))]), [10, 13]);
    }

    #[test]
    fn a_protected_root_gives_nothing() {
        let rows = [row(10, 2, 100), row(11, 10, 110)];
        assert_eq!(select(&rows, 10, &[(10, None)]), Vec::<u32>::new());
    }

    #[test]
    fn growing_adds_a_new_child_of_a_member_and_keeps_a_protected_one_out() {
        let members = [row(10, 2, 100), row(11, 10, 110)];
        let rows = [
            row(10, 2, 100),
            row(12, 10, 120),
            row(13, 12, 130),
            row(14, 11, 140),
            row(15, 14, 150),
            row(16, 2, 160),
        ];
        assert_eq!(grow(&rows, &members, &[(12, Some(120))]), [14, 15]);
    }

    #[test]
    fn growing_keeps_the_path_to_a_protected_row_out() {
        let members = [row(10, 2, 100)];
        let rows = [row(12, 10, 120), row(13, 12, 130), row(14, 12, 140)];
        assert_eq!(grow(&rows, &members, &[(13, None)]), [14]);
    }

    #[test]
    fn an_unknown_root_gives_nothing() {
        let rows = [row(10, 2, 100), row(11, 10, 110)];
        assert_eq!(select(&rows, 42, &[]), Vec::<u32>::new());
    }

    #[test]
    fn a_reparented_row_joins_through_a_member_that_leads_its_session() {
        let rows = [
            in_session(10, 2, 100, 10),
            in_session(11, 10, 110, 10),
            in_session(30, 1, 120, 10),
            in_session(31, 30, 130, 10),
            in_session(40, 1, 140, 40),
        ];
        assert_eq!(select(&rows, 10, &[]), [10, 11, 30, 31]);
    }

    #[test]
    fn a_session_led_by_no_member_pulls_nothing_in() {
        let rows = [
            in_session(10, 2, 100, 5),
            in_session(11, 10, 110, 5),
            in_session(5, 1, 50, 5),
            in_session(30, 1, 120, 5),
        ];
        assert_eq!(select(&rows, 10, &[]), [10, 11]);
    }

    #[test]
    fn a_session_member_led_by_a_non_leader_member_does_not_join() {
        let rows = [
            in_session(10, 2, 100, 10),
            in_session(11, 10, 110, 7),
            in_session(30, 1, 120, 11),
        ];
        assert_eq!(select(&rows, 10, &[]), [10, 11]);
    }

    #[test]
    fn a_session_member_older_than_its_leader_does_not_join() {
        let rows = [in_session(10, 2, 100, 10), in_session(30, 1, 90, 10)];
        assert_eq!(select(&rows, 10, &[]), [10]);
    }

    #[test]
    fn a_member_that_leads_a_new_session_brings_that_session_in() {
        let rows = [
            in_session(10, 2, 100, 10),
            in_session(11, 10, 110, 11),
            in_session(30, 1, 120, 11),
        ];
        assert_eq!(select(&rows, 10, &[]), [10, 11, 30]);
    }

    #[cfg(windows)]
    #[test]
    fn a_stamp_matches_only_its_own_creation_time_on_windows() {
        assert!(stamp_matches(120, 120));
        assert!(!stamp_matches(120, 121));
        assert!(!stamp_matches(121, 120));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_stamp_matches_a_start_up_to_two_seconds_before_it_on_unix() {
        assert!(stamp_matches(120, 120));
        assert!(stamp_matches(120, 121));
        assert!(stamp_matches(120, 122));
        assert!(!stamp_matches(120, 123));
        assert!(!stamp_matches(121, 120));
    }

    #[test]
    fn releasing_drops_a_fenced_member_with_its_subtree_and_its_path() {
        let members = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(12, 11, 120),
            row(13, 12, 130),
            row(14, 10, 140),
            row(15, 14, 150),
        ];
        assert_eq!(
            release(&members, &[], [&[], &[]], 10, &[(12, Some(120))]),
            [10, 14, 15]
        );
        assert_eq!(
            release(&members, &[], [&[], &[]], 10, &[(12, Some(90))]),
            [10, 11, 12, 13, 14, 15]
        );
    }

    #[test]
    fn releasing_drops_the_path_to_a_protected_process_started_after_the_snapshot() {
        let members = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(12, 11, 120),
            row(13, 10, 130),
        ];
        let listed = [row(12, 11, 120), row(20, 12, 200), row(30, 2, 300)];
        assert_eq!(
            release(&members, &[], [&[], &listed], 10, &[(20, Some(200))]),
            [10, 13]
        );
    }

    #[test]
    fn releasing_keeps_a_member_whose_only_link_exited_after_the_snapshot() {
        let members = [row(10, 2, 100), row(13, 11, 130)];
        let fresh = [row(10, 2, 100), row(12, 11, 120), row(13, 11, 130)];
        let seen = [
            row(10, 2, 100),
            row(11, 10, 110),
            row(12, 11, 120),
            row(13, 11, 130),
        ];
        assert_eq!(
            release(&members, &[], [&seen, &fresh], 10, &[(12, None)]),
            [10, 13]
        );
    }

    #[test]
    fn a_session_holding_protected_work_pulls_no_orphan_in() {
        let rows = [
            in_session(10, 2, 100, 10),
            in_session(11, 10, 110, 10),
            in_session(12, 11, 120, 10),
            in_session(13, 12, 130, 10),
            in_session(14, 1, 140, 10),
        ];
        let members = select(&rows, 10, &[(13, None)]);
        assert!(!members.contains(&14), "{members:?}");
        assert_eq!(members, [10]);
    }

    #[test]
    fn a_child_listed_before_its_protected_parent_is_cut_whatever_the_order() {
        let rows = [
            in_session(10, 2, 100, 10),
            in_session(900, 10, 110, 10),
            in_session(5, 900, 120, 10),
        ];
        assert_eq!(select(&rows, 10, &[(900, None)]), [10]);
    }

    #[test]
    fn an_orphan_on_a_console_host_under_a_protected_row_is_cut() {
        let rows = [
            row(10, 2, 100),
            row(900, 10, 110),
            row(901, 900, 120),
            hosted(5, 99, 130, 901),
            row(902, 10, 140),
        ];
        assert_eq!(select(&rows, 10, &[(900, None)]), [10, 902]);
    }

    #[test]
    fn a_fenced_orphan_taints_its_console_host_for_every_orphan_on_it() {
        let rows = [
            row(10, 2, 100),
            row(20, 10, 101),
            hosted(30, 99, 130, 20),
            hosted(40, 98, 140, 20),
            row(41, 40, 150),
        ];
        // The host is on the path to the fenced orphan, so it leaves too.
        assert_eq!(select(&rows, 10, &[(30, None)]), [10]);
    }

    #[test]
    fn a_fenced_row_with_a_live_parent_taints_its_console_host_for_orphans_only() {
        let rows = [
            row(10, 2, 100),
            row(20, 10, 101),
            hosted(30, 10, 130, 20),
            hosted(40, 98, 140, 20),
            row(41, 40, 150),
            hosted(50, 10, 160, 20),
        ];
        assert_eq!(select(&rows, 10, &[(30, None)]), [10, 50]);
    }

    #[test]
    fn a_cut_child_of_a_fenced_row_taints_its_console_host() {
        let rows = [
            row(10, 2, 100),
            row(20, 10, 101),
            row(30, 10, 130),
            hosted(31, 30, 135, 20),
            hosted(40, 98, 140, 20),
            row(41, 40, 150),
        ];
        assert_eq!(select(&rows, 10, &[(30, None)]), [10]);
    }

    #[test]
    fn a_tainted_console_host_leaves_alone_and_never_the_root() {
        let under_a_parent_of_its_own = [
            row(10, 2, 100),
            row(15, 10, 101),
            row(20, 15, 102),
            row(21, 20, 103),
            hosted(30, 10, 130, 20),
        ];
        assert_eq!(
            select(&under_a_parent_of_its_own, 10, &[(30, None)]),
            [10, 15, 21]
        );
        let outside_the_tree = [
            hosted(10, 2, 100, 50),
            row(50, 2, 90),
            hosted(30, 10, 130, 50),
            hosted(40, 10, 140, 50),
        ];
        assert_eq!(select(&outside_the_tree, 10, &[(30, None)]), [10, 40]);
        let the_root = [row(10, 2, 100), hosted(30, 10, 130, 10), row(40, 10, 140)];
        assert_eq!(select(&the_root, 10, &[(30, None)]), [10, 40]);
    }

    #[test]
    fn a_path_rows_console_host_leaves_alone() {
        let path_row_on_a_host = [
            row(10, 2, 100),
            row(20, 10, 101),
            hosted(30, 10, 130, 20),
            hosted(40, 30, 140, 50),
            row(50, 40, 141),
        ];
        assert_eq!(select(&path_row_on_a_host, 10, &[(40, None)]), [10]);
        // The host taints nothing: an orphan on it is still ended.
        let mut with_an_orphan = path_row_on_a_host.to_vec();
        with_an_orphan.push(hosted(60, 99, 150, 20));
        assert_eq!(select(&with_an_orphan, 10, &[(40, None)]), [10, 60]);
    }

    #[test]
    fn the_roots_console_host_stays_unless_a_path_row_is_on_it() {
        let on_no_host = [
            hosted(10, 2, 100, 20),
            row(20, 10, 101),
            row(30, 10, 130),
            row(40, 30, 140),
        ];
        assert_eq!(select(&on_no_host, 10, &[(40, None)]), [10, 20]);
        let on_the_roots = [
            hosted(10, 2, 100, 20),
            row(20, 10, 101),
            hosted(30, 10, 130, 20),
            row(40, 30, 140),
        ];
        assert_eq!(select(&on_the_roots, 10, &[(40, None)]), [10]);
    }

    #[test]
    fn a_fenced_console_host_is_cut_with_the_orphans_on_it() {
        let rows = [
            row(10, 2, 100),
            row(20, 10, 101),
            hosted(40, 98, 140, 20),
            hosted(50, 10, 150, 20),
        ];
        assert_eq!(select(&rows, 10, &[(20, None)]), [10, 50]);
    }

    #[test]
    fn an_orphan_stays_when_no_client_of_its_console_host_is_fenced_or_cut() {
        let rows = [
            row(10, 2, 100),
            row(20, 10, 101),
            hosted(30, 10, 130, 20),
            hosted(40, 98, 140, 20),
            row(60, 10, 150),
        ];
        assert_eq!(select(&rows, 10, &[(60, None)]), [10, 20, 30, 40]);
    }

    #[test]
    fn an_orphan_listed_before_what_taints_its_console_host_is_cut() {
        let rows = [
            hosted(5, 98, 140, 20),
            row(20, 10, 101),
            row(10, 2, 100),
            hosted(900, 10, 130, 20),
        ];
        assert_eq!(select(&rows, 10, &[(900, None)]), [10]);
        let through_a_cut_child = [
            hosted(5, 98, 140, 20),
            row(20, 10, 101),
            row(10, 2, 100),
            hosted(901, 900, 135, 20),
            row(900, 10, 130),
        ];
        assert_eq!(select(&through_a_cut_child, 10, &[(900, None)]), [10]);
    }

    #[test]
    fn releasing_drops_an_orphan_whose_console_host_held_protected_work_in_either_listing() {
        let members = [row(10, 2, 100), row(20, 10, 101), hosted(40, 98, 140, 20)];
        let mut with_client = members.to_vec();
        with_client.push(hosted(30, 10, 130, 20));
        let spared = [(30, None)];
        assert_eq!(
            release(&members, &[], [&with_client, &members], 10, &spared),
            [10]
        );
        assert_eq!(
            release(&members, &[], [&members, &with_client], 10, &spared),
            [10]
        );
        assert_eq!(
            release(&members, &[], [&with_client, &with_client], 10, &[]),
            [10, 20, 40]
        );
    }

    /// What [`release_from`] keeps of `members` for root 10, nothing seen by
    /// the snapshot but the root.
    fn kept(members: &[Row], fresh: &[Row], lost: &[Row], protected: &[Protected]) -> Vec<u32> {
        kept_since(&[row(10, 2, 100)], members, fresh, lost, protected)
    }

    /// [`kept`], with `seen` as the snapshot's listing.
    fn kept_since(
        seen: &[Row],
        members: &[Row],
        fresh: &[Row],
        lost: &[Row],
        protected: &[Protected],
    ) -> Vec<u32> {
        let mut known = Known::new();
        for listing in [seen, lost, fresh] {
            remember(&mut known, listing);
        }
        release_from(members, &known, 10, protected)
    }

    /// Process 12, pinned through its parent 11 before it recorded a host.
    fn undecided_child() -> Row {
        Row {
            undecided: true,
            ..row(12, 11, 120)
        }
    }

    #[test]
    fn a_member_stays_when_the_process_that_linked_it_was_never_pinned_and_is_gone() {
        let members = [row(10, 2, 100), undecided_child()];
        let starter = [row(11, 10, 110)];
        let fresh = [row(10, 2, 100), undecided_child(), hosted(13, 99, 130, 50)];
        assert_eq!(kept(&members, &fresh, &starter, &[]), [10, 12]);
    }

    #[test]
    fn a_member_that_recorded_its_host_stays_when_its_starter_is_gone() {
        let members = [row(10, 2, 100), undecided_child()];
        let starter = [row(11, 10, 110)];
        let fresh = [row(10, 2, 100), hosted(12, 11, 120, 50)];
        assert_eq!(kept(&members, &fresh, &starter, &[]), [10, 12]);
    }

    #[test]
    fn a_member_taken_undecided_is_on_the_host_a_later_listing_gives() {
        let members = [row(10, 2, 100), row(20, 10, 101), undecided_child()];
        let mut fresh = vec![row(10, 2, 100), row(20, 10, 101), hosted(12, 11, 120, 20)];
        assert_eq!(kept(&members, &fresh, &[], &[]), [10, 20, 12]);
        // A protected process on that host claims it, as for any orphan.
        fresh.push(hosted(30, 10, 130, 20));
        assert_eq!(kept(&members, &fresh, &[], &[(30, None)]), [10]);
        // Another process under its pid says nothing of its host.
        let stranger = [hosted(12, 11, 125, 20)];
        assert_eq!(kept(&members, &stranger, &[], &[]), [10, 20]);
    }

    #[test]
    fn a_stranger_that_reused_a_lost_starters_pid_takes_nothing_over() {
        let members = [row(10, 2, 100), undecided_child()];
        let starter = [row(11, 10, 110)];
        let fresh = [row(10, 2, 100), undecided_child(), row(11, 2, 200)];
        assert_eq!(kept(&members, &fresh, &starter, &[]), [10, 12]);
        let with_its_child = [
            row(10, 2, 100),
            row(15, 10, 105),
            undecided_child(),
            row(14, 11, 210),
        ];
        let fresh = [row(11, 15, 200)];
        assert_eq!(kept(&with_its_child, &fresh, &starter, &[]).len(), 4);
    }

    /// On Unix a stamp also covers every earlier start under its pid, so there
    /// it would fence the lost starter too.
    #[cfg(windows)]
    #[test]
    fn a_protected_stranger_that_reused_a_lost_starters_pid_claims_only_its_own_on_windows() {
        let starter = [row(11, 10, 110)];
        let spared = [(11, Some(200))];
        let members = [row(10, 2, 100), undecided_child()];
        let fresh = [row(11, 2, 200)];
        assert_eq!(kept(&members, &fresh, &starter, &spared), [10, 12]);
        let under_a_member = [
            row(10, 2, 100),
            row(15, 10, 105),
            undecided_child(),
            row(14, 11, 210),
        ];
        let fresh = [row(11, 15, 200)];
        assert_eq!(kept(&under_a_member, &fresh, &starter, &spared), [10, 12]);
    }

    #[test]
    fn a_lost_starter_claimed_by_a_protected_process_releases_its_child_as_a_listed_one_does() {
        let members = [row(10, 2, 100), undecided_child()];
        let starter = row(11, 16, 110);
        let owner = row(16, 10, 105);
        for protected in [[(16, Some(105))], [(11, Some(110))]] {
            let listed = kept(&members, &[owner, starter], &[], &protected);
            assert_eq!(listed, [10]);
            assert_eq!(kept(&members, &[owner], &[starter], &protected), listed);
            assert_eq!(kept(&members, &[], &[owner, starter], &protected), listed);
            let reused = [owner, row(11, 2, 200)];
            assert_eq!(kept(&members, &reused, &[starter], &protected), listed);
        }
    }

    #[test]
    fn a_lost_row_the_latest_listing_still_holds_changes_nothing() {
        let members = [row(10, 2, 100), undecided_child()];
        let starter = row(11, 10, 110);
        let fresh = [row(10, 2, 100), starter, undecided_child()];
        for protected in [vec![], vec![(11, None)], vec![(12, Some(120))]] {
            let before = release(&members, &[], [&[], &fresh], 10, &protected);
            assert_eq!(kept(&members, &fresh, &[starter], &protected), before);
        }
    }

    #[test]
    fn a_child_of_a_joined_parent_stays_on_a_tainted_console_whatever_the_pid_order() {
        for (parent, child) in [(41, 32), (32, 41)] {
            let rows = [
                row(10, 2, 100),
                row(20, 10, 101),
                row(parent, 10, 110),
                hosted(child, parent, 120, 20),
                hosted(30, 10, 130, 20),
            ];
            let spared = [(30, Some(130))];
            assert_eq!(select(&rows, 10, &spared), [10, parent, child]);
            assert_eq!(grow(&rows, &rows[..1], &spared), [parent, child]);
        }
    }

    #[test]
    fn a_protected_process_and_its_console_host_stay_out_whatever_the_pid_order() {
        for (parent, child) in [(41, 32), (32, 41)] {
            let rows = [
                row(10, 2, 100),
                row(20, 10, 101),
                row(parent, 10, 110),
                hosted(child, parent, 120, 20),
                hosted(30, 10, 130, 20),
                hosted(50, 99, 140, 20),
            ];
            let tree = select(&rows, 10, &[(30, Some(130))]);
            for out in [30, 20, 50] {
                assert!(!tree.contains(&out), "{out} is in {tree:?}");
            }
        }
    }

    /// A starter that recorded its host only after the snapshot, and exited
    /// before it could be pinned.
    #[test]
    fn a_host_recorded_after_the_snapshot_still_links_a_lost_starters_child() {
        let host = row(20, 10, 101);
        let members = [row(10, 2, 100), host, row(12, 11, 120)];
        let undecided = Row {
            undecided: true,
            ..row(11, 99, 110)
        };
        let seen = [row(10, 2, 100), host, undecided];
        let starter = [hosted(11, 99, 110, 20)];
        assert_eq!(
            kept_since(&seen, &members, &members, &starter, &[]),
            [10, 20, 12]
        );
    }

    #[test]
    fn a_member_on_its_own_console_is_not_on_the_lost_process_whose_pid_its_host_reused() {
        let members = [
            row(10, 2, 100),
            row(14, 10, 112),
            row(13, 14, 115),
            hosted(12, 13, 120, 11),
        ];
        let lost = [row(11, 10, 110)];
        let mut fresh = members.to_vec();
        fresh.push(row(11, 12, 121));
        assert_eq!(
            kept(&members, &fresh, &lost, &[(11, Some(110))]),
            [10, 14, 13, 12]
        );
    }

    #[test]
    fn a_protected_process_outside_the_tree_claims_nothing_when_its_host_reused_a_lost_pid() {
        let members = [row(10, 2, 100), row(15, 10, 105), row(12, 11, 120)];
        let lost = [row(11, 15, 110)];
        let fresh = [hosted(30, 2, 130, 11), row(11, 30, 131)];
        assert_eq!(
            kept(&members, &fresh, &lost, &[(30, Some(130))]),
            [10, 15, 12]
        );
    }

    #[test]
    fn a_path_row_shields_its_own_console_host_when_that_reused_a_lost_pid() {
        let members = [row(10, 2, 100), hosted(12, 10, 120, 11), row(11, 12, 121)];
        let lost = [row(11, 10, 110)];
        let fresh = [row(16, 12, 130)];
        assert_eq!(kept(&members, &fresh, &lost, &[(16, Some(130))]), [10]);
    }

    #[test]
    fn a_member_with_a_live_parent_stays_when_a_protected_process_shares_its_console() {
        let undecided = Row {
            undecided: true,
            ..row(32, 41, 120)
        };
        let members = [
            row(10, 2, 100),
            row(20, 10, 101),
            row(41, 10, 110),
            undecided,
        ];
        let fresh = [hosted(32, 41, 120, 20), hosted(30, 10, 130, 20)];
        assert_eq!(
            kept(&members, &fresh, &[], &[(30, Some(130))]),
            [10, 41, 32]
        );
    }

    /// `row` before it recorded its console host.
    fn unrecorded(pid: u32, parent: u32, created: u64) -> Row {
        Row {
            undecided: true,
            ..row(pid, parent, created)
        }
    }

    /// Root 10 and its console host 20, with orphan 30 on that console.
    fn an_orphan_on_the_roots_console() -> Vec<Row> {
        vec![
            hosted(10, 2, 100, 20),
            row(20, 10, 101),
            hosted(30, 98, 130, 20),
        ]
    }

    /// [`an_orphan_on_the_roots_console`] and `more`.
    fn beside_the_orphan(more: &[Row]) -> Vec<Row> {
        [an_orphan_on_the_roots_console().as_slice(), more].concat()
    }

    #[test]
    fn an_undecided_fenced_child_leaves_the_roots_console_host_and_its_orphan_out() {
        let rows = beside_the_orphan(&[unrecorded(40, 10, 140)]);
        assert_eq!(select(&rows, 10, &[(40, None)]), [10]);
        // The host leaves too when only the root, a member, is on it.
        let only_the_root_on_it = [
            hosted(10, 2, 100, 20),
            row(20, 10, 101),
            unrecorded(40, 10, 140),
        ];
        assert_eq!(select(&only_the_root_on_it, 10, &[(40, None)]), [10]);
    }

    #[test]
    fn an_undecided_row_under_a_fenced_row_spares_every_console() {
        let rows = beside_the_orphan(&[row(40, 10, 140), unrecorded(41, 40, 150)]);
        assert_eq!(select(&rows, 10, &[(40, None)]), [10]);
    }

    #[test]
    fn an_undecided_row_on_the_path_spares_every_console() {
        let rows = beside_the_orphan(&[unrecorded(40, 10, 140), row(41, 40, 150)]);
        assert_eq!(select(&rows, 10, &[(41, None)]), [10]);
    }

    #[test]
    fn an_undecided_row_no_protected_entry_takes_changes_nothing() {
        let rows = beside_the_orphan(&[unrecorded(50, 10, 160), hosted(60, 10, 170, 70)]);
        assert_eq!(select(&rows, 10, &[(60, None)]), [10, 20, 30, 50]);
    }

    #[test]
    fn a_row_that_joined_through_its_parent_stays_beside_an_undecided_fenced_row() {
        let rows = beside_the_orphan(&[unrecorded(40, 10, 140), hosted(50, 10, 160, 20)]);
        assert_eq!(select(&rows, 10, &[(40, None)]), [10, 50]);
    }

    #[test]
    fn a_decided_fenced_row_on_another_console_keeps_the_host_and_the_orphan() {
        let rows = beside_the_orphan(&[hosted(40, 10, 140, 70)]);
        assert_eq!(select(&rows, 10, &[(40, None)]), [10, 20, 30]);
    }

    /// The members of [`an_orphan_on_the_roots_console`] kept when one listing
    /// held protected process 40 with an undecided child and the newest one
    /// holds 40 and `still`.
    fn kept_beside_an_unrecorded_child(still: &[Row]) -> Vec<u32> {
        let members = an_orphan_on_the_roots_console();
        let owner = hosted(40, 10, 140, 70);
        let before = beside_the_orphan(&[owner, unrecorded(41, 40, 150)]);
        let newest = [beside_the_orphan(&[owner]).as_slice(), still].concat();
        kept(&members, &newest, &before, &[(40, None)])
    }

    #[test]
    fn an_undecided_row_that_exited_spares_no_console() {
        assert_eq!(kept_beside_an_unrecorded_child(&[]), [10, 20, 30]);
    }

    #[test]
    fn an_undecided_row_still_listed_spares_every_console() {
        let child = unrecorded(41, 40, 150);
        assert_eq!(kept_beside_an_unrecorded_child(&[child]), [10]);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_protected_stamp_fences_any_start_up_to_one_second_after_it_on_unix() {
        let rows = [row(10, 2, 100), row(11, 10, 110), row(12, 11, 120)];
        assert_eq!(select(&rows, 10, &[(11, Some(115))]), [10]);
        assert_eq!(select(&rows, 10, &[(11, Some(109))]), [10]);
        assert_eq!(select(&rows, 10, &[(11, Some(108))]), [10, 11, 12]);
    }

    #[test]
    fn a_cycle_in_parent_links_terminates() {
        let rows = [row(10, 11, 100), row(11, 10, 100), row(12, 12, 120)];
        assert_eq!(select(&rows, 10, &[]), [10, 11]);
    }
}
