//! The Dashboard's gate rows: every live gate claim and every queued gate
//! ticket of the daemon's gate state, placed under the listed session whose
//! worktree folder holds the entry's working folder. A claim reads
//! `In gate · heavy 1` and a ticket `Queued for gate · #1`; a Working
//! session's now line repeats its first entry from here.
//!
//! Everything is a function of the gate state, the listed sessions' folders
//! and `now`, so tests drive it with fixed values.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use protocol::{
    AgentKind, AgentNode, AgentState, GateClaim, GateQueueTicket, GateSlot, GateSlotKind, GateState,
};

use super::now::one_line;
use super::tracks::{self, Folders};

/// The kind a slot of the remote pool or a builder's pool is worded by: the
/// gate's heavy runs go there.
const REMOTE: &str = "remote";

/// The kind the critical mutex's row is worded by: one run holds the machine.
const CRITICAL: &str = "critical";

/// A listed session a gate entry can be placed under: its id and its members'
/// worktree folders.
pub(crate) struct Owner {
    pub(crate) id: String,
    pub(crate) folders: Vec<PathBuf>,
}

impl Folders for Owner {
    fn folders(&self) -> &[PathBuf] {
        &self.folders
    }
}

/// One gate node and the listed session it sits under.
#[derive(Debug)]
pub(crate) struct Placed {
    pub(crate) session_id: String,
    pub(crate) node: AgentNode,
}

/// One node per live gate claim and one per queued ticket in `state`, placed
/// under the owner whose worktree folder holds the entry's working folder. A
/// session's claims come oldest first and before its tickets, which keep their
/// place in the queue. A gate listed both as a claim and as a ticket draws its
/// claim alone, and an entry whose working folder is in no owner's folder
/// draws no node.
#[must_use]
pub(crate) fn nodes(state: &GateState, owners: &[Owner], now: DateTime<Utc>) -> Vec<Placed> {
    let (mut placed, claimed) = claims(state, owners, now);
    placed.sort_by(|a, b| {
        (a.session_id.as_str(), a.node.started_at).cmp(&(b.session_id.as_str(), b.node.started_at))
    });
    placed.extend(tickets(state, owners, &claimed, now));
    placed
}

/// The live claims the critical mutex's row and every pool of `state` hold,
/// with the process id of each claim listed whether or not its working folder
/// places it.
fn claims(state: &GateState, owners: &[Owner], now: DateTime<Utc>) -> (Vec<Placed>, Vec<u32>) {
    let mut placed = Vec::new();
    let mut claimed = Vec::new();
    for (kind, index, slot) in slots(state) {
        let Some(claim) = slot.claim.as_ref() else {
            continue;
        };
        let Some(pid) = claim.pid else {
            continue;
        };
        claimed.push(pid);
        let Some(session_id) = place_of(claim.cwd.as_deref(), owners) else {
            continue;
        };
        placed.push(Placed {
            session_id,
            node: claim_node(kind, index, pid, claim, now),
        });
    }
    (placed, claimed)
}

/// Every slot `state` lists, with the kind word it is worded by and its index
/// where it has one: the critical mutex's row, then the heavy and light pools,
/// then the remote pool and each builder's, whose slots are [`REMOTE`].
fn slots(state: &GateState) -> Vec<(&'static str, Option<u32>, &GateSlot)> {
    let mut slots = Vec::new();
    let critical = state
        .critical
        .as_ref()
        .and_then(|critical| critical.holder.as_ref());
    if let Some(holder) = critical {
        slots.push((CRITICAL, None, holder));
    }
    for pool in &state.pools {
        let kind = kind_word(pool.kind);
        slots.extend(pool.slots.iter().map(|slot| (kind, Some(slot.index), slot)));
    }
    if let Some(pool) = &state.remote {
        slots.extend(
            pool.slots
                .iter()
                .map(|slot| (REMOTE, Some(slot.index), slot)),
        );
    }
    for pool in &state.builders {
        slots.extend(
            pool.slots
                .iter()
                .map(|slot| (REMOTE, Some(slot.index), slot)),
        );
    }
    slots
}

/// A slot kind's word on a node's name and a now line.
fn kind_word(kind: GateSlotKind) -> &'static str {
    match kind {
        GateSlotKind::Heavy => "heavy",
        GateSlotKind::Light => "light",
        GateSlotKind::Unknown => "slot",
    }
}

