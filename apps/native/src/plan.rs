//! The Plan board's model: the last board and per-team backlogs a host sent,
//! the repo and Active only filter, the four columns of cards, the backlog
//! list and each repo lane's summary. Plain Rust with unit tests so every
//! rule here is testable without GPUI.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use protocol::{PlanBoard, PlanColumn, PlanIssue, PlanProblem, PlanRepo, PlanTeamSource};
use serde::{Deserialize, Serialize};

use crate::sidebar::read_choice;

/// How many cards a To-do group shows before it is expanded.
pub const TODO_GROUP_SHOWN: usize = 7;
/// How many To-do issues a repo lane's summary lists as next up.
pub const REPO_NEXT_UP: usize = 3;
/// How long a backlog answer is kept before an open column asks again.
const BACKLOG_KEPT: Duration = Duration::from_secs(300);

/// The board's state as the store sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanStatus {
    /// No board has arrived, or the board carries neither a problem nor a read time.
    Loading,
    /// The host has no board and gives this reason; it wins over every other field.
    Problem(PlanProblem),
    /// The last good board is cached and the last read failed.
    Stale {
        /// When the board was last read successfully, when known.
        fetched_at: Option<DateTime<Utc>>,
        /// Why the last read failed.
        error: Option<String>,
    },
    /// The board was read successfully.
    Fresh {
        /// When the board was read.
        fetched_at: DateTime<Utc>,
    },
}

/// How the Plan tab shows its board: an optional repo pick, the Active only switch and
/// the issue detail's width.
/// Saved as `plan` in the layout file; a value that does not read falls back on its own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanFilter {
    /// The picked repo's id; `None` shows All.
    #[serde(deserialize_with = "repo_or_all")]
    pub repo: Option<String>,
    /// Keep only issues of teams belonging to an active repo, unless a repo is picked.
    #[serde(deserialize_with = "active_only_or_off")]
    pub active_only: bool,
    /// The issue detail's dragged width, in px; `None` is the default one.
    #[serde(deserialize_with = "width_or_default")]
    pub detail_width: Option<f32>,
}

/// Reads `plan.repo`: a value that is not text loads as none.
fn repo_or_all<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    read_choice(deserializer, "plan.repo", "all repos")
}

/// Reads `plan.active_only`: a value that is not a bool loads as off.
fn active_only_or_off<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    read_choice(deserializer, "plan.active_only", "off")
}

/// Reads `plan.detail_width`: a value that is not a number loads as none.
fn width_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f32>, D::Error> {
    read_choice(deserializer, "plan.detail_width", "the default")
}

/// A To-do group's identity: its team key and its project id, when it has one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupKey {
    /// The team key of the group's issues.
    pub team_key: String,
    /// The Linear project id the group's issues share; `None` for issues without one.
    pub project_id: Option<String>,
}

/// One repo pill above the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPill<'a> {
    /// The repo's id.
    pub repo_id: &'a str,
    /// The Linear team key the repo reads.
    pub team_key: &'a str,
    /// Whether the filter picks this repo.
    pub selected: bool,
    /// Whether the repo is active.
    pub active: bool,
}

/// One issue card in a To-do group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCard<'a> {
    /// The issue the card shows.
    pub issue: &'a PlanIssue,
    /// Whether the card belongs to its parent card's group.
    pub nested: bool,
}

/// One To-do group: the issues of one team and project, capped unless expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoGroup<'a> {
    /// The group's key.
    pub key: GroupKey,
    /// The project's name; `None` when the group has no project or the board does not list it.
    pub name: Option<&'a str>,
    /// The cards shown: every card when expanded or within the cap, else the first few.
    pub cards: Vec<PlanCard<'a>>,
    /// How many cards of the group are left out of `cards`.
    pub more: usize,
}

/// How many issues each column holds after the filter, capped cards included.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanCounts {
    /// The To-do issues.
    pub todo: usize,
    /// The Doing issues.
    pub doing: usize,
    /// The Blocked issues.
    pub blocked: usize,
    /// The Done issues.
    pub done: usize,
}

impl PlanCounts {
    /// The issues in all four columns.
    #[must_use]
    pub fn total(self) -> usize {
        self.todo + self.doing + self.blocked + self.done
    }
}

/// Everything the Plan board draws, after the filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanColumns<'a> {
    /// One pill per repo with a team, in the board's order.
    pub pills: Vec<PlanPill<'a>>,
    /// The ids of the repos with no team key, in the board's order.
    pub without_team: Vec<&'a str>,
    /// The To-do column's groups.
    pub todo: Vec<TodoGroup<'a>>,
    /// The Doing column's issues, in board order.
    pub doing: Vec<&'a PlanIssue>,
    /// The Blocked column's issues, in board order.
    pub blocked: Vec<&'a PlanIssue>,
    /// The Done column's issues, in board order.
    pub done: Vec<&'a PlanIssue>,
    /// The counts for the four columns.
    pub counts: PlanCounts,
}

/// One repo lane's Plan summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoSummary<'a> {
    /// The team's first To-do issues in board order.
    pub next_up: Vec<&'a PlanIssue>,
    /// How many To-do issues are past `next_up`.
    pub more: usize,
    /// How many To-do issues the team has.
    pub todo: usize,
}

/// The stored backlogs of the teams the filter shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanBacklogView<'a> {
    /// The answered teams' issues, in team order and then the daemon's order.
    pub issues: Vec<&'a PlanIssue>,
    /// The shown teams with no stored answer yet, in team order.
    pub unanswered: Vec<&'a str>,
    /// Whether any shown team's stored answer is stale.
    pub stale: bool,
    /// The oldest read time among the shown teams' answers, when any carries one.
    pub fetched_at: Option<DateTime<Utc>>,
}

