//! The order of containers and sessions, which containers are active, and how
//! a folder finds the container it belongs to.

use protocol::{ContainerRef, DispatchRunSnapshot, RepoEntry, SessionSnapshot, WorkspaceEntry};
use std::cmp::Ordering;
use std::collections::HashSet;

use super::rows::{Container, ContainerKind, CwdHome};
use super::tree::{container_key, session_home};
use super::view_prefs::RepoSort;

/// Sessions named in `order` first, in that order; the rest keep their
/// place after them. Ids of sessions that are gone are skipped.
pub(super) fn apply_session_order<'a>(
    sessions: Vec<&'a SessionSnapshot>,
    order: Option<&Vec<String>>,
) -> Vec<&'a SessionSnapshot> {
    let Some(order) = order.filter(|o| !o.is_empty()) else {
        return sessions;
    };
    let mut out: Vec<&SessionSnapshot> = order
        .iter()
        .filter_map(|id| sessions.iter().copied().find(|s| &s.id == id))
        .collect();
    out.extend(sessions.iter().copied().filter(|s| !order.contains(&s.id)));
    out
}

/// Containers named in `order` first, in that order; unlisted workspaces
/// and then unlisted repos follow in their incoming order.
pub(super) fn apply_container_order(
    workspaces: Vec<Container>,
    repos: Vec<Container>,
    order: &[ContainerRef],
) -> Vec<Container> {
    let mut workspaces: Vec<Option<Container>> = workspaces.into_iter().map(Some).collect();
    let mut repos: Vec<Option<Container>> = repos.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for entry in order {
        let (pool, id) = match entry {
            ContainerRef::Workspace(id) => (&mut workspaces, id),
            ContainerRef::Repo(id) => (&mut repos, id),
        };
        if let Some(slot) = pool
            .iter_mut()
            .find(|c| c.as_ref().is_some_and(|c| &c.id == id))
        {
            out.extend(slot.take());
        }
    }
    out.extend(workspaces.into_iter().flatten());
    out.extend(repos.into_iter().flatten());
    out
}

/// The keys of the repo and workspace containers a live session counts for
/// ([`crate::repo_remove::is_live`]: orphans, headless runs and plain shells
/// count). A repo is active when a session's member names it, or a member's
/// start folder, one of the session's worktrees or its current folder is the
/// repo's folder or under it; a workspace when a session was spawned for it
/// or any of its member repos is active. A dispatch run that can still work
/// marks the repo or workspace it is placed in active.
#[must_use]
pub(crate) fn active_container_keys(
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    sessions: &[SessionSnapshot],
    runs: &[DispatchRunSnapshot],
) -> HashSet<String> {
    let members = member_repo_ids(workspaces);
    let run_keys: Vec<String> = runs
        .iter()
        .filter(|run| crate::dispatch_runs::marks_active(run.status))
        .filter_map(|run| run_active_key(run, repos, workspaces, sessions, &members))
        .collect();
    let mut keys = session_container_keys(repos, workspaces, sessions);
    keys.extend(run_keys);
    keys
}

/// The container working run `run` keeps active: its host session's, the
/// one it nests in (`tree::nest_runs`), when a listed session dispatched it,
/// else its own ([`run_container`]).
fn run_active_key(
    run: &DispatchRunSnapshot,
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    sessions: &[SessionSnapshot],
    members: &HashSet<&str>,
) -> Option<String> {
    let host = run.session_id.as_deref().and_then(|conversation| {
        sessions
            .iter()
            .find(|s| s.conversation_id.as_deref() == Some(conversation))
    });
    if let Some(host) = host {
        return session_home(host, repos, workspaces, members).active_key();
    }
    match run_container(run, repos, workspaces, members) {
        CwdHome::Workspace(id) => Some(container_key(ContainerKind::Workspace, &id)),
        CwdHome::Repo(id) => Some(container_key(ContainerKind::Repo, &id)),
        CwdHome::Dir(_) => None,
    }
}

/// The ids of every workspace's member repos.
pub(super) fn member_repo_ids(workspaces: &[WorkspaceEntry]) -> HashSet<&str> {
    workspaces
        .iter()
        .flat_map(|w| w.member_repo_ids.iter().map(String::as_str))
        .collect()
}

/// Where dispatch run `run` belongs: the container of its main checkout,
/// else of its worktree, found as a plain shell's folder is.
pub(super) fn run_container(
    run: &DispatchRunSnapshot,
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    members: &HashSet<&str>,
) -> CwdHome {
    find_container_for_cwd(
        crate::dispatch_runs::run_home(run),
        repos,
        workspaces,
        members,
    )
}

/// [`active_container_keys`]' part a live session counts for.
fn session_container_keys(
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    sessions: &[SessionSnapshot],
) -> HashSet<String> {
    let live: Vec<&SessionSnapshot> = sessions
        .iter()
        .filter(|s| crate::repo_remove::is_live(s))
        .collect();
    let active_repos: HashSet<&str> = repos
        .iter()
        .filter(|repo| live.iter().any(|s| counts_for_repo(s, repo)))
        .map(|repo| repo.id.as_str())
        .collect();
    let mut keys: HashSet<String> = active_repos
        .iter()
        .map(|id| container_key(ContainerKind::Repo, id))
        .collect();
    for w in workspaces {
        let spawned_for = live
            .iter()
            .any(|s| s.workspace_id.as_deref() == Some(w.id.as_str()));
        let member_active = w
            .member_repo_ids
            .iter()
            .any(|id| active_repos.contains(id.as_str()));
        if spawned_for || member_active {
            keys.insert(container_key(ContainerKind::Workspace, &w.id));
        }
    }
    keys
}