/// The listed session whose worktree folder holds `cwd`, if any does.
fn place_of(cwd: Option<&str>, owners: &[Owner]) -> Option<String> {
    let cwd = cwd?;
    tracks::owner_of(cwd, owners).map(|owner| owner.id.clone())
}

/// A claim of slot `index` in a pool of kind word `kind`, as a running node;
/// the critical mutex's row has no index to name.
fn claim_node(
    kind: &str,
    index: Option<u32>,
    pid: u32,
    claim: &GateClaim,
    now: DateTime<Utc>,
) -> AgentNode {
    let name = match index {
        Some(index) => format!("In gate · {kind} {index}"),
        None => format!("In gate · {kind}"),
    };
    AgentNode {
        key: format!("gate:{pid}"),
        kind: AgentKind::Gate,
        name,
        task: claim.command.as_deref().map_or_default(one_line),
        activity: Vec::new(),
        state: AgentState::Running,
        started_at: claim.started.unwrap_or(now),
        stuck: None,
        model: None,
        effort: None,
        children: Vec::new(),
    }
}

/// The queue's tickets that no claim names, as queued nodes in queue order,
/// numbered by their 1-based place among those tickets: a gate that holds a
/// claim, the critical holder included, is not still queued.
fn tickets(
    state: &GateState,
    owners: &[Owner],
    claimed: &[u32],
    now: DateTime<Utc>,
) -> Vec<Placed> {
    let mut placed = Vec::new();
    let mut place = 0;
    for ticket in &state.queue {
        if claimed.contains(&ticket.pid) {
            continue;
        }
        place += 1;
        let Some(session_id) = place_of(ticket.cwd.as_deref(), owners) else {
            continue;
        };
        placed.push(Placed {
            session_id,
            node: ticket_node(place, ticket, now),
        });
    }
    placed
}

