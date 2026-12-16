//! Each repo's Linear team: the key saved for it, else the team key inferred
//! from the repo's git history.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use protocol::{PlanRepo, PlanTeamSource, RepoEntry};
use tracing::warn;

use crate::dashboard::linear::issue_from_branch;
use crate::git_inspect;
use crate::linear::identifiers_in;
use crate::sync::lock;

/// How many of a repo's newest commits the inference reads.
const COMMIT_LIMIT: u32 = 300;

/// How many qualified hits a team key needs to be inferred.
const MIN_HITS: usize = 3;

/// How long an inference is reused before the repo is read again.
const CACHE_TTL: Duration = Duration::from_secs(600);

/// Each repo's Linear team key: the one saved for it, else the one inferred
/// from its last commits and local branches, cached.
pub(crate) struct PlanTeams {
    cache: Mutex<HashMap<String, Cached>>,
}

impl PlanTeams {
    pub(crate) fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Each repo's team, in `repos` order.
    pub(crate) async fn resolve(
        &self,
        repos: &[RepoEntry],
        saved: &BTreeMap<String, String>,
        team_keys: &[String],
        now: Instant,
    ) -> Vec<PlanRepo> {
        self.prune_cache(repos);
        let mut teams = Vec::with_capacity(repos.len());
        for repo in repos {
            teams.push(self.resolve_repo(repo, saved, team_keys, now).await);
        }
        teams
    }

    async fn resolve_repo(
        &self,
        repo: &RepoEntry,
        saved: &BTreeMap<String, String>,
        team_keys: &[String],
        now: Instant,
    ) -> PlanRepo {
        if let Some(key) = saved.get(&repo.id) {
            return plan_repo(&repo.id, Some(key.clone()), PlanTeamSource::Saved);
        }
        if team_keys.is_empty() || !repo.is_git {
            return plan_repo(&repo.id, None, PlanTeamSource::None);
        }
        if let Some(answer) = self.cached(&repo.id, &repo.path, team_keys, now) {
            return plan_repo(&repo.id, answer.team_key, answer.source);
        }
        let answer = infer(&repo.id, Path::new(&repo.path), team_keys, COMMIT_LIMIT).await;
        self.remember(&repo.id, &repo.path, team_keys, &answer, now);
        plan_repo(&repo.id, answer.team_key, answer.source)
    }

    fn cached(
        &self,
        repo_id: &str,
        path: &str,
        team_keys: &[String],
        now: Instant,
    ) -> Option<Answer> {
        let cache = lock(&self.cache);
        let entry = cache.get(repo_id)?;
        if entry.path != path || entry.team_keys.as_slice() != team_keys {
            return None;
        }
        if now.saturating_duration_since(entry.inferred_at) >= CACHE_TTL {
            return None;
        }
        Some(Answer {
            team_key: entry.team_key.clone(),
            source: entry.source.clone(),
        })
    }

    fn remember(
        &self,
        repo_id: &str,
        path: &str,
        team_keys: &[String],
        answer: &Answer,
        now: Instant,
    ) {
        let mut cache = lock(&self.cache);
        cache.insert(
            repo_id.to_owned(),
            Cached {
                path: path.to_owned(),
                team_keys: team_keys.to_vec(),
                team_key: answer.team_key.clone(),
                source: answer.source.clone(),
                inferred_at: now,
            },
        );
    }

    /// Answer `team_key` for `repo` from now on, as if its history had just
    /// been read, so a test changes an inference without git.
    #[cfg(test)]
    pub(crate) fn assume(&self, repo: &RepoEntry, team_keys: &[String], team_key: Option<&str>) {
        let answer = team_key.map_or_else(Answer::none, |key| Answer {
            team_key: Some(key.to_owned()),
            source: PlanTeamSource::Inferred,
        });
        self.remember(&repo.id, &repo.path, team_keys, &answer, Instant::now());
    }

    fn prune_cache(&self, repos: &[RepoEntry]) {
        let mut cache = lock(&self.cache);
        cache.retain(|id, _| repos.iter().any(|repo| repo.id == *id));
    }
}

/// The answer for one repo: its team key, or `None` with
/// [`PlanTeamSource::None`].
#[derive(Clone)]
struct Answer {
    team_key: Option<String>,
    source: PlanTeamSource,
}

