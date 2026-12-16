//! What a Plan board shows: the inputs a read depends on, each repo's team as
//! far as it is known without reading git, the last good read, the sessions
//! working on each issue, and the board made of them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use protocol::{
    LinearKeyState, PlanBoard, PlanIssue, PlanProblem, PlanProject, PlanRepo, PlanTeamSource,
    RepoEntry, SessionSnapshot,
};
use tokio::time::Instant;

use crate::dashboard::linear::issue_from_branch;
use crate::plan_board::BoardRead;
use crate::server::linear::{LinearFeed, is_live, session_identifiers};

/// What a repo adds to a read's inputs; its other fields change no board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RepoKey {
    id: String,
    path: String,
    is_git: bool,
}

/// Everything a read depends on, compared by value: a read's result counts
/// only while it still equals the one the read began with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stamp {
    /// Which Linear key is in use.
    pub(super) generation: u64,
    /// The host's Linear switch.
    enabled: bool,
    /// The workspace's team keys.
    pub(super) team_keys: Vec<String>,
    /// The team key saved for each repo, by repo id.
    pub(super) saved: BTreeMap<String, String>,
    repos: Vec<RepoKey>,
}

impl Stamp {
    pub(super) fn of(
        feed: &LinearFeed,
        saved: BTreeMap<String, String>,
        repos: &[RepoEntry],
    ) -> Self {
        Self {
            generation: feed.generation,
            enabled: feed.enabled,
            team_keys: feed.team_keys.clone(),
            saved,
            repos: repos
                .iter()
                .map(|repo| RepoKey {
                    id: repo.id.clone(),
                    path: repo.path.clone(),
                    is_git: repo.is_git,
                })
                .collect(),
        }
    }

    /// Whether `other` differs from this one in its team keys at most.
    pub(super) fn same_but_team_keys(&self, other: &Self) -> bool {
        self.generation == other.generation
            && self.enabled == other.enabled
            && self.saved == other.saved
            && self.repos == other.repos
    }

