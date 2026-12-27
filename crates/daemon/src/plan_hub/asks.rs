//! The Plan board's backlog and issue detail asks: the copies kept per team,
//! the waiters each read answers, and the reads themselves, run as tasks of
//! their own.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::FutureExt;
use protocol::error_codes;
use protocol::{DaemonMessage, PlanIssue, PlanIssueDetail, PlanProblem};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{debug, warn};

use super::board::SessionIndex;
use super::owner::READ_STOPPED;
use super::pass::{Metered, Reader};
use crate::linear::Failure;
use crate::plan_board;
use crate::plan_board::detail::{DetailError, read_issue_detail};
use crate::server::linear::LoanRefusal;

/// How old a team's backlog copy may be for an ask to take it as fresh.
const BACKLOG_FRESH: Duration = Duration::from_secs(300);
/// The refusal when a key change aborted an ask's read.
const KEY_CHANGED: &str = "the host's Linear key changed; try again";
/// The refusal while the host's one rate-limit wait holds.
const BUSY_MESSAGE: &str = "Linear's rate limit is used up; try again later";

/// What the owner answers an ask with when it cannot read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AskRefusal {
    Problem(PlanProblem),
    KeyChanged,
}

/// What a backlog read found.
pub(super) struct BacklogData {
    pub(super) issues: Vec<PlanIssue>,
    pub(super) fetched_at: DateTime<Utc>,
}

/// Why a detail read did not produce the issue.
pub(super) enum DetailFailure {
    NotFound,
    Failed(String),
}

/// What an ask read came to.
pub(super) enum AskOutcome {
    Backlog(Result<BacklogData, String>),
    Detail(Result<Box<PlanIssueDetail>, DetailFailure>),
    Refused,
    /// Linear's rate limit holds the key.
    Limited,
    Panicked,
}

/// What one ask read hands back to the owner.
pub(super) struct AskEnd {
    pub(super) run: u64,
    pub(super) key: ReadKey,
    pub(super) generation: u64,
    pub(super) outcome: AskOutcome,
}

/// Which read an ask's task is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ReadKey {
    Backlog(String),
    Detail(String),
}

impl ReadKey {
    fn kind(&self) -> &'static str {
        match self {
            Self::Backlog(_) => "backlog",
            Self::Detail(_) => "detail",
        }
    }
}

/// One connection waiting on an ask.
struct Ask {
    connection: u64,
    request_id: Option<String>,
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
}

/// The last good backlog read of one team.
struct BacklogCopy {
    generation: u64,
    issues: Vec<PlanIssue>,
    fetched_at: DateTime<Utc>,
    read_at: Instant,
}

/// A read task the owner owns and may abort.
struct Run {
    id: u64,
    task: JoinHandle<()>,
}

/// What the owner knows when an ask arrives.
pub(super) struct AskEnv<'a> {
    pub(super) problem: Option<PlanProblem>,
    pub(super) generation: u64,
    pub(super) teams: BTreeSet<String>,
    pub(super) not_before: Option<Instant>,
    pub(super) reader: &'a Reader,
    pub(super) sessions: &'a SessionIndex,
}

/// What the owner knows when a read ends.
pub(super) struct AskCtx<'a> {
    pub(super) refusal: Option<AskRefusal>,
    pub(super) generation: u64,
    pub(super) sessions: &'a SessionIndex,
}

/// The ask state the owner holds: copies, waiter lists and running reads.
pub(super) struct Asks {
    copies: BTreeMap<String, BacklogCopy>,
    backlog_waiters: BTreeMap<String, Vec<Ask>>,
    detail_waiters: BTreeMap<String, Vec<Ask>>,
    runs: BTreeMap<ReadKey, Run>,
    next_run: u64,
    finishes_tx: mpsc::UnboundedSender<AskEnd>,
    pub(super) finishes: mpsc::UnboundedReceiver<AskEnd>,
}