impl Answer {
    fn none() -> Self {
        Self {
            team_key: None,
            source: PlanTeamSource::None,
        }
    }
}

/// One cached inference.
struct Cached {
    path: String,
    team_keys: Vec<String>,
    team_key: Option<String>,
    source: PlanTeamSource,
    inferred_at: Instant,
}

fn plan_repo(repo_id: &str, team_key: Option<String>, source: PlanTeamSource) -> PlanRepo {
    PlanRepo {
        repo_id: repo_id.to_owned(),
        team_key,
        source,
    }
}

/// Infer the team of the repo at `path`: the error of a git read is logged
/// once at warn with `repo_id` and the read as no team.
async fn infer(repo_id: &str, path: &Path, team_keys: &[String], commit_limit: u32) -> Answer {
    let evidence = read_evidence(path, commit_limit).await;
    let (messages, branches) = match evidence {
        Ok(evidence) => evidence,
        Err(err) => {
            warn!(
                repo_id = %repo_id,
                error = %format!("{err:#}"),
                "could not read a repo's git history to infer its Linear team"
            );
            return Answer::none();
        }
    };
    infer_from_evidence(&messages, &branches, team_keys)
}

async fn read_evidence(
    path: &Path,
    commit_limit: u32,
) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    let messages = git_inspect::commit_messages(path, commit_limit).await?;
    let stdout = git_inspect::run_git_read(
        path,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
    )
    .await?;
    let branches = stdout
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(String::from)
        .collect();
    Ok((messages, branches))
}

fn infer_from_evidence(messages: &[String], branches: &[String], team_keys: &[String]) -> Answer {
    let mut hits: BTreeMap<&str, usize> = team_keys.iter().map(|key| (key.as_str(), 0)).collect();
    for message in messages {
        count_message(message, team_keys, &mut hits);
    }
    for branch in branches {
        count_branch(branch, &mut hits);
    }
    match best_team(&hits) {
        Some(key) => Answer {
            team_key: Some(key),
            source: PlanTeamSource::Inferred,
        },
        None => Answer::none(),
    }
}

/// Count one hit per distinct identifier of a known team in `message`.
fn count_message(message: &str, team_keys: &[String], hits: &mut BTreeMap<&str, usize>) {
    for identifier in identifiers_in(message, team_keys) {
        count_key(&identifier, hits);
    }
}

/// Count one hit for the team of the issue `branch` names.
fn count_branch(branch: &str, hits: &mut BTreeMap<&str, usize>) {
    if let Some(issue) = issue_from_branch(branch) {
        count_key(&issue, hits);
    }
}

fn count_key(identifier: &str, hits: &mut BTreeMap<&str, usize>) {
    let Some((key, _)) = identifier.split_once('-') else {
        return;
    };
    let Some(count) = hits.get_mut(key) else {
        return;
    };
    *count += 1;
}