/// One team's backlog as its host answered it.
#[derive(Debug, Clone)]
pub struct BacklogAnswer {
    /// The team's backlog issues, in the daemon's order.
    pub issues: Vec<PlanIssue>,
    /// When the daemon read them, when known.
    pub fetched_at: Option<DateTime<Utc>>,
    /// Whether the daemon's last read failed, so the issues are a kept copy.
    pub stale: bool,
    /// When the answer arrived, on this client's clock.
    pub received: Instant,
}

struct GroupBuild<'a> {
    key: GroupKey,
    name: Option<&'a str>,
    cards: Vec<PlanCard<'a>>,
}

/// The last Plan board and each team's last backlog answer.
#[derive(Debug, Default)]
pub struct PlanStore {
    board: Option<PlanBoard>,
    backlogs: BTreeMap<String, BacklogAnswer>,
}

impl PlanStore {
    /// Replaces the board whole.
    pub fn set_board(&mut self, board: PlanBoard) {
        self.board = Some(board);
    }

    /// Replaces one team's backlog answer.
    pub fn keep_backlog(&mut self, team_key: String, answer: BacklogAnswer) {
        self.backlogs.insert(team_key, answer);
    }

    /// The shown teams whose backlog is missing or was answered five minutes
    /// or more before `now`, in team order.
    #[must_use]
    pub fn backlog_due<'a>(
        &'a self,
        filter: &PlanFilter,
        live_repo_ids: &BTreeSet<String>,
        now: Instant,
    ) -> Vec<&'a str> {
        let fresh =
            |answer: &BacklogAnswer| now.saturating_duration_since(answer.received) < BACKLOG_KEPT;
        self.teams_shown(filter, live_repo_ids)
            .into_iter()
            .filter(|team| !self.backlogs.get(*team).is_some_and(fresh))
            .collect()
    }

    /// The ids of the board's repos with no team key, in the board's order.
    #[must_use]
    pub fn without_team(&self) -> Vec<&str> {
        self.board.as_ref().map(without_team).unwrap_or_default()
    }

    /// Whether `repo_id`'s team is one saved on the repo.
    #[must_use]
    pub fn team_saved(&self, repo_id: &str) -> bool {
        let mut repos = self.board.iter().flat_map(|board| &board.repos);
        repos.any(|repo| repo.repo_id == repo_id && repo.source == PlanTeamSource::Saved)
    }

    /// Forgets the board and every team's backlog answer.
    pub fn clear(&mut self) {
        self.board = None;
        self.backlogs.clear();
    }

    /// The board's state: loading, a problem, a stale cached board or a fresh one.
    #[must_use]
    pub fn status(&self) -> PlanStatus {
        let Some(board) = self.board.as_ref() else {
            return PlanStatus::Loading;
        };
        if let Some(problem) = board.problem.clone() {
            return PlanStatus::Problem(problem);
        }
        if board.stale {
            return PlanStatus::Stale {
                fetched_at: board.fetched_at,
                error: board.error.clone(),
            };
        }
        match board.fetched_at {
            Some(fetched_at) => PlanStatus::Fresh { fetched_at },
            None => PlanStatus::Loading,
        }
    }

    /// Whether the host read a board and gives no reason to have none.
    #[must_use]
    pub fn was_read(&self) -> bool {
        self.board
            .as_ref()
            .is_some_and(|board| board.problem.is_none() && board.fetched_at.is_some())
    }

    /// The name of project `id`, when the board lists it.
    #[must_use]
    pub fn project_name(&self, id: &str) -> Option<&str> {
        project_name(self.board.as_ref()?, Some(id))
    }

    /// Finds an issue on the board itself.
    #[must_use]
    pub fn board_issue(&self, identifier: &str) -> Option<&PlanIssue> {
        let mut issues = self.board.iter().flat_map(|board| &board.issues);
        issues.find(|issue| issue.identifier == identifier)
    }

    /// Finds an issue on the board, else in any team's backlog.
    #[must_use]
    pub fn issue(&self, identifier: &str) -> Option<&PlanIssue> {
        let mut backlogs = self.backlogs.values().flat_map(|a| &a.issues);
        self.board_issue(identifier)
            .or_else(|| backlogs.find(|issue| issue.identifier == identifier))
    }

    /// Everything the Plan board draws after `filter`.
    #[must_use]
    pub fn columns<'a>(
        &'a self,
        filter: &PlanFilter,
        live_repo_ids: &BTreeSet<String>,
        expanded: &BTreeSet<GroupKey>,
    ) -> PlanColumns<'a> {
        let Some(board) = self.board.as_ref() else {
            return PlanColumns::default();
        };
        let teams = allowed_teams(board, filter, live_repo_ids);
        let todo = column_issues(board, teams.as_ref(), &PlanColumn::Todo);
        let doing = column_issues(board, teams.as_ref(), &PlanColumn::Doing);
        let blocked = column_issues(board, teams.as_ref(), &PlanColumn::Blocked);
        let done = column_issues(board, teams.as_ref(), &PlanColumn::Done);
        let counts = PlanCounts {
            todo: todo.len(),
            doing: doing.len(),
            blocked: blocked.len(),
            done: done.len(),
        };
        PlanColumns {
            pills: pills(board, filter, live_repo_ids),
            without_team: without_team(board),
            todo: todo_groups(board, &todo, expanded),
            doing,
            blocked,
            done,
            counts,
        }
    }

    /// The repo that stands for each team key, by its id: the picked repo for
    /// its own team, else the first shown pill's repo on that team, else the
    /// board's first repo on it.
    #[must_use]
    pub fn team_repos<'a>(
        &'a self,
        filter: &PlanFilter,
        live_repo_ids: &BTreeSet<String>,
    ) -> HashMap<&'a str, &'a str> {
        let Some(board) = self.board.as_ref() else {
            return HashMap::new();
        };
        let mut named = HashMap::new();
        let pills = pills(board, filter, live_repo_ids);
        // The picked repo first, then the other shown ones.
        let (picked, shown): (Vec<_>, Vec<_>) = pills.iter().partition(|pill| pill.selected);
        for pill in picked.into_iter().chain(shown) {
            named.entry(pill.team_key).or_insert(pill.repo_id);
        }
        for repo in &board.repos {
            if let Some(team) = repo.team_key.as_deref() {
                named.entry(team).or_insert(repo.repo_id.as_str());
            }
        }
        named
    }

    /// The ids of the board's repos on team `team_key`, in the board's order.
    #[must_use]
    pub fn team_repo_ids(&self, team_key: &str) -> Vec<&str> {
        let repos = self.board.iter().flat_map(|board| &board.repos);
        repos
            .filter(|repo| repo.team_key.as_deref() == Some(team_key))
            .map(|repo| repo.repo_id.as_str())
            .collect()
    }

    /// The distinct team keys the filter lets through, in the board's repo order.
    #[must_use]
    pub fn teams_shown<'a>(
        &'a self,
        filter: &PlanFilter,
        live_repo_ids: &BTreeSet<String>,
    ) -> Vec<&'a str> {
        let Some(board) = self.board.as_ref() else {
            return Vec::new();
        };
        let mut teams = Vec::new();
        for repo in &board.repos {
            if let Some(team) = repo.team_key.as_deref()
                && team_shown(board, repo, filter, live_repo_ids)
                && !teams.contains(&team)
            {
                teams.push(team);
            }
        }
        teams
    }

    /// The stored backlogs of the teams the filter shows.
    #[must_use]
    pub fn backlog<'a>(
        &'a self,
        filter: &PlanFilter,
        live_repo_ids: &BTreeSet<String>,
    ) -> PlanBacklogView<'a> {
        let mut issues = Vec::new();
        let mut unanswered = Vec::new();
        let mut stale = false;
        let mut fetched_at: Option<DateTime<Utc>> = None;
        for team in self.teams_shown(filter, live_repo_ids) {
            let Some(answer) = self.backlogs.get(team) else {
                unanswered.push(team);
                continue;
            };
            issues.extend(answer.issues.iter());
            stale |= answer.stale;
            fetched_at = fetched_at.into_iter().chain(answer.fetched_at).min();
        }
        PlanBacklogView {
            issues,
            unanswered,
            stale,
            fetched_at,
        }
    }

    /// One repo lane's Plan summary; `None` when the repo is not on the board, has no team or no board was read.
    #[must_use]
    pub fn repo_summary(&self, repo_id: &str) -> Option<RepoSummary<'_>> {
        let board = self.board.as_ref()?;
        board.fetched_at?;
        let repo = board.repos.iter().find(|repo| repo.repo_id == repo_id)?;
        let team = repo.team_key.as_deref()?;
        let todo: Vec<&PlanIssue> = board
            .issues
            .iter()
            .filter(|issue| issue.column == PlanColumn::Todo && issue.team_key == team)
            .collect();
        let total = todo.len();
        let next_up: Vec<&PlanIssue> = todo.into_iter().take(REPO_NEXT_UP).collect();
        let more = total - next_up.len();
        Some(RepoSummary {
            next_up,
            more,
            todo: total,
        })
    }
}

