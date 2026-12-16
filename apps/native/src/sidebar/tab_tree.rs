//! Builds the tabs view's containers: one per tab, with the sessions and runs
//! its panes show, and the bucket of those no tab shows.

use protocol::{AgentDescriptor, DispatchRunSnapshot, PaneFollow, SessionSnapshot, TabEntry};
use std::collections::{BTreeSet, HashMap, HashSet};

use super::order::{apply_session_order, cmp_ci};
use super::rows::{Container, ContainerKind, Leaf, LeafKind, UNBOUND_HOVER};
use super::tree::{NestOptions, container_key, leaf, nest_after, run_subagent_leaves};
use crate::tabs::{SessionRef, collect_panes};
use crate::target::HostKey;

/// The per-session state the tabs view orders and marks its leaves by: each
/// tab's manual session order, and the sessions that need attention or have
/// output not yet seen.
#[derive(Clone, Copy)]
pub struct TabRollups<'a> {
    pub session_order: &'a HashMap<String, Vec<String>>,
    pub attention: &'a HashSet<String>,
    pub unseen: &'a HashSet<String>,
}

/// One host's part of the tabs view: the sessions it lists, the agents its
/// labels read, and its rollups. Only This PC's `session_order` applies, as
/// the tabs are This PC's layout.
#[derive(Clone, Copy)]
pub struct TabHost<'a> {
    pub host: &'a HostKey,
    pub sessions: &'a [SessionSnapshot],
    /// The dispatch runs the host's daemon lists.
    pub runs: &'a [DispatchRunSnapshot],
    pub label_agents: &'a [AgentDescriptor],
    pub rollups: TabRollups<'a>,
}

impl TabHost<'_> {
    /// Session `s`'s tabs-view leaf, marked by this host's sets.
    fn leaf(&self, s: &SessionSnapshot) -> Leaf {
        let TabRollups {
            attention, unseen, ..
        } = self.rollups;
        Leaf {
            host: self.host.clone(),
            ..leaf(s, attention, unseen, true, self.label_agents)
        }
    }
}