    /// Every team key a session may name an issue of.
    pub(super) fn known_teams(&self) -> Vec<String> {
        self.team_keys
            .iter()
            .chain(self.saved.values())
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// The team the last read inferred for one repo, `None` when it has none.
struct Inferred {
    path: String,
    team_keys: Vec<String>,
    team_key: Option<String>,
}

/// The teams the reads inferred from the repos' git history, so the owner can
/// list the repos without running git.
#[derive(Default)]
pub(super) struct InferredTeams {
    by_repo: HashMap<String, Inferred>,
}

/// The repos and their teams, as far as they are known.
pub(super) struct RepoList {
    pub(super) repos: Vec<PlanRepo>,
    /// Whether every repo's team is known: none waits for a read to infer it.
    pub(super) settled: bool,
}

impl InferredTeams {
    /// Remember what a read begun with `stamp` resolved. A repo with a saved
    /// team keeps what was inferred for it before.
    pub(super) fn learn(&mut self, stamp: &Stamp, resolved: &[PlanRepo]) {
        self.by_repo
            .retain(|id, _| stamp.repos.iter().any(|repo| repo.id == *id));
        for (key, repo) in stamp.repos.iter().zip(resolved) {
            if repo.source == PlanTeamSource::Saved {
                continue;
            }
            self.by_repo.insert(
                key.id.clone(),
                Inferred {
                    path: key.path.clone(),
                    team_keys: stamp.team_keys.clone(),
                    team_key: repo.team_key.clone(),
                },
            );
        }
    }

    /// Forget every inferred team, as when the workspace may have changed.
    pub(super) fn clear(&mut self) {
        self.by_repo.clear();
    }

    /// Every repo of `stamp` with its team, in the registry's order: the
    /// saved one, else the one last inferred while its team still exists.
    pub(super) fn list(&self, stamp: &Stamp) -> RepoList {
        let mut settled = true;
        let repos = stamp
            .repos
            .iter()
            .map(|repo| {
                if let Some(key) = stamp.saved.get(&repo.id) {
                    return plan_repo(repo, Some(key.clone()), PlanTeamSource::Saved);
                }
                if !repo.is_git || stamp.team_keys.is_empty() {
                    return plan_repo(repo, None, PlanTeamSource::None);
                }
                let known = self
                    .by_repo
                    .get(&repo.id)
                    .filter(|known| known.path == repo.path);
                settled &= known.is_some_and(|known| known.team_keys == stamp.team_keys);
                match known.and_then(|known| known.team_key.as_ref()) {
                    Some(key) if stamp.team_keys.contains(key) => {
                        plan_repo(repo, Some(key.clone()), PlanTeamSource::Inferred)
                    }
                    _ => plan_repo(repo, None, PlanTeamSource::None),
                }
            })
            .collect();
        RepoList { repos, settled }
    }
}

fn plan_repo(repo: &RepoKey, team_key: Option<String>, source: PlanTeamSource) -> PlanRepo {
    PlanRepo {
        repo_id: repo.id.clone(),
        team_key,
        source,
    }
}

/// The team keys `repos` read their issues from, each once, sorted.
pub(super) fn teams_in_use(repos: &[PlanRepo]) -> BTreeSet<String> {
    repos
        .iter()
        .filter_map(|repo| repo.team_key.clone())
        .collect()
}

/// The last good read of the board.
pub(super) struct BoardCopy {
    /// The inputs the read began with.
    pub(super) stamp: Stamp,
    pub(super) open_identifiers: Arc<HashSet<String>>,
    pub(super) done: Arc<BoardRead>,
    /// The teams both reads asked for. The inputs may stay the same while a
    /// repo's history comes to name another team.
    pub(super) teams: BTreeSet<String>,
    /// When `done` was read; a later good read may have kept it.
    pub(super) done_at: Instant,
    pub(super) issues: Vec<PlanIssue>,
    pub(super) projects: Vec<PlanProject>,
    pub(super) fetched_at: DateTime<Utc>,
    pub(super) read_at: Instant,
}

/// The ids of the live sessions working on each issue, sorted, by the issue's
/// identifier.
pub(super) type SessionIndex = HashMap<String, BTreeSet<String>>;

/// The live sessions of `snapshots` by the issues they name: in their label,
/// user label or terminal title, or in the branch of any member.
pub(super) fn index_sessions(snapshots: &[SessionSnapshot], team_keys: &[String]) -> SessionIndex {
    let mut index = SessionIndex::new();
    for snapshot in snapshots.iter().filter(|snapshot| is_live(snapshot)) {
        let branches = snapshot
            .members
            .iter()
            .filter_map(|member| issue_from_branch(&member.branch));
        for identifier in session_identifiers(snapshot, team_keys)
            .into_iter()
            .chain(branches)
        {
            index
                .entry(identifier)
                .or_default()
                .insert(snapshot.id.clone());
        }
    }
    index
}

/// Why `feed` allows no read of Linear, if it does not: the first reason that
/// holds, in the order the Linear hub refuses a loan of its key.
pub(super) fn feed_problem(feed: &LinearFeed) -> Option<PlanProblem> {
    if feed.offline {
        return Some(PlanProblem::Offline);
    }
    if !feed.enabled {
        return Some(PlanProblem::Off);
    }
    match feed.key {
        LinearKeyState::Stored | LinearKeyState::Environment => None,
        LinearKeyState::Rejected => Some(PlanProblem::KeyRejected),
        LinearKeyState::Missing | LinearKeyState::Unreachable | LinearKeyState::Unknown => {
            Some(PlanProblem::NoKey)
        }
    }
}

/// The problem of a board over `feed` and `list`: what keeps Linear from
/// being read, else that no repo has a team, once that is known.
pub(super) fn problem_of(feed: &LinearFeed, list: &RepoList) -> Option<PlanProblem> {
    feed_problem(feed).or_else(|| {
        let no_team = list.repos.iter().all(|repo| repo.team_key.is_none());
        (feed.teams_read && list.settled && no_team).then_some(PlanProblem::NoTeams)
    })
}

/// The board to send: the problem alone with the repos when there is one, else
/// the last good read's issues of the teams in use, with the sessions working
/// on them, stale with `failure` when the last read failed.
pub(super) fn board_of(
    problem: Option<PlanProblem>,
    repos: Vec<PlanRepo>,
    copy: Option<&BoardCopy>,
    failure: Option<&String>,
    sessions: &SessionIndex,
) -> PlanBoard {
    if problem.is_some() {
        return PlanBoard {
            problem,
            repos,
            ..PlanBoard::default()
        };
    }
    let teams = teams_in_use(&repos);
    PlanBoard {
        fetched_at: copy.map(|copy| copy.fetched_at),
        stale: failure.is_some(),
        error: failure.cloned(),
        problem: None,
        repos,
        projects: copy.map_or_else(Vec::new, |copy| projects_of(&copy.projects, &teams)),
        issues: copy.map_or_else(Vec::new, |copy| issues_of(&copy.issues, &teams, sessions)),
    }
}

/// The projects of `teams`, each listing only the teams in use.
fn projects_of(projects: &[PlanProject], teams: &BTreeSet<String>) -> Vec<PlanProject> {
    projects
        .iter()
        .cloned()
        .filter_map(|mut project| {
            project.team_keys.retain(|key| teams.contains(key));
            (!project.team_keys.is_empty()).then_some(project)
        })
        .collect()
}

/// The issues of `teams` with the sessions working on each. An issue whose
/// parent belongs to a team left out names no parent.
fn issues_of(
    issues: &[PlanIssue],
    teams: &BTreeSet<String>,
    sessions: &SessionIndex,
) -> Vec<PlanIssue> {
    let left_out: HashSet<&str> = issues
        .iter()
        .filter(|issue| !teams.contains(&issue.team_key))
        .map(|issue| issue.identifier.as_str())
        .collect();
    issues
        .iter()
        .filter(|issue| !left_out.contains(issue.identifier.as_str()))
        .cloned()
        .map(|mut issue| {
            if issue
                .parent
                .as_deref()
                .is_some_and(|parent| left_out.contains(parent))
            {
                issue.parent = None;
            }
            issue.session_ids = sessions
                .get(&issue.identifier)
                .map(|ids| ids.iter().cloned().collect())
                .unwrap_or_default();
            issue
        })
        .collect()
}
