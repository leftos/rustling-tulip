//! A process's descendant tree, selected only through links that prove
//! descent: a parent link to a member with the child created no earlier than
//! the parent, or a console host that is a member. On Windows the members are
//! pinned with open handles and ended through them, so a reused pid is never
//! touched.

/// One process as listed: its pid, its parent pid, an opaque creation stamp
/// (the creation `FILETIME` on Windows), and its console host's pid, masked
/// with `& !3` and set only where it was looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub pid: u32,
    pub parent: Option<u32>,
    pub created: u64,
    pub console_host: Option<u32>,
}

use std::collections::{HashMap, HashSet};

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

/// The pids of `root`'s tree in `rows`, top down: `root` first and every
/// member after the member it joined through.
///
/// A row joins when its parent is a member and it was created no earlier than
/// that parent, or when its console host is a member created no later than
/// it; the expansion runs to a fixed point and never walks up from `root`.
/// Then pids 0, 4 and 1 and every row `protected` names (with its stamp,
/// when one is given) leave with their whole member subtree and every member
/// on the path from `root` down to them; `root` itself stays unless it is
/// one of them, which leaves nothing. A `root` missing from `rows` gives
/// an empty list.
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
/// `protected` fences (see [`select`]), the rows under them, and the rows
/// on the path from `members` down to them. The members' own rows stand in
/// for any of `rows` listed under their pids.
#[must_use]
pub fn grow(rows: &[Row], members: &[Row], protected: &[Protected]) -> Vec<u32> {
    let joined = expand(rows, members);
    prune(&joined, protected)
}

/// Each row that joins `members` with the pid it joined through, in the
/// order they joined.
fn expand<'a>(rows: &'a [Row], members: &[Row]) -> Vec<(&'a Row, u32)> {
    let mut created: HashMap<u32, u64> = members
        .iter()
        .map(|member| (member.pid, member.created))
        .collect();
    let mut by_pid: HashMap<u32, &Row> = HashMap::new();
    for row in rows.iter().filter(|row| !created.contains_key(&row.pid)) {
        by_pid.entry(row.pid).or_insert(row);
    }
    let mut candidates: Vec<&Row> = by_pid.into_values().collect();
    candidates.sort_unstable_by_key(|row| row.pid);
    let mut joined = Vec::new();
    loop {
        let before = joined.len();
        for row in &candidates {
            if created.contains_key(&row.pid) {
                continue;
            }
            if let Some(via) = link(row, &created) {
                created.insert(row.pid, row.created);
                joined.push((*row, via));
            }
        }
        if joined.len() == before {
            return joined;
        }
    }
}

/// The member `row` joins through: its parent when that is a member created
/// no later than `row`, else its console host when that is a member created
/// no later than `row`.
fn link(row: &Row, created: &HashMap<u32, u64>) -> Option<u32> {
    let older = |pid: &u32| created.get(pid).is_some_and(|&stamp| stamp <= row.created);
    if let Some(parent) = row.parent
        && older(&parent)
    {
        return Some(parent);
    }
    row.console_host.filter(older)
}

/// Whether `row` is fenced: pid 0, 4 or 1, or named in `protected` with no
/// stamp or with its own creation stamp.
fn fenced(row: &Row, protected: &[Protected]) -> bool {
    matches!(row.pid, 0 | 1 | 4)
        || protected
            .iter()
            .any(|&(pid, stamp)| pid == row.pid && stamp.is_none_or(|stamp| stamp == row.created))
}

/// The pids of `joined` without its fenced rows, the rows joined through
/// them, and the rows on the path down to them.
fn prune(joined: &[(&Row, u32)], protected: &[Protected]) -> Vec<u32> {
    let via: HashMap<u32, u32> = joined
        .iter()
        .map(|&(row, through)| (row.pid, through))
        .collect();
    let mut cut: HashSet<u32> = HashSet::new();
    for &(row, through) in joined {
        if fenced(row, protected) || cut.contains(&through) {
            cut.insert(row.pid);
        }
    }
    let mut path: HashSet<u32> = HashSet::new();
    for &(row, _) in joined.iter().filter(|&&(row, _)| fenced(row, protected)) {
        let mut at = via.get(&row.pid).copied();
        while let Some(pid) = at.filter(|pid| via.contains_key(pid)) {
            if !path.insert(pid) {
                break;
            }
            at = via.get(&pid).copied();
        }
    }
    joined
        .iter()
        .map(|&(row, _)| row.pid)
        .filter(|pid| !cut.contains(pid) && !path.contains(pid))
        .collect()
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
        assert_eq!(select(&rows, 10, &[(11, Some(111))]), [10, 11, 12]);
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
    fn a_cycle_in_parent_links_terminates() {
        let rows = [row(10, 11, 100), row(11, 10, 100), row(12, 12, 120)];
        assert_eq!(select(&rows, 10, &[]), [10, 11]);
    }
}