/// Whether `s` counts for `repo`: a member names it, or a member's start
/// folder, one of its worktrees or its current folder is the repo's folder or
/// under it.
fn counts_for_repo(s: &SessionSnapshot, repo: &RepoEntry) -> bool {
    let under = |path: &str| !path.is_empty() && path_contains(&repo.path, path);
    s.members
        .iter()
        .any(|m| m.repo_id == repo.id || under(&m.worktree_path))
        || s.worktree_paths.iter().any(|path| under(path))
        || s.current_cwd.as_deref().is_some_and(under)
}

/// Whether a session of `container` needs the owner: the Needs You list
/// shows it.
pub(super) fn needs_you(container: &Container) -> bool {
    container.leaves.iter().any(crate::needs_you::is_listed)
}

/// The group `container` sorts into under `sort`, lower first: under Needs
/// you on top 0 for needing the owner, 1 for active, 2 for the rest; under
/// Active first 0 for active, 1 for the rest; under Manual 0. A shell, folder
/// or Detached row is always 3, after every repo and workspace.
#[must_use]
pub fn sort_group(container: &Container, sort: RepoSort, active: &HashSet<String>) -> u8 {
    if !matches!(
        container.kind,
        ContainerKind::Repo | ContainerKind::Workspace
    ) {
        return 3;
    }
    let inactive = u8::from(!active.contains(&container.key));
    match sort {
        RepoSort::Manual => 0,
        RepoSort::Active => inactive,
        RepoSort::NeedsYou if needs_you(container) => 0,
        RepoSort::NeedsYou => 1 + inactive,
    }
}

/// `containers` in `sort`'s order: the repo and workspace rows sorted into
/// its groups ([`sort_group`]), each group keeping their incoming manual
/// order, and every other row after them in its own order.
#[must_use]
pub fn sort_containers(
    mut containers: Vec<Container>,
    sort: RepoSort,
    active: &HashSet<String>,
) -> Vec<Container> {
    containers.sort_by_key(|c| sort_group(c, sort, active));
    containers
}

pub(super) fn cmp_ci(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// The container a plain shell's working directory belongs to: the longest
/// registered repo path containing it, or the workspace that repo is a member
/// of, or else its own directory.
pub fn find_container_for_cwd(
    cwd: &str,
    repos: &[RepoEntry],
    workspaces: &[WorkspaceEntry],
    members: &HashSet<&str>,
) -> CwdHome {
    let best = deepest_repo_for_cwd(cwd, repos);
    if let Some(repo) = best {
        if let Some(w) = workspaces
            .iter()
            .find(|w| w.member_repo_ids.contains(&repo.id))
        {
            return CwdHome::Workspace(w.id.clone());
        }
        if !members.contains(repo.id.as_str()) {
            return CwdHome::Repo(repo.id.clone());
        }
    }
    CwdHome::Dir(normalize_fs_path(cwd))
}

/// The registered repo whose path holds `cwd` most deeply, by
/// [`path_contains`]; of two repos whose paths are the same length, the first
/// of them wins.
pub(crate) fn deepest_repo_for_cwd<'r>(cwd: &str, repos: &'r [RepoEntry]) -> Option<&'r RepoEntry> {
    repos
        .iter()
        .filter(|repo| path_contains(&repo.path, cwd))
        .fold(None::<&RepoEntry>, |best, repo| match best {
            Some(best)
                if normalize_fs_path(&repo.path).len() <= normalize_fs_path(&best.path).len() =>
            {
                Some(best)
            }
            _ => Some(repo),
        })
}

/// Whether a member of `session` holds `cwd` more deeply than `repo`, the
/// registered repo that matched it: such a folder is the session's own, a
/// worktree kept under a repo registered higher up, not that repo's.
pub(crate) fn own_member_holds(session: &SessionSnapshot, cwd: &str, repo: &RepoEntry) -> bool {
    let repo_len = normalize_fs_path(&repo.path).len();
    session.members.iter().any(|member| {
        let worktree = &member.worktree_path;
        !worktree.is_empty()
            && path_contains(worktree, cwd)
            && normalize_fs_path(worktree).len() > repo_len
    })
}

fn path_contains(parent: &str, child: &str) -> bool {
    let parent = normalize_fs_path(parent).to_lowercase();
    let child = normalize_fs_path(child).to_lowercase();
    if parent == child {
        return true;
    }
    let sep = if parent.contains('\\') { '\\' } else { '/' };
    // A root keeps its trailing separator, so what is left after it has none.
    child
        .strip_prefix(&parent)
        .is_some_and(|rest| parent.ends_with(sep) || rest.starts_with(sep))
}

/// Windows-looking paths (a drive prefix or any backslash) get backslashes;
/// trailing separators go, except on a root of three characters or fewer.
pub(crate) fn normalize_fs_path(path: &str) -> String {
    let drive = matches!(
        path.as_bytes(),
        [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic()
    );
    let windows_like = drive || path.contains('\\');
    let normalized = if windows_like {
        path.replace('/', "\\")
    } else {
        path.to_owned()
    };
    if normalized.chars().count() <= 3 {
        return normalized;
    }
    let sep = if windows_like { '\\' } else { '/' };
    normalized.trim_end_matches(sep).to_owned()
}

pub(super) fn path_leaf_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    match trimmed.rsplit(['\\', '/']).next() {
        Some(leaf) if !leaf.is_empty() => leaf.to_owned(),
        _ => path.to_owned(),
    }
}