impl Asks {
    pub(super) fn new() -> Self {
        let (finishes_tx, finishes) = mpsc::unbounded_channel();
        Self {
            copies: BTreeMap::new(),
            backlog_waiters: BTreeMap::new(),
            detail_waiters: BTreeMap::new(),
            runs: BTreeMap::new(),
            next_run: 0,
            finishes_tx,
            finishes,
        }
    }

    /// Forget every backlog copy, as when the host's Linear key changed.
    pub(super) fn drop_copies(&mut self) {
        self.copies.clear();
    }

    /// Abort every ask read and answer its waiters `LINEAR_REFUSED` with the
    /// refusal's message.
    pub(super) fn abort_refused(&mut self, refusal: &AskRefusal) {
        if self.runs.is_empty() && self.backlog_waiters.is_empty() && self.detail_waiters.is_empty()
        {
            return;
        }
        for (_, run) in std::mem::take(&mut self.runs) {
            run.task.abort();
        }
        let message = refusal_message(refusal);
        for (_, asks) in std::mem::take(&mut self.backlog_waiters) {
            refuse(asks, message);
        }
        for (_, asks) in std::mem::take(&mut self.detail_waiters) {
            refuse(asks, message);
        }
    }

    /// Drop `connection`'s asks from the waiter lists, as its watch guard
    /// dropping does.
    pub(super) fn closed(&mut self, connection: u64) {
        for asks in self.backlog_waiters.values_mut() {
            asks.retain(|ask| ask.connection != connection);
        }
        for asks in self.detail_waiters.values_mut() {
            asks.retain(|ask| ask.connection != connection);
        }
    }

    /// Answer a backlog ask: a fresh copy now, else join the team's read.
    pub(super) fn backlog(
        &mut self,
        connection: u64,
        raw_team: &str,
        request_id: Option<String>,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
        env: AskEnv<'_>,
    ) {
        let ask = Ask {
            connection,
            request_id,
            out_tx,
        };
        if let Some(problem) = env.problem {
            refuse_one(&ask, refusal_message(&AskRefusal::Problem(problem)));
            return;
        }
        let team = raw_team.trim().to_ascii_uppercase();
        if !env.teams.contains(&team) {
            send_error(
                &ask.out_tx,
                &format!("no repo on this host uses Linear team {team}"),
                error_codes::INVALID_REQUEST,
                ask.request_id,
            );
            return;
        }
        if let Some(copy) = self.fresh_copy(&team, env.generation) {
            let issues = with_sessions(&copy.issues, env.sessions);
            answer_backlog(&ask, &team, issues, copy.fetched_at, false);
            return;
        }
        if ask.out_tx.is_closed() {
            return;
        }
        let key = ReadKey::Backlog(team.clone());
        if self.runs.contains_key(&key) {
            self.backlog_waiters.entry(team).or_default().push(ask);
            return;
        }
        if env.not_before.is_some_and(|wait| wait > Instant::now()) {
            self.answer_limited_backlog(&ask, &team, env.generation, env.sessions);
            return;
        }
        self.backlog_waiters.entry(team).or_default().push(ask);
        self.start_read(key, env.generation, env.reader);
    }

    /// Answer a detail ask: join the identifier's read, or start one.
    pub(super) fn issue(
        &mut self,
        connection: u64,
        raw_identifier: &str,
        request_id: Option<String>,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
        env: AskEnv<'_>,
    ) {
        let ask = Ask {
            connection,
            request_id,
            out_tx,
        };
        if let Some(problem) = env.problem {
            refuse_one(&ask, refusal_message(&AskRefusal::Problem(problem)));
            return;
        }
        let identifier = raw_identifier.trim().to_ascii_uppercase();
        if !valid_identifier(&identifier) {
            send_error(
                &ask.out_tx,
                &format!("not a Linear issue identifier: {identifier}"),
                error_codes::INVALID_REQUEST,
                ask.request_id,
            );
            return;
        }
        let key = ReadKey::Detail(identifier.clone());
        if ask.out_tx.is_closed() {
            return;
        }
        if self.runs.contains_key(&key) {
            self.detail_waiters.entry(identifier).or_default().push(ask);
            return;
        }
        if env.not_before.is_some_and(|wait| wait > Instant::now()) {
            send_error(&ask.out_tx, BUSY_MESSAGE, error_codes::BUSY, ask.request_id);
            return;
        }
        self.detail_waiters.entry(identifier).or_default().push(ask);
        self.start_read(key, env.generation, env.reader);
    }