type Live = BTreeSet<String>;

fn picked_team<'a>(board: &'a PlanBoard, filter: &PlanFilter) -> Option<&'a str> {
    let id = filter.repo.as_deref()?;
    let repo = board.repos.iter().find(|repo| repo.repo_id == id)?;
    repo.team_key.as_deref()
}

fn repo_active(board: &PlanBoard, repo: &PlanRepo, live: &Live) -> bool {
    if live.contains(&repo.repo_id) {
        return true;
    }
    let Some(team) = repo.team_key.as_deref() else {
        return false;
    };
    board.issues.iter().any(|issue| {
        issue.team_key == team
            && (issue.column == PlanColumn::Doing || !issue.session_ids.is_empty())
    })
}

fn allowed_teams<'a>(
    board: &'a PlanBoard,
    filter: &PlanFilter,
    live: &Live,
) -> Option<BTreeSet<&'a str>> {
    if picked_team(board, filter).is_none() && !filter.active_only {
        return None;
    }
    let mut teams = BTreeSet::new();
    for repo in &board.repos {
        if let Some(team) = repo.team_key.as_deref()
            && team_shown(board, repo, filter, live)
        {
            teams.insert(team);
        }
    }
    Some(teams)
}

fn column_issues<'a>(
    board: &'a PlanBoard,
    teams: Option<&BTreeSet<&str>>,
    column: &PlanColumn,
) -> Vec<&'a PlanIssue> {
    let matching = |issue: &&PlanIssue| {
        &issue.column == column && teams.is_none_or(|teams| teams.contains(issue.team_key.as_str()))
    };
    board.issues.iter().filter(matching).collect()
}

fn pills<'a>(board: &'a PlanBoard, filter: &PlanFilter, live: &Live) -> Vec<PlanPill<'a>> {
    let mut pills = Vec::new();
    for repo in &board.repos {
        let Some(team_key) = repo.team_key.as_deref() else {
            continue;
        };
        let selected = filter.repo.as_deref() == Some(repo.repo_id.as_str());
        let active = repo_active(board, repo, live);
        if filter.active_only && !active && !selected {
            continue;
        }
        pills.push(PlanPill {
            repo_id: &repo.repo_id,
            team_key,
            selected,
            active,
        });
    }
    pills
}

fn without_team(board: &PlanBoard) -> Vec<&str> {
    let untagged = board.repos.iter().filter(|r| r.team_key.is_none());
    untagged.map(|r| r.repo_id.as_str()).collect()
}

