//! One read of the Plan board, run as a task of its own: the team list when it
//! was never fetched, the repos' teams (which may read git), then the open and
//! the done issues with the Linear hub's key on loan.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use protocol::{PlanRepo, RepoEntry};
use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;

use super::board::{BoardCopy, Stamp, teams_in_use};
use crate::linear::{Failure, LinearError, LinearReply, LinearTransport};
use crate::plan_board::{self, BoardRead, Usage};
use crate::plan_teams::PlanTeams;
use crate::server::StateEvent;
use crate::server::linear::{Clock, LinearHub, LinearLoan};
use crate::user_env::Secret;

/// How long a copy of the done issues is kept while nothing left the open
/// ones.
const DONE_MAX_AGE: Duration = Duration::from_secs(300);
/// The error of a read that could not learn the workspace's teams.
const TEAMS_UNREAD: &str = "Linear's teams could not be read";

/// What every read works with.
#[derive(Clone)]
pub(super) struct Reader {
    pub(super) linear: Arc<LinearHub>,
    pub(super) teams: Arc<PlanTeams>,
    pub(super) events: broadcast::Sender<StateEvent>,
    pub(super) clock: Clock,
    /// Where each reply's rate limit goes, ahead of the read's result.
    pub(super) waits: mpsc::UnboundedSender<RateWait>,
}

/// What the last good read under the same inputs left for the next one.
pub(super) struct Previous {
    open_identifiers: Arc<HashSet<String>>,
    done: Arc<BoardRead>,
    teams: BTreeSet<String>,
    done_at: Instant,
}

impl Previous {
    pub(super) fn of(copy: &BoardCopy) -> Self {
        Self {
            open_identifiers: Arc::clone(&copy.open_identifiers),
            done: Arc::clone(&copy.done),
            teams: copy.teams.clone(),
            done_at: copy.done_at,
        }
    }

    /// Whether the done issues need no new read beside an open read of
    /// `teams` that found `open`: they are the same teams', they are recent,
    /// and no issue left the open ones.
    fn keeps_done(&self, teams: &BTreeSet<String>, open: &HashSet<String>) -> bool {
        self.teams == *teams
            && self.done_at.elapsed() <= DONE_MAX_AGE
            && self.open_identifiers.is_subset(open)
    }
}

/// The inputs one read begins with.
pub(super) struct Job {
    pub(super) stamp: Stamp,
    pub(super) repos: Vec<RepoEntry>,
    /// Whether the team list was ever fetched with the key in use.
    pub(super) teams_read: bool,
    pub(super) previous: Option<Previous>,
}

/// How a read ended.
pub(super) enum Outcome {
    /// Both reads answered.
    Read(Box<BoardCopy>),
    /// A request failed; the error's display text.
    Failed(String),
    /// Nothing was asked: the key is not lent, or no repo has a team.
    NoBoard,
}

/// What a read hands back.
pub(super) struct PassEnd {
    /// The inputs the read used: the ones it began with, with the team keys
    /// it fetched itself.
    pub(super) stamp: Stamp,
    /// Each repo's team, in the registry's order.
    pub(super) repos: Vec<PlanRepo>,
    pub(super) outcome: Outcome,
    pub(super) cost: Cost,
}

/// What a read's requests cost together.
#[derive(Debug, Default)]
pub(super) struct Cost {
    pub(super) requests: u32,
    pub(super) complexity: u64,
}

impl Cost {
    fn add(&mut self, usage: &Usage) {
        self.requests += usage.requests;
        self.complexity += usage.complexity;
    }
}

/// When Linear's rate limit allows the next request, as one reply said. It
/// holds for the key alone, so it counts even when its read is stopped.
#[derive(Debug, Clone, Copy)]
pub(super) struct RateWait {
    /// Which key the reply limited.
    pub(super) generation: u64,
    pub(super) not_before: Instant,
}

/// The loan's transport, which sends the owner the wait each reply asks for
/// as soon as the reply arrives.
pub(super) struct Metered<'a> {
    pub(super) loan: &'a LinearLoan,
    pub(super) reader: &'a Reader,
}