    fn fresh_copy(&self, team: &str, generation: u64) -> Option<&BacklogCopy> {
        self.copies
            .get(team)
            .filter(|copy| copy.generation == generation && copy.read_at.elapsed() <= BACKLOG_FRESH)
    }

    fn answer_limited_backlog(
        &self,
        ask: &Ask,
        team: &str,
        generation: u64,
        sessions: &SessionIndex,
    ) {
        let old = self
            .copies
            .get(team)
            .filter(|copy| copy.generation == generation);
        if let Some(copy) = old {
            let issues = with_sessions(&copy.issues, sessions);
            answer_backlog(ask, team, issues, copy.fetched_at, true);
        } else {
            send_error(
                &ask.out_tx,
                BUSY_MESSAGE,
                error_codes::BUSY,
                ask.request_id.clone(),
            );
        }
    }

    /// Answer the waiters of a read the rate limit held, as an ask made during
    /// the wait is answered.
    fn answer_limited(&self, key: &ReadKey, generation: u64, waiters: Vec<Ask>, ctx: &AskCtx<'_>) {
        for ask in waiters {
            match key {
                ReadKey::Backlog(team) => {
                    self.answer_limited_backlog(&ask, team, generation, ctx.sessions);
                }
                ReadKey::Detail(_) => {
                    send_error(&ask.out_tx, BUSY_MESSAGE, error_codes::BUSY, ask.request_id);
                }
            }
        }
    }

    fn start_read(&mut self, key: ReadKey, generation: u64, reader: &Reader) {
        if !self.prune_waiters(&key) {
            return;
        }
        self.next_run += 1;
        let id = self.next_run;
        let job = AskJob {
            run: id,
            key: key.clone(),
            generation,
        };
        let task = tokio::spawn(run_ask(reader.clone(), job, self.finishes_tx.clone()));
        self.runs.insert(key, Run { id, task });
    }

    /// Drop `key`'s waiters whose receiver closed; whether any open one stays.
    fn prune_waiters(&mut self, key: &ReadKey) -> bool {
        match key {
            ReadKey::Backlog(team) => {
                let empty = {
                    let Some(asks) = self.backlog_waiters.get_mut(team) else {
                        return false;
                    };
                    asks.retain(|ask| !ask.out_tx.is_closed());
                    asks.is_empty()
                };
                if empty {
                    self.backlog_waiters.remove(team);
                }
                !empty
            }
            ReadKey::Detail(identifier) => {
                let empty = {
                    let Some(asks) = self.detail_waiters.get_mut(identifier) else {
                        return false;
                    };
                    asks.retain(|ask| !ask.out_tx.is_closed());
                    asks.is_empty()
                };
                if empty {
                    self.detail_waiters.remove(identifier);
                }
                !empty
            }
        }
    }

    /// Take a read's result and answer its waiters once.
    pub(super) fn finish(&mut self, end: AskEnd, ctx: &AskCtx<'_>) {
        let AskEnd {
            run,
            key,
            generation,
            outcome,
        } = end;
        let Some(active) = self.runs.get(&key) else {
            return;
        };
        if active.id != run {
            return;
        }
        self.runs.remove(&key);
        let waiters = self.take_waiters(&key);
        if generation != ctx.generation || ctx.refusal.is_some() {
            refuse_refused(waiters, ctx);
            return;
        }
        self.answer_outcome(&key, generation, outcome, waiters, ctx);
    }