fn todo_groups<'a>(
    board: &'a PlanBoard,
    issues: &[&'a PlanIssue],
    expanded: &BTreeSet<GroupKey>,
) -> Vec<TodoGroup<'a>> {
    let mut groups: Vec<GroupBuild<'a>> = Vec::new();
    let mut current: Option<usize> = None;
    for &issue in issues {
        let (index, nested) = place_issue(board, &mut groups, &mut current, issue);
        groups[index].cards.push(PlanCard { issue, nested });
    }
    let built = groups.into_iter();
    built.map(|group| finish_group(group, expanded)).collect()
}

fn finish_group<'a>(mut group: GroupBuild<'a>, expanded: &BTreeSet<GroupKey>) -> TodoGroup<'a> {
    let total = group.cards.len();
    if !expanded.contains(&group.key) && total > TODO_GROUP_SHOWN {
        group.cards.truncate(TODO_GROUP_SHOWN);
    }
    let more = total - group.cards.len();
    TodoGroup {
        key: group.key,
        name: group.name,
        cards: group.cards,
        more,
    }
}

fn place_issue<'a>(
    board: &'a PlanBoard,
    groups: &mut Vec<GroupBuild<'a>>,
    current: &mut Option<usize>,
    issue: &'a PlanIssue,
) -> (usize, bool) {
    if let Some(index) = *current
        && let Some(parent) = issue.parent.as_deref()
        && groups[index]
            .cards
            .iter()
            .any(|card| card.issue.identifier == parent)
    {
        return (index, true);
    }
    let key = GroupKey {
        team_key: issue.team_key.clone(),
        project_id: issue.project_id.clone(),
    };
    let index = if let Some(index) = groups.iter().position(|group| group.key == key) {
        index
    } else {
        let name = project_name(board, issue.project_id.as_deref());
        groups.push(GroupBuild {
            key,
            name,
            cards: Vec::new(),
        });
        groups.len() - 1
    };
    *current = Some(index);
    (index, false)
}

fn project_name<'a>(board: &'a PlanBoard, project_id: Option<&str>) -> Option<&'a str> {
    let id = project_id?;
    let project = board.projects.iter().find(|p| p.id == id)?;
    Some(project.name.as_str())
}

