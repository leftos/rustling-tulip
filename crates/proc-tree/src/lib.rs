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
/// read), and its session id (Unix).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub pid: u32,
    pub parent: Option<u32>,
    pub created: u64,
    pub console_host: Option<u32>,
    pub session: Option<u32>,
}

use std::collections::{HashMap, HashSet};

#[cfg(unix)]
pub mod unix;
#[cfg(windows)]
pub mod windows;

/// What a kill did: how many members it ended, how many had already exited,
/// and how many it failed to end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub ended: usize,
    pub gone: usize,
    pub failed: usize,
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
/// it; once those links reach a fixed point, a row also joins when its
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
/// `root` itself stays unless it is fenced, which leaves nothing. A
/// `root` missing from `rows` gives an empty list.
#[must_use]
pub fn select(rows: &[Row], root: u32, protected: &[Protected]) -> Vec<u32> {
    let Some(root_row) = rows.iter().find(|row| row.pid == root) else {
        return Vec::new();
    };
    if fenced(root_row, protected) {
        return Vec::new();
    }
    let mut tree = vec![root];
    tree.extend(grow(rows, &[*root_row], protected));
    tree
}

/// The pids of the rows that join `members`' tree by the links [`select`]
/// follows, top down, none of `members` among them, without the rows
/// `protected` fences (see [`select`]), the rows under them, the rows on
/// the path from `members` down to them, and the console hosts they are on. The members' own rows stand in
/// for any of `rows` listed under their pids.
#[must_use]
pub fn grow(rows: &[Row], members: &[Row], protected: &[Protected]) -> Vec<u32> {
    let joined = expand(rows, members);
    prune(&joined, protected)
}

/// The pids of `members` that stay, top down: the selection (see
/// [`select`]) runs from `root`, with `protected`, over the rows of
/// `seen` (the snapshot's listing), each replaced by the row of `fresh`
/// (the latest listing) under its pid and joined by `fresh`'s other rows,
/// and each member's own row (`root`'s and the rows every other member was
/// selected by) in place of any listed under its pid. A member the
/// selection leaves out (fenced, under a fenced row, on the path to one, or
/// its console host) is released; one whose only link has exited since is still reached
/// through `seen`.
#[must_use]
pub fn release(
    members: &[Row],
    seen: &[Row],
    fresh: &[Row],
    root: u32,
    protected: &[Protected],
) -> Vec<u32> {
    let pids: HashSet<u32> = members.iter().map(|member| member.pid).collect();
    let mut by_pid: HashMap<u32, Row> = HashMap::new();
    for row in seen.iter().chain(fresh).chain(members) {
        by_pid.insert(row.pid, *row);
    }
    let rows: Vec<Row> = by_pid.into_values().collect();
    select(&rows, root, protected)
        .into_iter()
        .filter(|pid| pids.contains(pid))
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
/// members that lead their own session, and the rows joined so far.
struct Growth<'a> {
    created: HashMap<u32, u64>,
    leaders: HashMap<u32, u64>,
    joined: Vec<Joined<'a>>,
}

impl<'a> Growth<'a> {
    /// One pass over `candidates`, joining each that links to a member by
    /// its parent or console host, or by its session when `sessions`;
    /// whether any joined.
    fn admit(&mut self, candidates: &[&'a Row], sessions: bool) -> bool {
        let before = self.joined.len();
        for &row in candidates {
            if self.created.contains_key(&row.pid) {
                continue;
            }
            let link = if sessions {
                session_link(row, &self.leaders).map(|through| (through, Via::Session))
            } else {
                kin_link(row, &self.created)
            };
            if let Some((through, via)) = link {
                self.created.insert(row.pid, row.created);
                if leads(row) {
                    self.leaders.insert(row.pid, row.created);
                }
                self.joined.push(Joined { row, through, via });
            }
        }
        self.joined.len() > before
    }
}

/// Each row that joins `members`, in the order they joined: parent and
/// console-host links to a fixed point, then one pass of session links,
/// repeated until nothing joins.
fn expand<'a>(rows: &'a [Row], members: &[Row]) -> Vec<Joined<'a>> {
    let mut growth = Growth {
        created: members
            .iter()
            .map(|member| (member.pid, member.created))
            .collect(),
        leaders: members
            .iter()
            .filter(|member| leads(member))
            .map(|member| (member.pid, member.created))
            .collect(),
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
        while growth.admit(&candidates, false) {}
        if !growth.admit(&candidates, true) {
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
    let older = |pid: &u32| created.get(pid).is_some_and(|&stamp| stamp <= row.created);
    if let Some(parent) = row.parent
        && older(&parent)
    {
        return Some((parent, Via::Parent));
    }
    row.console_host
        .filter(older)
        .map(|host| (host, Via::Console))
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
/// path down to a fenced row, and the console hosts any of those rows are on.
fn prune(joined: &[Joined<'_>], protected: &[Protected]) -> Vec<u32> {
    let cut = cuts(joined, protected);
    let path = path_down(joined, protected);
    let mut hosts = Tainted::by(joined, &cut, protected).consoles;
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
/// host. The tainted hosts themselves are not among them: [`prune`] leaves
/// them out alone, so nothing under them is cut for it.
fn cuts(joined: &[Joined<'_>], protected: &[Protected]) -> HashSet<u32> {
    let mut cut: HashSet<u32> = HashSet::new();
    loop {
        let tainted = Tainted::by(joined, &cut, protected);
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
}

impl Tainted {
    /// What the rows of `joined` that are fenced or in `cut` taint.
    fn by(joined: &[Joined<'_>], cut: &HashSet<u32>, protected: &[Protected]) -> Self {
        let out: Vec<&Row> = joined
            .iter()
            .map(|joined| joined.row)
            .filter(|row| cut.contains(&row.pid) || fenced(row, protected))
            .collect();
        Self {
            sessions: out.iter().filter_map(|row| row.session).collect(),
            consoles: out.iter().filter_map(|row| row.console_host).collect(),
        }
    }

    /// Whether `joined` joined through a session or a console host tainted
    /// here.
    fn holds(&self, joined: &Joined<'_>) -> bool {
        match joined.via {
            Via::Parent => false,
            Via::Console => self.consoles.contains(&joined.through),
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
            release(&members, &[], &[], 10, &[(12, Some(120))]),
            [10, 14, 15]
        );
        assert_eq!(
            release(&members, &[], &[], 10, &[(12, Some(90))]),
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
            release(&members, &[], &listed, 10, &[(20, Some(200))]),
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
            release(&members, &seen, &fresh, 10, &[(12, None)]),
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
        assert_eq!(release(&members, &with_client, &members, 10, &spared), [10]);
        assert_eq!(release(&members, &members, &with_client, 10, &spared), [10]);
        assert_eq!(
            release(&members, &with_client, &with_client, 10, &[]),
            [10, 20, 40]
        );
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