    fn answer_outcome(
        &mut self,
        key: &ReadKey,
        generation: u64,
        outcome: AskOutcome,
        waiters: Vec<Ask>,
        ctx: &AskCtx<'_>,
    ) {
        match outcome {
            AskOutcome::Backlog(result) => {
                self.answer_backlog(key, generation, result, waiters, ctx);
            }
            AskOutcome::Detail(result) => answer_detail(key, result, waiters, ctx),
            AskOutcome::Refused => refuse_refused(waiters, ctx),
            AskOutcome::Limited => self.answer_limited(key, generation, waiters, ctx),
            AskOutcome::Panicked => answer_panicked(waiters),
        }
    }

    fn answer_backlog(
        &mut self,
        key: &ReadKey,
        generation: u64,
        result: Result<BacklogData, String>,
        waiters: Vec<Ask>,
        ctx: &AskCtx<'_>,
    ) {
        match result {
            Ok(data) => self.settle_backlog_ok(key, generation, data, waiters, ctx),
            Err(error) => self.settle_backlog_failed(key, generation, &error, waiters, ctx),
        }
    }

    fn settle_backlog_ok(
        &mut self,
        key: &ReadKey,
        generation: u64,
        data: BacklogData,
        waiters: Vec<Ask>,
        ctx: &AskCtx<'_>,
    ) {
        let ReadKey::Backlog(team) = key else {
            return;
        };
        let issues = with_sessions(&data.issues, ctx.sessions);
        self.copies.insert(
            team.clone(),
            BacklogCopy {
                generation,
                issues: data.issues,
                fetched_at: data.fetched_at,
                read_at: Instant::now(),
            },
        );
        for ask in waiters {
            answer_backlog(&ask, team, issues.clone(), data.fetched_at, false);
        }
    }

    fn settle_backlog_failed(
        &mut self,
        key: &ReadKey,
        generation: u64,
        error: &str,
        waiters: Vec<Ask>,
        ctx: &AskCtx<'_>,
    ) {
        let ReadKey::Backlog(team) = key else {
            return;
        };
        let old = self
            .copies
            .get(team)
            .filter(|copy| copy.generation == generation)
            .map(|copy| (copy.issues.clone(), copy.fetched_at));
        for ask in waiters {
            if let Some((old_issues, fetched_at)) = &old {
                let issues = with_sessions(old_issues, ctx.sessions);
                answer_backlog(&ask, team, issues, *fetched_at, true);
            } else {
                send_error(&ask.out_tx, error, error_codes::INTERNAL, ask.request_id);
            }
        }
    }

    fn take_waiters(&mut self, key: &ReadKey) -> Vec<Ask> {
        match key {
            ReadKey::Backlog(team) => self.backlog_waiters.remove(team).unwrap_or_default(),
            ReadKey::Detail(identifier) => {
                self.detail_waiters.remove(identifier).unwrap_or_default()
            }
        }
    }
}

struct AskJob {
    run: u64,
    key: ReadKey,
    generation: u64,
}

async fn run_ask(reader: Reader, job: AskJob, finishes: mpsc::UnboundedSender<AskEnd>) {
    let AskJob {
        run,
        key,
        generation,
    } = job;
    let started = Instant::now();
    let outcome = AssertUnwindSafe(read_ask(&reader, &key, generation))
        .catch_unwind()
        .await;
    let (outcome, requests, complexity) = match outcome {
        Ok((outcome, requests, complexity)) => (outcome, requests, complexity),
        Err(_) => (AskOutcome::Panicked, 0, 0),
    };
    log_end(&key, requests, complexity, started.elapsed(), &outcome);
    let _ = finishes.send(AskEnd {
        run,
        key,
        generation,
        outcome,
    });
}