fn team_shown(board: &PlanBoard, repo: &PlanRepo, filter: &PlanFilter, live: &Live) -> bool {
    if let Some(team) = picked_team(board, filter) {
        return repo.team_key.as_deref() == Some(team);
    }
    if filter.active_only {
        return repo_active(board, repo, live);
    }
    repo.team_key.is_some()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use protocol::PlanProject;
    fn time(text: &str) -> DateTime<Utc> {
        text.parse::<DateTime<Utc>>().expect("a valid time")
    }
    fn stamp() -> DateTime<Utc> {
        time("2026-11-18T09:30:00Z")
    }
    fn issue(id: &str, team: &str, column: &PlanColumn) -> PlanIssue {
        let f = serde_json::json!({
            "identifier": id, "title": id, "url": id, "team_key": team, "column": column
        });
        serde_json::from_value(f).expect("a plan issue")
    }
    fn todo(id: &str, team: &str, project: Option<&str>) -> PlanIssue {
        let mut issue = issue(id, team, &PlanColumn::Todo);
        issue.project_id = project.map(str::to_owned);
        issue
    }
    fn child(parent: &str, id: &str, project: Option<&str>) -> PlanIssue {
        let mut child = todo(id, "RT", project);
        child.parent = Some(parent.to_owned());
        child
    }
    fn repo(id: &str, team: Option<&str>) -> PlanRepo {
        let f = serde_json::json!({"repo_id": id, "team_key": team, "source": "none"});
        serde_json::from_value(f).expect("a repo")
    }
    fn repos(items: &[(&str, Option<&str>)]) -> Vec<PlanRepo> {
        items.iter().map(|&(id, team)| repo(id, team)).collect()
    }
    fn project(id: &str, name: &str) -> PlanProject {
        let f = serde_json::json!({"id": id, "name": name, "url": ""});
        serde_json::from_value(f).expect("a project")
    }
    fn board(
        repos: Vec<PlanRepo>,
        projects: Vec<PlanProject>,
        issues: Vec<PlanIssue>,
    ) -> PlanBoard {
        PlanBoard {
            fetched_at: Some(stamp()),
            repos,
            projects,
            issues,
            ..PlanBoard::default()
        }
    }
    fn store_of(repos: Vec<PlanRepo>, issues: Vec<PlanIssue>) -> PlanStore {
        let mut store = PlanStore::default();
        store.set_board(board(repos, Vec::new(), issues));
        store
    }
    fn store_rt(projects: Vec<PlanProject>, issues: Vec<PlanIssue>) -> PlanStore {
        let mut store = PlanStore::default();
        store.set_board(board(repos(&[("r1", Some("RT"))]), projects, issues));
        store
    }
    fn todo_store(count: usize) -> PlanStore {
        let issues = (0..count)
            .map(|i| todo(&format!("RT-{i}"), "RT", Some("p1")))
            .collect();
        store_rt(vec![project("p1", "Plan tab")], issues)
    }
    #[test]
    fn team_repo_ids_lists_a_teams_repos_in_board_order() {
        let listed = repos(&[
            ("z", Some("RT")),
            ("y", Some("OT")),
            ("x", None),
            ("a", Some("RT")),
        ]);
        let store = store_of(listed, Vec::new());
        assert_eq!(store.team_repo_ids("RT"), ["z", "a"]);
        assert_eq!(store.team_repo_ids("NO"), [""; 0]);
        assert_eq!(PlanStore::default().team_repo_ids("RT"), [""; 0]);
    }
    fn filter(repo: Option<&str>, active_only: bool) -> PlanFilter {
        PlanFilter {
            repo: repo.map(str::to_owned),
            active_only,
            ..PlanFilter::default()
        }
    }
    fn live(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }
    fn key(team: &str, project: Option<&str>) -> GroupKey {
        GroupKey {
            team_key: team.to_owned(),
            project_id: project.map(str::to_owned),
        }
    }
    fn stale_board(fetched_at: Option<DateTime<Utc>>, error: &str) -> PlanBoard {
        PlanBoard {
            fetched_at,
            stale: true,
            error: Some(error.to_owned()),
            ..PlanBoard::default()
        }
    }
    fn stale(fetched_at: Option<DateTime<Utc>>, error: &str) -> PlanStatus {
        PlanStatus::Stale {
            fetched_at,
            error: Some(error.to_owned()),
        }
    }
    fn ids<'a>(issues: &[&'a PlanIssue]) -> Vec<&'a str> {
        let ids = issues.iter().map(|issue| issue.identifier.as_str());
        ids.collect()
    }
    fn todo_ids<'a>(columns: &PlanColumns<'a>) -> Vec<(&'a str, bool)> {
        let cards = columns.todo.iter().flat_map(|group| &group.cards);
        cards
            .map(|card| (card.issue.identifier.as_str(), card.nested))
            .collect()
    }
    fn group_keys<'a, 'g>(groups: &'a [TodoGroup<'g>]) -> Vec<(&'a str, Option<&'a str>)> {
        let key = |g: &'a TodoGroup<'g>| (g.key.team_key.as_str(), g.key.project_id.as_deref());
        groups.iter().map(key).collect()
    }
    fn tally(columns: &PlanColumns<'_>) -> [usize; 4] {
        let c = columns.counts;
        [c.todo, c.doing, c.blocked, c.done]
    }
    fn columns_of<'a>(store: &'a PlanStore, filter: &PlanFilter) -> PlanColumns<'a> {
        store.columns(filter, &live(&[]), &BTreeSet::new())
    }
    #[test]
    fn a_detail_width_that_is_missing_or_no_number_loads_as_the_default() {
        let load = |width: Option<serde_json::Value>| -> PlanFilter {
            let mut saved = serde_json::json!({ "repo": "r1", "active_only": true });
            if let Some(width) = width {
                saved["detail_width"] = width;
            }
            serde_json::from_value(saved).expect("a filter")
        };
        assert_eq!(load(None), filter(Some("r1"), true));
        for bad in [
            serde_json::json!("wide"),
            serde_json::json!([440]),
            serde_json::json!(true),
            serde_json::Value::Null,
        ] {
            assert_eq!(load(Some(bad.clone())), filter(Some("r1"), true), "{bad}");
        }
        let kept = load(Some(serde_json::json!(512.5)));
        assert_eq!(kept.detail_width, Some(512.5));
    }
    #[test]
    fn status_is_loading_before_a_board_and_for_an_empty_default_board() {
        assert_eq!(PlanStore::default().status(), PlanStatus::Loading);
        let mut store = PlanStore::default();
        store.set_board(PlanBoard::default());
        assert_eq!(store.status(), PlanStatus::Loading);
    }
    #[test]
    fn a_problem_wins_over_a_cached_fetched_at() {
        let variants = [
            PlanProblem::NoKey,
            PlanProblem::KeyRejected,
            PlanProblem::Off,
            PlanProblem::Offline,
            PlanProblem::NoTeams,
            PlanProblem::Unknown,
        ];
        for problem in variants {
            let mut board = board(vec![], vec![], vec![]);
            board.problem = Some(problem.clone());
            let mut store = PlanStore::default();
            store.set_board(board);
            assert_eq!(store.status(), PlanStatus::Problem(problem));
        }
    }
    #[test]
    fn a_stale_board_keeps_its_time_and_error_or_only_its_error() {
        let mut store = PlanStore::default();
        store.set_board(stale_board(Some(stamp()), "HTTP 500"));
        assert_eq!(store.status(), stale(Some(stamp()), "HTTP 500"));
        store.set_board(stale_board(None, "timed out"));
        assert_eq!(store.status(), stale(None, "timed out"));
    }
    #[test]
    fn a_filter_on_a_missing_or_teamless_repo_reads_as_all() {
        let rs = repos(&[("r1", Some("RT")), ("r2", None)]);
        let is = vec![todo("RT-1", "RT", None), todo("OT-1", "OT", None)];
        let store = store_of(rs, is);
        let all = columns_of(&store, &filter(None, false));
        let expected = [("RT-1", false), ("OT-1", false)];
        assert_eq!(todo_ids(&all), expected);
        assert_eq!(all.without_team, ["r2"]);
        for picked in ["removed", "r2"] {
            let columns = columns_of(&store, &filter(Some(picked), false));
            assert_eq!(columns, all, "{picked}");
        }
    }
    #[test]
    fn picking_one_of_two_repos_on_a_team_selects_only_that_pill() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("RT")), ("c", Some("OT"))]);
        let is = vec![todo("RT-1", "RT", None), todo("OT-1", "OT", None)];
        let store = store_of(rs, is);
        let columns = columns_of(&store, &filter(Some("a"), false));
        assert_eq!(todo_ids(&columns), [("RT-1", false)]);
        let flags = columns.pills.iter().map(|p| (p.repo_id, p.selected));
        let expected = [("a", true), ("b", false), ("c", false)];
        assert_eq!(flags.collect::<Vec<_>>(), expected);
        let other = columns_of(&store, &filter(Some("b"), false));
        assert_eq!(todo_ids(&other), [("RT-1", false)]);
        assert!(other.pills[1].selected);
    }
    #[test]
    fn a_shared_team_is_named_by_its_first_repo_unless_another_is_picked() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("RT")), ("c", None)]);
        let store = store_of(rs, vec![]);
        let named = |picked| store.team_repos(&filter(picked, false), &live(&[]));
        assert_eq!(named(None), HashMap::from([("RT", "a")]));
        assert_eq!(named(Some("a")), HashMap::from([("RT", "a")]));
        assert_eq!(named(Some("b")), HashMap::from([("RT", "b")]));
        assert_eq!(named(Some("c")), HashMap::from([("RT", "a")]));
        assert!(
            PlanStore::default()
                .team_repos(&filter(None, false), &live(&[]))
                .is_empty()
        );
    }
    #[test]
    fn active_only_names_a_team_by_its_shown_repo() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("RT"))]);
        let store = store_of(rs, vec![todo("RT-1", "RT", None)]);
        let (only, live_b) = (filter(None, true), live(&["b"]));
        let shown = store.columns(&only, &live_b, &BTreeSet::new());
        let pills: Vec<&str> = shown.pills.iter().map(|pill| pill.repo_id).collect();
        assert_eq!(pills, ["b"]);
        let named = store.team_repos(&only, &live_b);
        assert_eq!(named, HashMap::from([("RT", "b")]));
    }
    #[test]
    fn a_live_repo_does_not_rename_its_team_with_active_only_off() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("RT"))]);
        let store = store_of(rs, vec![todo("RT-1", "RT", None)]);
        let named = store.team_repos(&filter(None, false), &live(&["b"]));
        assert_eq!(named, HashMap::from([("RT", "a")]));
    }
    #[test]
    fn the_counts_total_every_column() {
        let counts = PlanCounts {
            todo: 1,
            doing: 2,
            blocked: 4,
            done: 8,
        };
        assert_eq!(counts.total(), 15);
    }
    #[test]
    fn active_only_keeps_teams_active_through_doing_a_session_or_a_live_repo() {
        let mut session = todo("OT-1", "OT", None);
        session.session_ids = vec!["s1".to_owned()];
        let items = [
            ("a", Some("RT")),
            ("b", Some("OT")),
            ("c", Some("LT")),
            ("d", Some("XT")),
        ];
        let rs = repos(&items);
        let is = vec![
            todo("RT-1", "RT", None),
            issue("RT-2", "RT", &PlanColumn::Doing),
            session,
            todo("LT-1", "LT", None),
            todo("XT-1", "XT", None),
        ];
        let store = store_of(rs, is);
        let live_ids = live(&["c"]);
        let columns = store.columns(&filter(None, true), &live_ids, &BTreeSet::new());
        let pills: Vec<_> = columns.pills.iter().map(|p| p.repo_id).collect();
        assert_eq!(pills, ["a", "b", "c"]);
        assert!(columns.pills.iter().all(|p| p.active));
        let expected = [("RT-1", false), ("OT-1", false), ("LT-1", false)];
        assert_eq!(todo_ids(&columns), expected);
        assert_eq!(ids(&columns.doing), ["RT-2"]);
        assert_eq!(tally(&columns), [3, 1, 0, 0]);
    }
    #[test]
    fn a_picked_inactive_repo_wins_over_active_only() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("OT"))]);
        let is = vec![todo("RT-1", "RT", None), todo("OT-1", "OT", None)];
        let store = store_of(rs, is);
        let columns = columns_of(&store, &filter(Some("a"), true));
        assert_eq!(columns.pills.len(), 1);
        let pill = &columns.pills[0];
        let state = (pill.repo_id, pill.selected, pill.active);
        assert_eq!(state, ("a", true, false));
        assert_eq!(todo_ids(&columns), [("RT-1", false)]);
    }
    #[test]
    fn a_todo_group_shows_seven_cards_unless_expanded() {
        let seven = todo_store(7);
        let columns = columns_of(&seven, &filter(None, false));
        assert_eq!((columns.todo[0].cards.len(), columns.todo[0].more), (7, 0));
        let eight = todo_store(8);
        let columns = columns_of(&eight, &filter(None, false));
        assert_eq!((columns.todo[0].cards.len(), columns.todo[0].more), (7, 1));
        let expanded = BTreeSet::from([key("RT", Some("p1"))]);
        let empty = live(&[]);
        let full = eight.columns(&filter(None, false), &empty, &expanded);
        assert_eq!((full.todo[0].cards.len(), full.todo[0].more), (8, 0));
    }
    #[test]
    fn a_sub_issue_in_another_project_follows_its_parent_group() {
        let ps = vec![project("p1", "One"), project("p2", "Two")];
        let a = todo("RT-1", "RT", Some("p1"));
        let b = child("RT-1", "RT-2", Some("p2"));
        let store = store_rt(ps, vec![a, b]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(group_keys(&columns.todo), [("RT", Some("p1"))]);
        assert_eq!(todo_ids(&columns), [("RT-1", false), ("RT-2", true)]);
    }
    #[test]
    fn a_sub_issue_whose_parent_is_in_doing_stays_in_its_own_group() {
        let ps = vec![project("p1", "One"), project("p2", "Two")];
        let a = issue("RT-1", "RT", &PlanColumn::Doing);
        let b = child("RT-1", "RT-2", Some("p2"));
        let store = store_rt(ps, vec![a, b]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(group_keys(&columns.todo), [("RT", Some("p2"))]);
        assert_eq!(todo_ids(&columns), [("RT-2", false)]);
        assert_eq!(ids(&columns.doing), ["RT-1"]);
    }
    #[test]
    fn a_grandchild_joins_the_same_group_nested() {
        let ps = vec![project("p1", "A"), project("p2", "B"), project("p3", "C")];
        let a = todo("RT-1", "RT", Some("p1"));
        let b = child("RT-1", "RT-2", Some("p2"));
        let c = child("RT-2", "RT-3", Some("p3"));
        let store = store_rt(ps, vec![a, b, c]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(group_keys(&columns.todo), [("RT", Some("p1"))]);
        let expected = [("RT-1", false), ("RT-2", true), ("RT-3", true)];
        assert_eq!(todo_ids(&columns), expected);
    }
    #[test]
    fn a_project_split_by_another_keeps_one_group_at_its_first_place() {
        let ps = vec![project("p1", "One"), project("p2", "Two")];
        let a = todo("RT-1", "RT", Some("p1"));
        let b = todo("RT-2", "RT", Some("p2"));
        let c = todo("RT-3", "RT", Some("p1"));
        let store = store_rt(ps, vec![a, b, c]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(
            group_keys(&columns.todo),
            [("RT", Some("p1")), ("RT", Some("p2"))]
        );
        let expected = [("RT-1", false), ("RT-3", false), ("RT-2", false)];
        assert_eq!(todo_ids(&columns), expected);
    }
    #[test]
    fn the_same_project_id_in_two_teams_makes_two_groups() {
        let a = todo("RT-1", "RT", Some("p1"));
        let b = todo("OT-1", "OT", Some("p1"));
        let store = store_rt(vec![project("p1", "Shared")], vec![a, b]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(
            group_keys(&columns.todo),
            [("RT", Some("p1")), ("OT", Some("p1"))]
        );
        assert_eq!(columns.todo[0].name, Some("Shared"));
        assert_eq!(columns.todo[1].name, Some("Shared"));
    }
    #[test]
    fn an_unlisted_project_id_gets_a_group_with_no_name() {
        let store = store_rt(vec![], vec![todo("RT-1", "RT", Some("ghost"))]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(group_keys(&columns.todo), [("RT", Some("ghost"))]);
        assert_eq!(columns.todo[0].name, None);
        let store = store_rt(vec![], vec![todo("RT-2", "RT", None)]);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(group_keys(&columns.todo), [("RT", None)]);
        assert_eq!(columns.todo[0].name, None);
    }
    #[test]
    fn backlog_and_unknown_issues_stay_out_of_columns_and_counts() {
        let is = vec![
            todo("RT-1", "RT", None),
            issue("RT-2", "RT", &PlanColumn::Backlog),
            issue("RT-3", "RT", &PlanColumn::Unknown),
            issue("RT-4", "RT", &PlanColumn::Doing),
            issue("RT-5", "RT", &PlanColumn::Blocked),
            issue("RT-6", "RT", &PlanColumn::Done),
        ];
        let store = store_rt(vec![], is);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(todo_ids(&columns), [("RT-1", false)]);
        assert_eq!(ids(&columns.doing), ["RT-4"]);
        assert_eq!(ids(&columns.blocked), ["RT-5"]);
        assert_eq!(ids(&columns.done), ["RT-6"]);
        assert_eq!(tally(&columns), [1, 1, 1, 1]);
    }
    #[test]
    fn counts_keep_the_full_number_of_a_capped_group() {
        let store = todo_store(8);
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!((columns.todo[0].cards.len(), columns.todo[0].more), (7, 1));
        assert_eq!(columns.counts.todo, 8);
        assert_eq!(tally(&columns), [8, 0, 0, 0]);
    }
    fn keep(
        store: &mut PlanStore,
        team_key: String,
        issues: Vec<PlanIssue>,
        fetched_at: Option<DateTime<Utc>>,
        stale: bool,
    ) {
        let received = Instant::now();
        let answer = BacklogAnswer {
            issues,
            fetched_at,
            stale,
            received,
        };
        store.keep_backlog(team_key, answer);
    }
    #[test]
    fn a_backlog_is_due_until_answered_and_again_after_five_minutes() {
        let mut store = store_of(repos(&[("a", Some("RT")), ("b", Some("OT"))]), vec![]);
        let (all, none) = (filter(None, false), live(&[]));
        let start = Instant::now();
        assert_eq!(store.backlog_due(&all, &none, start), ["RT", "OT"]);
        let answer = BacklogAnswer {
            issues: vec![],
            fetched_at: None,
            stale: false,
            received: start,
        };
        store.keep_backlog("RT".to_owned(), answer);
        let after = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(store.backlog_due(&all, &none, after(299)), ["OT"]);
        assert_eq!(store.backlog_due(&all, &none, after(300)), ["RT", "OT"]);
        let picked = filter(Some("a"), false);
        let due = store.backlog_due(&picked, &none, after(1));
        assert_eq!(due, Vec::<&str>::new());
    }
    #[test]
    fn only_a_saved_team_counts_as_saved() {
        let mut board = board(
            repos(&[("a", Some("RT")), ("b", Some("OT")), ("c", None)]),
            vec![],
            vec![],
        );
        board.repos[0].source = PlanTeamSource::Saved;
        board.repos[1].source = PlanTeamSource::Inferred;
        board.repos[2].source = PlanTeamSource::None;
        let mut store = PlanStore::default();
        store.set_board(board);
        let saved = ["a", "b", "c", "ghost"].map(|id| store.team_saved(id));
        assert_eq!(saved, [true, false, false, false]);
        assert_eq!(store.without_team(), ["c"]);
    }
    #[test]
    fn the_backlog_keeps_answered_teams_issues_and_names_the_rest() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("RT")), ("c", Some("OT"))]);
        let mut store = store_of(rs, vec![]);
        assert_eq!(
            store.teams_shown(&filter(None, false), &live(&[])),
            ["RT", "OT"]
        );
        let issues = vec![todo("RT-100", "RT", None), todo("RT-101", "RT", None)];
        keep(&mut store, "RT".to_owned(), issues, Some(stamp()), false);
        let view = store.backlog(&filter(None, false), &live(&[]));
        assert_eq!(ids(&view.issues), ["RT-100", "RT-101"]);
        assert_eq!(view.unanswered, ["OT"]);
        let state = (view.stale, view.fetched_at);
        assert_eq!(state, (false, Some(stamp())));
        let found = store.issue("RT-101").map(|i| i.identifier.as_str());
        assert_eq!(found, Some("RT-101"));
        assert_eq!(store.issue("OT-9"), None);
    }
    #[test]
    fn a_second_answer_replaces_a_backlog_and_clear_forgets_everything() {
        let mut store = store_rt(vec![], vec![todo("RT-1", "RT", None)]);
        let issues = vec![todo("RT-100", "RT", None)];
        keep(&mut store, "RT".to_owned(), issues, None, false);
        let issues = vec![todo("RT-101", "RT", None)];
        keep(&mut store, "RT".to_owned(), issues, None, false);
        let view = store.backlog(&filter(None, false), &live(&[]));
        assert_eq!(ids(&view.issues), ["RT-101"]);
        assert_eq!(store.issue("RT-100"), None);
        store.clear();
        assert_eq!(store.status(), PlanStatus::Loading);
        let empty = PlanColumns::default();
        assert_eq!(columns_of(&store, &filter(None, false)), empty);
        assert_eq!(store.issue("RT-1"), None);
        let cleared = store.backlog(&filter(None, false), &live(&[]));
        assert_eq!(cleared.issues, Vec::<&PlanIssue>::new());
        let r1 = repos(&[("r1", Some("RT"))]);
        let board = board(r1, vec![], vec![todo("RT-2", "RT", None)]);
        store.set_board(board);
        assert!(matches!(store.status(), PlanStatus::Fresh { .. }));
        let columns = columns_of(&store, &filter(None, false));
        assert_eq!(todo_ids(&columns), [("RT-2", false)]);
        assert_eq!((store.issue("RT-1"), store.issue("RT-101")), (None, None));
    }
    #[test]
    fn repo_summary_lists_three_next_up_issues_and_counts_the_rest() {
        for (count, next_up, more) in [(0_usize, 0, 0), (3, 3, 0), (5, 3, 2)] {
            let mut issues = vec![
                issue("RT-doing", "RT", &PlanColumn::Doing),
                todo("OT-1", "OT", None),
            ];
            let range = 0..count;
            issues.extend(range.map(|i| todo(&format!("RT-{i}"), "RT", None)));
            let rs = repos(&[("r1", Some("RT"))]);
            let store = store_of(rs, issues);
            let summary = store.repo_summary("r1").expect("the repo is on the board");
            assert_eq!(summary.next_up.len(), next_up, "{count}");
            assert_eq!((summary.more, summary.todo), (more, count), "{count}");
            let expected = ["RT-0", "RT-1", "RT-2"][..next_up].to_vec();
            assert_eq!(ids(&summary.next_up), expected);
        }
    }
    #[test]
    fn repo_summary_is_none_for_a_teamless_repo_or_before_a_read() {
        let store = store_of(repos(&[("r1", None)]), vec![todo("RT-1", "RT", None)]);
        assert_eq!(store.repo_summary("r1"), None);
        assert_eq!(store.repo_summary("missing"), None);
        assert_eq!(PlanStore::default().repo_summary("r1"), None);
        let mut never = PlanStore::default();
        let mut unread = board(repos(&[("r1", Some("RT"))]), vec![], vec![]);
        unread.fetched_at = None;
        never.set_board(unread);
        assert_eq!(never.repo_summary("r1"), None);
        let read = store_of(repos(&[("r1", Some("RT"))]), vec![]);
        assert!(read.repo_summary("r1").is_some());
    }
    #[test]
    fn a_backlog_view_reports_stale_and_the_oldest_fetched_at() {
        let rs = repos(&[("r1", Some("RT")), ("r2", Some("OT"))]);
        let mut store = store_of(rs, vec![]);
        let older = time("2026-11-18T08:00:00Z");
        let newer = time("2026-11-18T09:30:00Z");
        let first = vec![todo("RT-1", "RT", None)];
        keep(&mut store, "RT".to_owned(), first, Some(older), true);
        let second = vec![todo("OT-1", "OT", None)];
        keep(&mut store, "OT".to_owned(), second, Some(newer), false);
        let view = store.backlog(&filter(None, false), &live(&[]));
        assert_eq!(ids(&view.issues), ["RT-1", "OT-1"]);
        assert_eq!(view.unanswered, Vec::<&str>::new());
        assert_eq!((view.stale, view.fetched_at), (true, Some(older)));
        let mut no_time = store_of(repos(&[("r1", Some("RT"))]), vec![]);
        let first = vec![todo("RT-1", "RT", None)];
        keep(&mut no_time, "RT".to_owned(), first, None, false);
        let view = no_time.backlog(&filter(None, false), &live(&[]));
        assert_eq!((view.stale, view.fetched_at), (false, None));
    }
    #[test]
    fn teams_shown_and_backlog_follow_a_picked_repo() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("OT"))]);
        let mut store = store_of(rs, vec![]);
        let rt = vec![todo("RT-1", "RT", None)];
        keep(&mut store, "RT".to_owned(), rt, Some(stamp()), false);
        let ot = vec![todo("OT-1", "OT", None)];
        keep(&mut store, "OT".to_owned(), ot, Some(stamp()), false);
        let picked = filter(Some("a"), false);
        assert_eq!(store.teams_shown(&picked, &live(&[])), ["RT"]);
        let view = store.backlog(&picked, &live(&[]));
        assert_eq!(ids(&view.issues), ["RT-1"]);
        assert_eq!(view.unanswered, Vec::<&str>::new());
    }
    #[test]
    fn teams_shown_and_backlog_follow_active_only() {
        let rs = repos(&[("a", Some("RT")), ("b", Some("OT")), ("c", Some("LT"))]);
        let doing = issue("OT-2", "OT", &PlanColumn::Doing);
        let mut store = store_of(rs, vec![doing]);
        let rt = vec![todo("RT-1", "RT", None)];
        keep(&mut store, "RT".to_owned(), rt, Some(stamp()), false);
        let ot = vec![todo("OT-1", "OT", None)];
        keep(&mut store, "OT".to_owned(), ot, Some(stamp()), false);
        let only = filter(None, true);
        let live_ids = live(&["c"]);
        assert_eq!(store.teams_shown(&only, &live_ids), ["OT", "LT"]);
        let view = store.backlog(&only, &live_ids);
        assert_eq!(ids(&view.issues), ["OT-1"]);
        assert_eq!(view.unanswered, ["LT"]);
    }
}