/// The ticket at `place` in the queue, as a queued node.
fn ticket_node(place: u32, ticket: &GateQueueTicket, now: DateTime<Utc>) -> AgentNode {
    AgentNode {
        key: format!("gate:{}", ticket.pid),
        kind: AgentKind::Gate,
        name: format!("Queued for gate · #{place}"),
        task: ticket.command_line.as_deref().map_or_default(one_line),
        activity: Vec::new(),
        state: AgentState::Queued,
        started_at: ticket.arrived.unwrap_or(now),
        stuck: None,
        model: None,
        effort: None,
        children: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use chrono::{DateTime, TimeZone as _, Utc};
    use protocol::{
        AgentKind, AgentState, GateClaim, GatePool, GateQueueTicket, GateSlot, GateSlotKind,
        GateState,
    };

    use super::{Owner, Placed, nodes};

    fn at(minute: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 28, 12, 0, 0)
            .single()
            .unwrap_or_default()
            + chrono::Duration::minutes(minute)
    }

    fn owner(id: &str, folders: &[&str]) -> Owner {
        Owner {
            id: id.to_owned(),
            folders: folders.iter().map(PathBuf::from).collect(),
        }
    }

    fn claim(pid: u32, cwd: Option<&str>, command: &str, started: DateTime<Utc>) -> GateClaim {
        GateClaim {
            pid: Some(pid),
            started: Some(started),
            cwd: cwd.map(str::to_owned),
            command: Some(command.to_owned()),
            ..GateClaim::default()
        }
    }

    fn slot(index: u32, claim: Option<GateClaim>, stale: Option<GateClaim>) -> GateSlot {
        GateSlot {
            index,
            name: format!("gate-heavy-{index}"),
            state: protocol::GateSlotState::Busy,
            claim,
            stale,
            processes: 0,
            last_line: None,
            critical: false,
            extra: None,
        }
    }

    fn pool(kind: GateSlotKind, slots: Vec<GateSlot>) -> GatePool {
        GatePool {
            kind,
            count: 2,
            default: 2,
            set: None,
            problem: None,
            slots,
            waiting: Vec::new(),
        }
    }

    fn ticket(
        pid: u32,
        cwd: Option<&str>,
        command: &str,
        arrived: DateTime<Utc>,
    ) -> GateQueueTicket {
        GateQueueTicket {
            kind: "heavy".to_owned(),
            holds: false,
            remote: false,
            pool: None,
            pinned: false,
            pid,
            arrived: Some(arrived),
            age_seconds: 0.0,
            cwd: cwd.map(str::to_owned),
            command_line: Some(command.to_owned()),
            reason: None,
            expected: None,
            command_key: None,
            repo: None,
            also_pools: Vec::new(),
        }
    }

    fn state_of(pools: Vec<GatePool>, queue: Vec<GateQueueTicket>) -> GateState {
        GateState {
            now: Some(at(0)),
            machine: "TESTBOX".to_owned(),
            processors: 8,
            critical: None,
            queue,
            pools,
            remote: None,
            builders: Vec::new(),
            covered: Vec::new(),
        }
    }

    fn placed_for<'a>(placed: &'a [Placed], session_id: &str) -> Vec<&'a protocol::AgentNode> {
        placed
            .iter()
            .filter(|placed| placed.session_id == session_id)
            .map(|placed| &placed.node)
            .collect()
    }

    /// A state whose critical mutex's row is held by `claim`, with `queue`
    /// arriving behind it.
    fn critical_state(claim: GateClaim, queue: Vec<GateQueueTicket>) -> GateState {
        let mut state = state_of(Vec::new(), queue);
        state.critical = Some(protocol::GateCriticalState {
            holder: Some(slot(0, Some(claim), None)),
            waiting: Vec::new(),
        });
        state
    }

    /// A critical gate's ticket, which it keeps to its end.
    fn critical_ticket(
        pid: u32,
        cwd: Option<&str>,
        command: &str,
        arrived: DateTime<Utc>,
    ) -> GateQueueTicket {
        GateQueueTicket {
            kind: "critical".to_owned(),
            holds: true,
            ..ticket(pid, cwd, command, arrived)
        }
    }

    #[test]
    fn a_heavy_slot_1_claim_with_a_worktree_folder_is_one_running_node() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![
                    slot(0, None, None),
                    slot(
                        1,
                        Some(claim(42, Some("C:/work/s1"), "cargo test", at(1))),
                        None,
                    ),
                ],
            )],
            Vec::new(),
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        let nodes = placed_for(&placed, "s1");
        assert_eq!(nodes.len(), 1, "{placed:?}");
        let node = nodes[0];
        assert_eq!(node.kind, AgentKind::Gate);
        assert_eq!(node.state, AgentState::Running);
        assert_eq!(node.key, "gate:42");
        assert_eq!(node.name, "In gate · heavy 1");
        assert_eq!(node.task, "cargo test");
        assert_eq!(node.started_at, at(1));
    }

    #[test]
    fn a_light_slot_claim_in_a_subfolder_is_worded_by_its_slot_kind() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Light,
                vec![slot(
                    0,
                    Some(claim(43, Some("C:/work/s1/sub"), "cargo fmt", at(1))),
                    None,
                )],
            )],
            Vec::new(),
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].session_id, "s1");
        assert_eq!(placed[0].node.name, "In gate · light 0");
    }

    #[test]
    fn a_stale_claim_with_a_worktree_folder_draws_no_node() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![slot(
                    0,
                    None,
                    Some(claim(44, Some("C:/work/s1"), "cargo test", at(1))),
                )],
            )],
            Vec::new(),
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        assert!(placed.is_empty(), "{placed:?}");
    }

    #[test]
    fn two_queue_tickets_in_a_worktree_folder_are_numbered_in_queue_order() {
        let state = state_of(
            Vec::new(),
            vec![
                ticket(51, Some("C:/work/s1"), "cargo test", at(1)),
                ticket(52, Some("C:/work/s1"), "cargo clippy", at(2)),
            ],
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        let nodes = placed_for(&placed, "s1");
        assert_eq!(nodes.len(), 2, "{placed:?}");
        assert_eq!(nodes[0].name, "Queued for gate · #1");
        assert_eq!(nodes[1].name, "Queued for gate · #2");
        assert_eq!(nodes[0].state, AgentState::Queued);
        assert_eq!(nodes[0].key, "gate:51");
        assert_eq!(nodes[0].task, "cargo test");
        assert_eq!(nodes[0].started_at, at(1));
    }

    #[test]
    fn a_pid_that_is_both_a_claim_and_a_ticket_draws_the_claim_alone() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![slot(
                    0,
                    Some(claim(61, Some("C:/work/s1"), "cargo test", at(1))),
                    None,
                )],
            )],
            vec![ticket(61, Some("C:/work/s1"), "cargo test", at(0))],
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        let nodes = placed_for(&placed, "s1");
        assert_eq!(nodes.len(), 1, "{placed:?}");
        assert_eq!(nodes[0].state, AgentState::Running);
        assert_eq!(nodes[0].name, "In gate · heavy 0");
    }

    #[test]
    fn an_entry_in_no_worktree_folder_or_with_no_folder_draws_no_node() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![
                    slot(
                        0,
                        Some(claim(71, Some("C:/elsewhere"), "cargo test", at(1))),
                        None,
                    ),
                    slot(1, Some(claim(72, None, "cargo test", at(1))), None),
                ],
            )],
            vec![
                ticket(73, Some("C:/elsewhere"), "cargo test", at(1)),
                ticket(74, None, "cargo test", at(1)),
            ],
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        assert!(placed.is_empty(), "{placed:?}");
    }

    #[test]
    fn a_folder_under_two_sessions_places_the_node_under_the_deeper_one() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![slot(
                    0,
                    Some(claim(81, Some("C:/work/deep/s2"), "cargo test", at(1))),
                    None,
                )],
            )],
            Vec::new(),
        );

        let placed = nodes(
            &state,
            &[owner("s1", &["C:/work"]), owner("s2", &["C:/work/deep"])],
            at(5),
        );

        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].session_id, "s2");
    }

    #[test]
    fn a_claim_with_no_process_id_draws_no_node() {
        let mut anonymous = claim(0, Some("C:/work/s1"), "cargo test", at(1));
        anonymous.pid = None;
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![slot(0, Some(anonymous), None)],
            )],
            Vec::new(),
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        assert!(placed.is_empty(), "{placed:?}");
    }

    #[test]
    fn a_sessions_claims_come_oldest_first_and_before_its_tickets() {
        let state = state_of(
            vec![pool(
                GateSlotKind::Heavy,
                vec![
                    slot(0, Some(claim(91, Some("C:/work/s1"), "newer", at(3))), None),
                    slot(1, Some(claim(92, Some("C:/work/s1"), "older", at(1))), None),
                ],
            )],
            vec![ticket(93, Some("C:/work/s1"), "waiting", at(2))],
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        let tasks: Vec<&str> = placed_for(&placed, "s1")
            .iter()
            .map(|node| node.task.as_str())
            .collect();
        assert_eq!(tasks, vec!["older", "newer", "waiting"]);
    }

    #[test]
    fn a_remote_pool_claim_is_a_remote_node() {
        let mut state = state_of(Vec::new(), Vec::new());
        state.remote = Some(protocol::GateRemotePool {
            count: 1,
            problem: None,
            slots: vec![slot(
                0,
                Some(claim(101, Some("C:/work/s1"), "cargo build", at(1))),
                None,
            )],
            name: None,
            hold: None,
            held_back: Vec::new(),
            own_slots: None,
        });

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].node.name, "In gate · remote 0");
    }

    #[test]
    fn a_critical_holder_is_in_the_gate_not_queued() {
        let state = critical_state(
            claim(111, Some("C:/work/s1"), "cargo test", at(1)),
            vec![critical_ticket(
                111,
                Some("C:/work/s1"),
                "cargo test",
                at(1),
            )],
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        let rows = placed_for(&placed, "s1");
        assert_eq!(rows.len(), 1, "{placed:?}");
        assert_eq!(rows[0].name, "In gate · critical");
        assert_eq!(rows[0].state, AgentState::Running);
        assert_eq!(rows[0].key, "gate:111");
    }

    #[test]
    fn a_critical_holders_ticket_does_not_push_others_back() {
        let state = critical_state(
            claim(111, Some("C:/work/s1"), "cargo test", at(1)),
            vec![
                critical_ticket(111, Some("C:/work/s1"), "cargo test", at(1)),
                ticket(112, Some("C:/work/s1"), "cargo clippy", at(2)),
            ],
        );

        let placed = nodes(&state, &[owner("s1", &["C:/work/s1"])], at(5));

        let queued: Vec<&protocol::AgentNode> = placed_for(&placed, "s1")
            .into_iter()
            .filter(|node| node.state == AgentState::Queued)
            .collect();
        assert_eq!(queued.len(), 1, "{placed:?}");
        assert_eq!(queued[0].name, "Queued for gate · #1");
        assert_eq!(queued[0].key, "gate:112");
    }
}