fn log_end(
    key: &ReadKey,
    requests: u32,
    complexity: u64,
    duration: Duration,
    outcome: &AskOutcome,
) {
    debug!(
        kind = key.kind(),
        requests,
        complexity,
        duration_ms = millis(duration),
        "plan board: an ask read ended"
    );
    match outcome {
        AskOutcome::Backlog(Err(error)) => {
            warn!(kind = "backlog", error = %error, "plan board: an ask read failed");
        }
        AskOutcome::Detail(Err(DetailFailure::Failed(error))) => {
            warn!(kind = "detail", error = %error, "plan board: an ask read failed");
        }
        AskOutcome::Panicked => {
            warn!(kind = key.kind(), "plan board: an ask read's task failed");
        }
        AskOutcome::Backlog(Ok(_))
        | AskOutcome::Detail(Ok(_) | Err(DetailFailure::NotFound))
        | AskOutcome::Limited
        | AskOutcome::Refused => {}
    }
}

async fn read_ask(reader: &Reader, key: &ReadKey, generation: u64) -> (AskOutcome, u32, u64) {
    match key {
        ReadKey::Backlog(team) => read_backlog(reader, team, generation).await,
        ReadKey::Detail(identifier) => read_detail(reader, identifier, generation).await,
    }
}

async fn read_backlog(reader: &Reader, team: &str, generation: u64) -> (AskOutcome, u32, u64) {
    let loan = match reader.linear.lend().await {
        Ok(loan) if loan.generation() == generation => loan,
        Err(LoanRefusal::Limited) => return (AskOutcome::Limited, 0, 0),
        Ok(_) | Err(_) => return (AskOutcome::Refused, 0, 0),
    };
    let transport = Metered {
        loan: &loan,
        reader,
    };
    let teams = [team.to_owned()];
    let (result, usage) = plan_board::read_backlog(&transport, &loan.key, &teams).await;
    let failure = result.as_ref().err().map(Failure::of);
    reader
        .linear
        .settle_loan(&loan, failure.as_ref(), &reader.events)
        .await;
    let outcome = match result {
        Ok(read) => AskOutcome::Backlog(Ok(BacklogData {
            issues: read.issues,
            fetched_at: reader.clock.now(),
        })),
        Err(err) => AskOutcome::Backlog(Err(err.to_string())),
    };
    (outcome, usage.requests, usage.complexity)
}

async fn read_detail(reader: &Reader, identifier: &str, generation: u64) -> (AskOutcome, u32, u64) {
    let loan = match reader.linear.lend().await {
        Ok(loan) if loan.generation() == generation => loan,
        Err(LoanRefusal::Limited) => return (AskOutcome::Limited, 0, 0),
        Ok(_) | Err(_) => return (AskOutcome::Refused, 0, 0),
    };
    let transport = Metered {
        loan: &loan,
        reader,
    };
    let now = reader.clock.now();
    let (result, usage) = read_issue_detail(&transport, &loan.key, identifier, now).await;
    let failure = result.as_ref().err().and_then(DetailError::failure);
    reader
        .linear
        .settle_loan(&loan, failure.as_ref(), &reader.events)
        .await;
    let outcome = match result {
        Ok(detail) => AskOutcome::Detail(Ok(Box::new(detail))),
        Err(DetailError::NotFound) => AskOutcome::Detail(Err(DetailFailure::NotFound)),
        Err(err) => AskOutcome::Detail(Err(DetailFailure::Failed(err.to_string()))),
    };
    (outcome, usage.requests, usage.complexity)
}

/// The refusal text for a problem or a key change.
pub(super) fn refusal_message(refusal: &AskRefusal) -> &'static str {
    match refusal {
        AskRefusal::KeyChanged => KEY_CHANGED,
        AskRefusal::Problem(problem) => problem_message(problem),
    }
}

fn problem_message(problem: &PlanProblem) -> &'static str {
    match problem {
        PlanProblem::Offline => "this host runs offline",
        PlanProblem::Off => "Linear is off on this host",
        PlanProblem::NoKey => "this host has no Linear API key",
        PlanProblem::KeyRejected => "Linear refused this host's API key",
        PlanProblem::NoTeams | PlanProblem::Unknown => "Linear is unavailable on this host",
    }
}