/// The one team key with the most hits, when it has at least [`MIN_HITS`] and
/// no tie.
fn best_team(hits: &BTreeMap<&str, usize>) -> Option<String> {
    let max = hits.values().copied().max().unwrap_or(0);
    if max < MIN_HITS {
        return None;
    }
    let mut winners = hits.iter().filter(|(_, count)| **count == max);
    let (key, _) = winners.next()?;
    if winners.next().is_some() {
        return None;
    }
    Some((*key).to_owned())
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use protocol::{AppearanceOverrides, PlanRepo, PlanTeamSource, RepoEntry};

    use super::{PlanTeams, infer};
    use crate::file_fetch::test_support::TestDir;
    use crate::git_inspect::test_support::{git, init_repo};

    fn repo(id: &str, path: &Path) -> RepoEntry {
        RepoEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            path: path.to_string_lossy().into_owned(),
            default_branch: None,
            default_use_worktree: true,
            is_git: true,
            appearance: AppearanceOverrides::default(),
            last_agent: None,
            last_spawn_config: None,
        }
    }

    fn keys() -> Vec<String> {
        vec!["RT".to_owned(), "CITY".to_owned()]
    }

    fn saved(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(repo, key)| ((*repo).to_owned(), (*key).to_owned()))
            .collect()
    }

    async fn commit(repo: &Path, index: usize, message: &str) {
        let name = format!("f{index}.txt");
        std::fs::write(repo.join(&name), message).expect("write the commit's file");
        git(repo, &["add", "--", &name]).await;
        git(repo, &["commit", "-m", message]).await;
    }

    async fn commits(repo: &Path, messages: &[&str]) {
        for (index, message) in messages.iter().enumerate() {
            commit(repo, index, message).await;
        }
    }

    fn one(out: &[PlanRepo]) -> (&PlanRepo, Option<&str>, PlanTeamSource) {
        let first = out.first().expect("one repo resolved");
        (first, first.team_key.as_deref(), first.source.clone())
    }

    #[tokio::test]
    async fn a_saved_team_wins_over_history() {
        let dir = init_repo("plan-teams-saved").await;
        commits(dir.path(), &["RT-1", "RT-2", "RT-3", "RT-4", "RT-5"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &saved(&[("r1", "CITY")]),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("CITY"));
        assert_eq!(source, PlanTeamSource::Saved);
    }

    #[tokio::test]
    async fn a_saved_team_outside_the_hosts_teams_is_kept() {
        let dir = init_repo("plan-teams-saved-other").await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &saved(&[("r1", "OTHER")]),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("OTHER"));
        assert_eq!(source, PlanTeamSource::Saved);
    }

    #[tokio::test]
    async fn three_commits_each_naming_an_issue_infer_the_team() {
        let dir = init_repo("plan-teams-three").await;
        commits(dir.path(), &["RT-1 first", "RT-1 second", "RT-1 third"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn two_commits_naming_a_team_are_too_few() {
        let dir = init_repo("plan-teams-two").await;
        commits(dir.path(), &["RT-1", "RT-2"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, None);
        assert_eq!(source, PlanTeamSource::None);
    }

    #[tokio::test]
    async fn one_commit_naming_three_distinct_issues_infers_the_team() {
        let dir = init_repo("plan-teams-distinct").await;
        commits(dir.path(), &["RT-1 RT-2 RT-3"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn a_repeated_identifier_counts_once() {
        let dir = init_repo("plan-teams-repeated").await;
        commits(dir.path(), &["RT-1 RT-1 RT-1 RT-1"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, None);
        assert_eq!(source, PlanTeamSource::None);
    }

    #[tokio::test]
    async fn a_branch_naming_an_issue_counts_its_team() {
        let dir = init_repo("plan-teams-branch").await;
        commits(dir.path(), &["RT-1", "RT-2"]).await;
        git(dir.path(), &["branch", "rt-9-fix"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn the_team_with_the_most_hits_wins() {
        let dir = init_repo("plan-teams-most").await;
        commits(
            dir.path(),
            &["RT-1 RT-2 RT-3 CITY-1 CITY-2", "CITY-3 CITY-4"],
        )
        .await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("CITY"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn a_tie_between_teams_infers_none() {
        let dir = init_repo("plan-teams-tie").await;
        commits(dir.path(), &["RT-1 RT-2 RT-3 CITY-1 CITY-2 CITY-3"]).await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, None);
        assert_eq!(source, PlanTeamSource::None);
    }

    #[tokio::test]
    async fn identifiers_outside_the_hosts_teams_do_not_count() {
        let dir = init_repo("plan-teams-utf").await;
        commits(
            dir.path(),
            &[
                "UTF-8 ABC-1",
                "UTF-8 ABC-2",
                "UTF-8 ABC-3",
                "UTF-8 ABC-4",
                "UTF-8 ABC-5",
            ],
        )
        .await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, None);
        assert_eq!(source, PlanTeamSource::None);
    }

    #[tokio::test]
    async fn a_linear_url_naming_another_team_does_not_count() {
        let dir = init_repo("plan-teams-url").await;
        commits(
            dir.path(),
            &[
                "see https://linear.app/x/issue/ABC-1",
                "see https://linear.app/x/issue/ABC-2",
                "see https://linear.app/x/issue/ABC-3",
            ],
        )
        .await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, None);
        assert_eq!(source, PlanTeamSource::None);
    }

    #[tokio::test]
    async fn an_issue_on_a_later_line_of_a_message_counts() {
        let dir = init_repo("plan-teams-line").await;
        commits(
            dir.path(),
            &[
                "subject\n\nRT-1 on line three",
                "subject\n\nRT-2 on line three",
                "subject\n\nRT-3 on line three",
            ],
        )
        .await;
        let teams = PlanTeams::new();

        let out = teams
            .resolve(
                &[repo("r1", dir.path())],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        let (_, key, source) = one(&out);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn commits_older_than_the_limit_do_not_count() {
        let dir = init_repo("plan-teams-limit").await;
        commits(
            dir.path(),
            &["RT-1", "RT-2", "RT-3", "chore one", "chore two"],
        )
        .await;

        let answer = infer("r1", dir.path(), &keys(), 2).await;

        assert_eq!(answer.team_key, None);
        assert_eq!(answer.source, PlanTeamSource::None);
    }

    #[tokio::test]
    async fn no_team_keys_reads_none_and_caches_nothing() {
        let dir = init_repo("plan-teams-no-keys").await;
        commits(dir.path(), &["RT-1", "RT-2", "RT-3"]).await;
        let teams = PlanTeams::new();
        let repos = [repo("r1", dir.path())];
        let now = Instant::now();

        let before = teams.resolve(&repos, &BTreeMap::new(), &[], now).await;

        let (_, key, source) = one(&before);
        assert_eq!(key, None);
        assert_eq!(source, PlanTeamSource::None);

        let after = teams.resolve(&repos, &BTreeMap::new(), &keys(), now).await;

        let (_, key, source) = one(&after);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn a_non_git_unborn_or_missing_repo_reads_none() {
        let not_git = init_repo("plan-teams-not-git").await;
        commits(not_git.path(), &["RT-1", "RT-2", "RT-3"]).await;
        let mut plain = repo("plain", not_git.path());
        plain.is_git = false;

        let unborn = init_repo("plan-teams-unborn").await;
        let missing = TestDir::new("plan-teams-missing");
        let gone = missing.path().join("removed");

        let teams = PlanTeams::new();
        let out = teams
            .resolve(
                &[plain, repo("unborn", unborn.path()), repo("gone", &gone)],
                &BTreeMap::new(),
                &keys(),
                Instant::now(),
            )
            .await;

        assert_eq!(out.len(), 3);
        for plan_repo in &out {
            assert_eq!(plan_repo.team_key, None, "{plan_repo:?}");
            assert_eq!(plan_repo.source, PlanTeamSource::None, "{plan_repo:?}");
        }
    }

    #[tokio::test]
    async fn an_inference_is_reused_for_ten_minutes() {
        let dir = init_repo("plan-teams-cache").await;
        commits(dir.path(), &["RT-1", "RT-2"]).await;
        let teams = PlanTeams::new();
        let repos = [repo("r1", dir.path())];
        let start = Instant::now();

        let first = teams
            .resolve(&repos, &BTreeMap::new(), &keys(), start)
            .await;
        let (_, key, _) = one(&first);
        assert_eq!(key, None);

        commit(dir.path(), 9, "RT-3").await;

        let cached = teams
            .resolve(
                &repos,
                &BTreeMap::new(),
                &keys(),
                start + Duration::from_secs(300),
            )
            .await;
        let (_, key, _) = one(&cached);
        assert_eq!(key, None, "inside ten minutes the cached answer holds");

        let fresh = teams
            .resolve(
                &repos,
                &BTreeMap::new(),
                &keys(),
                start + Duration::from_secs(601),
            )
            .await;
        let (_, key, source) = one(&fresh);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }

    #[tokio::test]
    async fn a_changed_team_list_is_inferred_again() {
        let dir = init_repo("plan-teams-keys").await;
        commits(dir.path(), &["RT-1", "RT-2", "RT-3"]).await;
        let teams = PlanTeams::new();
        let repos = [repo("r1", dir.path())];
        let now = Instant::now();

        let before = teams
            .resolve(&repos, &BTreeMap::new(), &["CITY".to_owned()], now)
            .await;
        let (_, key, _) = one(&before);
        assert_eq!(key, None);

        let after = teams.resolve(&repos, &BTreeMap::new(), &keys(), now).await;
        let (_, key, source) = one(&after);
        assert_eq!(key, Some("RT"));
        assert_eq!(source, PlanTeamSource::Inferred);
    }
}
