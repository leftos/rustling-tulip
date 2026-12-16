//! Which of an agent's running processes runs under a session's shell: the
//! process table's parent links, walked up from each candidate to the
//! shell's process. A parent link is followed only to a process that started
//! no later than its child, so a parent id Windows has since given to a newer
//! process does not pass for an ancestor.

use std::collections::HashMap;

use agent_api::RunningConversation;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System};

/// How many parent links a walk follows before it gives up.
const MAX_DEPTH: usize = 64;

/// One process's parent and start, as the process table gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) parent: Option<u32>,
    /// Seconds since the epoch.
    pub(crate) started: u64,
}

/// The live process table's parent links, keyed by process id.
pub(crate) fn process_links() -> HashMap<u32, Link> {
    let mut sys =
        System::new_with_specifics(RefreshKind::new().with_processes(ProcessRefreshKind::new()));
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::new());
    sys.processes()
        .iter()
        .map(|(pid, process)| {
            (
                pid.as_u32(),
                Link {
                    parent: process.parent().map(sysinfo::Pid::as_u32),
                    started: process.start_time(),
                },
            )
        })
        .collect()
}

/// How many parent links lead from `pid` up to `root` in `links`: `None`
/// when `pid` is not alive, is `root` itself, or does not descend from it.
pub(crate) fn depth_below(root: u32, pid: u32, links: &HashMap<u32, Link>) -> Option<usize> {
    let mut current = pid;
    let mut link = links.get(&current)?;
    for depth in 1..=MAX_DEPTH {
        let parent = link.parent?;
        if parent == current {
            return None;
        }
        let parent_link = links.get(&parent);
        // A root the table no longer lists cannot be checked by start; its
        // id is still the shell's, since the session holds it.
        if parent == root {
            return parent_link
                .is_none_or(|up| up.started <= link.started)
                .then_some(depth);
        }
        let up = parent_link?;
        if up.started > link.started {
            return None;
        }
        current = parent;
        link = up;
    }
    None
}

/// The one of `running` that runs under `root`: the closest to it when
/// several do (a nested agent below the shell's agent loses), the lower
/// process id breaking a tie. `None` when none does.
pub(crate) fn under_root<'a>(
    root: u32,
    running: &'a [RunningConversation],
    links: &HashMap<u32, Link>,
) -> Option<&'a RunningConversation> {
    running
        .iter()
        .filter_map(|conversation| {
            depth_below(root, conversation.pid, links).map(|depth| (depth, conversation))
        })
        .min_by_key(|(depth, conversation)| (*depth, conversation.pid))
        .map(|(_, conversation)| conversation)
}

#[cfg(test)]
mod tests {
    use super::{Link, depth_below, under_root};
    use agent_api::RunningConversation;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn table(rows: &[(u32, Option<u32>, u64)]) -> HashMap<u32, Link> {
        rows.iter()
            .map(|&(pid, parent, started)| (pid, Link { parent, started }))
            .collect()
    }

    fn running(pid: u32, id: &str) -> RunningConversation {
        RunningConversation {
            pid,
            id: id.to_owned(),
            folder: PathBuf::from(r"D:\depot\vcsports"),
        }
    }

    #[test]
    fn a_process_under_the_shell_is_found_through_its_parents() {
        // tracer 10 -> pwsh 11 -> node 12 -> claude 13
        let links = table(&[
            (10, Some(1), 100),
            (11, Some(10), 101),
            (12, Some(11), 102),
            (13, Some(12), 103),
            (20, Some(1), 100),
        ]);
        assert_eq!(depth_below(10, 13, &links), Some(3));
        assert_eq!(depth_below(11, 13, &links), Some(2));
        assert_eq!(depth_below(20, 13, &links), None, "another shell's tree");
        assert_eq!(
            depth_below(10, 10, &links),
            None,
            "the root is not below itself"
        );
        assert_eq!(depth_below(10, 99, &links), None, "a dead process");
    }

    #[test]
    fn a_parent_id_reused_by_a_newer_process_is_not_an_ancestor() {
        // 13's parent 12 died and Windows gave 12 to a process that started
        // after 13, under the shell 11.
        let links = table(&[
            (11, Some(10), 100),
            (12, Some(11), 300),
            (13, Some(12), 200),
        ]);
        assert_eq!(depth_below(11, 13, &links), None);
    }

    #[test]
    fn a_root_the_table_misses_still_counts_by_id() {
        let links = table(&[(13, Some(11), 200)]);
        assert_eq!(depth_below(11, 13, &links), Some(1));
    }

    #[test]
    fn a_parent_loop_ends_the_walk() {
        let links = table(&[(5, Some(6), 100), (6, Some(5), 100)]);
        assert_eq!(depth_below(1, 5, &links), None);
        let own = table(&[(5, Some(5), 100)]);
        assert_eq!(depth_below(1, 5, &own), None);
    }

    #[test]
    fn the_agent_closest_to_the_shell_wins_over_a_nested_one() {
        // shell 11 -> claude 13 -> bash 14 -> nested claude 15; claude 30 elsewhere
        let links = table(&[
            (11, Some(10), 100),
            (13, Some(11), 101),
            (14, Some(13), 102),
            (15, Some(14), 103),
            (30, Some(1), 100),
        ]);
        let list = [
            running(15, "nested"),
            running(13, "mine"),
            running(30, "other"),
        ];
        assert_eq!(
            under_root(11, &list, &links).map(|c| c.id.as_str()),
            Some("mine")
        );
        assert_eq!(under_root(99, &list, &links), None);
    }
}