/// Whether `identifier` is a team key of letters, digits and underscores, a
/// hyphen, then digits.
fn valid_identifier(identifier: &str) -> bool {
    let Some((team, number)) = identifier.split_once('-') else {
        return false;
    };
    !team.is_empty()
        && team.chars().all(|character| {
            character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_'
        })
        && !number.is_empty()
        && number.chars().all(|character| character.is_ascii_digit())
}

fn refuse_refused(waiters: Vec<Ask>, ctx: &AskCtx<'_>) {
    let refusal = ctx.refusal.clone().unwrap_or(AskRefusal::KeyChanged);
    refuse(waiters, refusal_message(&refusal));
}

fn answer_detail(
    key: &ReadKey,
    result: Result<Box<PlanIssueDetail>, DetailFailure>,
    waiters: Vec<Ask>,
    ctx: &AskCtx<'_>,
) {
    match result {
        Ok(detail) => {
            let mut detail = *detail;
            detail.issue.session_ids = session_ids(&detail.issue.identifier, ctx.sessions);
            for ask in waiters {
                send_detail(&ask.out_tx, ask.request_id, Box::new(detail.clone()));
            }
        }
        Err(DetailFailure::NotFound) => {
            let message = format!("Linear has no issue {}", identifier_of(key));
            for ask in waiters {
                send_error(
                    &ask.out_tx,
                    &message,
                    error_codes::NOT_FOUND,
                    ask.request_id,
                );
            }
        }
        Err(DetailFailure::Failed(error)) => {
            for ask in waiters {
                send_error(&ask.out_tx, &error, error_codes::INTERNAL, ask.request_id);
            }
        }
    }
}

fn answer_panicked(waiters: Vec<Ask>) {
    for ask in waiters {
        send_error(
            &ask.out_tx,
            READ_STOPPED,
            error_codes::INTERNAL,
            ask.request_id,
        );
    }
}

fn identifier_of(key: &ReadKey) -> &str {
    match key {
        ReadKey::Detail(identifier) => identifier,
        ReadKey::Backlog(team) => team,
    }
}

fn refuse(asks: Vec<Ask>, message: &str) {
    for ask in asks {
        refuse_one(&ask, message);
    }
}

fn refuse_one(ask: &Ask, message: &str) {
    send_error(
        &ask.out_tx,
        message,
        error_codes::LINEAR_REFUSED,
        ask.request_id.clone(),
    );
}

fn send_error(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    message: &str,
    code: &str,
    request_id: Option<String>,
) {
    let _ = out_tx.send(DaemonMessage::Error {
        message: message.to_owned(),
        request_id,
        code: Some(code.to_owned()),
    });
}

fn answer_backlog(
    ask: &Ask,
    team: &str,
    issues: Vec<PlanIssue>,
    fetched_at: DateTime<Utc>,
    stale: bool,
) {
    let _ = ask.out_tx.send(DaemonMessage::PlanBacklog {
        request_id: ask.request_id.clone(),
        team_key: team.to_owned(),
        issues,
        fetched_at: Some(fetched_at),
        stale,
    });
}

fn send_detail(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    request_id: Option<String>,
    detail: Box<PlanIssueDetail>,
) {
    let _ = out_tx.send(DaemonMessage::PlanIssueDetail { request_id, detail });
}

fn session_ids(identifier: &str, sessions: &SessionIndex) -> Vec<String> {
    sessions
        .get(identifier)
        .map_or_default(|ids| ids.iter().cloned().collect())
}

fn with_sessions(issues: &[PlanIssue], sessions: &SessionIndex) -> Vec<PlanIssue> {
    issues
        .iter()
        .cloned()
        .map(|mut issue| {
            issue.session_ids = session_ids(&issue.identifier, sessions);
            issue
        })
        .collect()
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