impl LinearTransport for Metered<'_> {
    fn post<'a>(
        &'a self,
        key: &'a Secret,
        body: Value,
    ) -> BoxFuture<'a, Result<LinearReply, LinearError>> {
        Box::pin(async move {
            let reply = self.loan.transport.post(key, body).await?;
            self.report(&reply);
            Ok(reply)
        })
    }
}

impl Metered<'_> {
    fn report(&self, reply: &LinearReply) {
        let now_ms = u64::try_from(self.reader.clock.now().timestamp_millis()).unwrap_or(0);
        if let Some(delay) = plan_board::reply_delay(reply, now_ms) {
            // A gone owner starts no read that could wait.
            let _ = self.reader.waits.send(RateWait {
                generation: self.loan.generation(),
                not_before: Instant::now() + delay,
            });
        }
    }
}

impl Reader {
    /// Read the board of `job`.
    pub(super) async fn run(self, mut job: Job) -> PassEnd {
        if !job.teams_read {
            self.fetch_teams(&mut job).await;
        }
        let repos = self
            .teams
            .resolve(
                &job.repos,
                &job.stamp.saved,
                &job.stamp.team_keys,
                std::time::Instant::now(),
            )
            .await;
        let mut cost = Cost::default();
        let outcome = self.read(&job, &repos, &mut cost).await;
        PassEnd {
            stamp: job.stamp,
            repos,
            outcome,
            cost,
        }
    }

    /// Fetch the workspace's team list, and go on with the teams it names.
    async fn fetch_teams(&self, job: &mut Job) {
        self.linear.read_teams(&self.events).await;
        let feed = self.linear.feed();
        let feed = feed.borrow();
        job.teams_read = feed.teams_read;
        if job.stamp.team_keys != feed.team_keys {
            job.stamp.team_keys.clone_from(&feed.team_keys);
            job.previous = None;
        }
    }

    /// Borrow the key and read the issues of `repos`' teams, telling the
    /// Linear hub how it went.
    async fn read(&self, job: &Job, repos: &[PlanRepo], cost: &mut Cost) -> Outcome {
        let loan = match self.linear.lend().await {
            Ok(loan) if loan.generation() == job.stamp.generation => loan,
            // The feed tells the owner why, or that the key changed.
            Ok(_) | Err(_) => return Outcome::NoBoard,
        };
        let teams = teams_in_use(repos);
        if teams.is_empty() {
            return if job.teams_read {
                Outcome::NoBoard
            } else {
                Outcome::Failed(TEAMS_UNREAD.to_owned())
            };
        }
        let result = self.read_issues(&loan, job, &teams, cost).await;
        let failure = result.as_ref().err().map(Failure::of);
        self.linear
            .settle_loan(&loan, failure.as_ref(), &self.events)
            .await;
        match result {
            Ok(copy) => Outcome::Read(Box::new(copy)),
            Err(err) => Outcome::Failed(err.to_string()),
        }
    }

    /// Read the open issues, and the done ones unless the last copy of them
    /// still holds.
    async fn read_issues(
        &self,
        loan: &LinearLoan,
        job: &Job,
        teams: &BTreeSet<String>,
        cost: &mut Cost,
    ) -> Result<BoardCopy, LinearError> {
        let transport = Metered { loan, reader: self };
        let team_keys: Vec<String> = teams.iter().cloned().collect();
        let (open, usage) = plan_board::read_open(&transport, &loan.key, &team_keys).await;
        cost.add(&usage);
        let open = open?;
        let open_identifiers: HashSet<String> = open
            .issues
            .iter()
            .map(|issue| issue.identifier.clone())
            .collect();
        let kept = job
            .previous
            .as_ref()
            .filter(|previous| previous.keeps_done(teams, &open_identifiers));
        let (done, done_at) = if let Some(previous) = kept {
            (Arc::clone(&previous.done), previous.done_at)
        } else {
            let (done, usage) = plan_board::read_done(&transport, &loan.key, &team_keys).await;
            cost.add(&usage);
            (Arc::new(done?), Instant::now())
        };
        let (issues, projects) = plan_board::join_board(&open, &done);
        Ok(BoardCopy {
            stamp: job.stamp.clone(),
            open_identifiers: Arc::new(open_identifiers),
            done,
            teams: teams.clone(),
            done_at,
            issues,
            projects,
            fetched_at: self.clock.now(),
            read_at: Instant::now(),
        })
    }
}