/// The tabs view: one container per tab in the daemon's order, holding the
/// listed sessions its panes show, each once per host, This PC's in the
/// tab's manual order from This PC's `session_order` and then pane order,
/// then the other hosts' in pane order, then the dispatch runs its panes
/// follow in pane order (a diff tab's is empty); then Unbound when it
/// holds anything: This PC's sessions no pane shows sorted by label, then
/// every host's dispatch runs no tab follows, in `hosts` order, each
/// host's newest first and each leaf carrying its own host. A run a session
/// of its own host dispatched is never listed there or as followed: it nests
/// under that session's leaf in each tab that shows it ([`nest_tab_runs`]),
/// and shows nowhere while no tab does. `hosts` holds every host's part,
/// each pane's session looked up in its own host's. A finished subagent row
/// shows only when `show_finished_subagents`.
pub fn build_tab_containers(
    tabs: &[TabEntry],
    hosts: &[TabHost<'_>],
    collapsed: &BTreeSet<String>,
    show_finished_subagents: bool,
) -> Vec<Container> {
    let local = hosts.iter().find(|h| *h.host == HostKey::Local);
    let mut shown: HashSet<&str> = HashSet::new();
    let mut runs_shown: HashSet<(HostKey, String)> = HashSet::new();
    let mut out = Vec::new();
    for tab in tabs {
        let mut leaves = tab_leaves(
            tab,
            hosts,
            &mut shown,
            &mut runs_shown,
            show_finished_subagents,
        );
        nest_tab_runs(&mut leaves, hosts, collapsed, show_finished_subagents);
        out.push(tab_view_container(
            ContainerKind::Tab,
            &tab.id,
            tab.name.clone(),
            leaves,
            collapsed,
        ));
    }
    let mut leaves: Vec<Leaf> = Vec::new();
    if let Some(local) = local {
        let mut unbound: Vec<&SessionSnapshot> = local
            .sessions
            .iter()
            .filter(|s| !shown.contains(s.id.as_str()))
            .collect();
        unbound.sort_by(|a, b| cmp_ci(&a.label, &b.label));
        leaves.extend(unbound.into_iter().map(|s| local.leaf(s)));
    }
    for host in hosts {
        let mut runs: Vec<&DispatchRunSnapshot> = host
            .runs
            .iter()
            .filter(|run| {
                !runs_shown.contains(&(host.host.clone(), run.run_id.clone()))
                    && !linked_on(run, host)
            })
            .collect();
        crate::dispatch_runs::sort_newest_first(&mut runs);
        leaves.extend(
            runs.into_iter()
                .map(|run| crate::dispatch_runs::dispatch_leaf(run, host.host)),
        );
    }
    if !leaves.is_empty() {
        out.push(tab_view_container(
            ContainerKind::Unbound,
            "",
            "Unbound".to_owned(),
            leaves,
            collapsed,
        ));
    }
    out
}

/// `tab`'s leaves: each session its panes show, once per host and id, This
/// PC's in its manual order then the other hosts' in pane order, then the
/// dispatch runs its panes follow, once per run per tab, in pane order.
/// This PC's session ids join `shown`, and every followed run's host and
/// id join `runs_shown` however many tabs follow it.
fn tab_leaves<'a>(
    tab: &TabEntry,
    hosts: &[TabHost<'a>],
    shown: &mut HashSet<&'a str>,
    runs_shown: &mut HashSet<(HostKey, String)>,
    show_finished: bool,
) -> Vec<Leaf> {
    let mut seen: HashSet<SessionRef> = HashSet::new();
    let mut followed: HashSet<(HostKey, String)> = HashSet::new();
    let mut local: Vec<&'a SessionSnapshot> = Vec::new();
    let mut remote: Vec<Leaf> = Vec::new();
    let mut runs: Vec<Leaf> = Vec::new();
    for pane in tab.grid().map(collect_panes).unwrap_or_default() {
        let Some(host) = hosts.iter().find(|h| *h.host == pane.host) else {
            continue;
        };
        if let Some(id) = pane.session {
            let Some(s) = host.sessions.iter().find(|s| s.id == id) else {
                continue;
            };
            if !seen.insert(SessionRef::new(pane.host.clone(), id)) {
                continue;
            }
            if pane.host == HostKey::Local {
                local.push(s);
            } else {
                remote.push(host.leaf(s));
            }
        } else if let Some(run_id) = followed_run(pane.follow) {
            let Some(run) = host
                .runs
                .iter()
                .find(|run| run.run_id == run_id && !linked_on(run, host))
            else {
                continue;
            };
            let followed_run = (pane.host.clone(), run_id.to_owned());
            runs_shown.insert(followed_run.clone());
            if followed.insert(followed_run) {
                runs.push(crate::dispatch_runs::dispatch_leaf(run, &pane.host));
                runs.extend(run_subagent_leaves(&pane.host, run, None, 0, show_finished));
            }
        }
    }
    let this_pc = hosts.iter().find(|h| *h.host == HostKey::Local);
    let mut leaves: Vec<Leaf> = match this_pc {
        Some(this_pc) => {
            let order = this_pc.rollups.session_order.get(&tab.id);
            apply_session_order(local, order)
                .into_iter()
                .map(|s| {
                    shown.insert(s.id.as_str());
                    this_pc.leaf(s)
                })
                .collect()
        }
        None => Vec::new(),
    };
    leaves.extend(remote);
    leaves.extend(runs);
    leaves
}

/// Whether a session `host` lists dispatched `run`, which then shows only
/// nested under that session ([`nest_tab_runs`]).
fn linked_on(run: &DispatchRunSnapshot, host: &TabHost<'_>) -> bool {
    run.session_id.as_deref().is_some_and(|id| {
        host.sessions
            .iter()
            .any(|s| s.conversation_id.as_deref() == Some(id))
    })
}

/// Nests the subagents and runs each session leaf of a tab's `leaves`
/// started right after it, as [`nest_after`] does; the first leaf of a host
/// and conversation takes its runs.
fn nest_tab_runs(
    leaves: &mut Vec<Leaf>,
    hosts: &[TabHost<'_>],
    collapsed: &BTreeSet<String>,
    show_finished: bool,
) {
    let mut taken: HashSet<(HostKey, String)> = HashSet::new();
    let mut at = 0;
    while at < leaves.len() {
        if let Some((session, runs)) = tab_host_rows(&leaves[at], hosts, &mut taken)
            && (!crate::subagents::shown(&session.subagents, show_finished).is_empty()
                || !runs.is_empty())
        {
            at += nest_after(
                leaves,
                at,
                session,
                runs,
                NestOptions {
                    collapsed,
                    show_finished,
                },
            );
        }
        at += 1;
    }
}

/// The session `leaf` stands for on its own host, and the runs that session
/// dispatched there; none for a subagent or run leaf, or a session no host
/// lists, and no runs for a conversation an earlier leaf in `taken` took.
fn tab_host_rows<'a>(
    leaf: &Leaf,
    hosts: &[TabHost<'a>],
    taken: &mut HashSet<(HostKey, String)>,
) -> Option<(&'a SessionSnapshot, Vec<&'a DispatchRunSnapshot>)> {
    if leaf.kind != LeafKind::Session {
        return None;
    }
    let host = hosts.iter().find(|h| *h.host == leaf.host)?;
    let session = host.sessions.iter().find(|s| s.id == leaf.id)?;
    let runs = match session.conversation_id.as_deref() {
        Some(conversation) if taken.insert((leaf.host.clone(), conversation.to_owned())) => host
            .runs
            .iter()
            .filter(|run| run.session_id.as_deref() == Some(conversation))
            .collect(),
        _ => Vec::new(),
    };
    Some((session, runs))
}

/// The run `follow` names, when it follows a dispatch run.
fn followed_run(follow: Option<&PaneFollow>) -> Option<&str> {
    match follow {
        Some(PaneFollow::DispatchRun { run_id }) => Some(run_id.as_str()),
        _ => None,
    }
}

fn tab_view_container(
    kind: ContainerKind,
    id: &str,
    name: String,
    leaves: Vec<Leaf>,
    collapsed: &BTreeSet<String>,
) -> Container {
    let key = container_key(kind, id);
    let hover = match kind {
        ContainerKind::Unbound => UNBOUND_HOVER.to_owned(),
        _ => format!("Tab \"{name}\""),
    };
    Container {
        collapsed: collapsed.contains(&key),
        attention: leaves.iter().any(Leaf::shows_attention),
        host: HostKey::Local,
        key,
        id: id.to_owned(),
        kind,
        plain: false,
        name,
        summary: None,
        hover: Some(hover),
        path: None,
        leaves,
    }
}
