//! The gate model the Gates rail item and panel read: This PC's gate state
//! as the daemon pushes it ([`protocol::GateState`]), turned into the badge
//! count, the per-pool rows, the queue and waiting lists in age order, and
//! the short command and folder labels a row shows.

pub(crate) mod builders;

use std::collections::VecDeque;

use chrono::{DateTime, Utc};
use protocol::{
    GateClaim, GateCommandSummary, GateExpected, GateHistoryRun, GatePool, GateQueueTicket,
    GateRunState, GateSlot, GateSlotKind, GateSlotState, GateState, GateWaiting,
};

/// One row of the Gates panel's pool list, in [`rows`]'s order.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "a handful of rows built per draw, nearly all of them slots, so boxing buys nothing"
)]
pub(crate) enum GateRow {
    /// A pool's header line, such as `HEAVY · 2 of 3 busy`.
    PoolHeader { kind: GateSlotKind, text: String },
    /// One slot of the pool the last header names.
    Slot {
        kind: GateSlotKind,
        index: u32,
        state: GateSlotState,
        /// The live claim's command.
        command: Option<String>,
        /// The live claim's working folder.
        cwd: Option<String>,
        /// When the live claim took the slot.
        started: Option<DateTime<Utc>>,
        /// The live claim's process id.
        pid: Option<u32>,
        /// The last non-blank line of the holding gate's log.
        last_line: Option<String>,
        /// The process id of a claim that is not live.
        stale_pid: Option<u32>,
        /// Past the pool's count, shown only because it has a claim.
        extra: bool,
        /// The live claim's log file.
        log: Option<String>,
        /// The live claim's ceiling, in seconds.
        timeout_seconds: Option<f64>,
        /// How many processes the slot's gate runs.
        processes: u32,
        /// The live claim's command as the history's summary keys it.
        command_key: Option<String>,
        /// The repo the live claim's folder belongs to.
        repo: Option<String>,
        /// The reason the live claim's run was given.
        reason: Option<String>,
        /// What the gate expects of the live claim's run.
        expected: Option<GateExpected>,
    },
}

/// The fewest slots a pool's count stepper sets.
pub(crate) const MIN_COUNT: u32 = 1;
/// The most slots a pool's count stepper sets.
pub(crate) const MAX_COUNT: u32 = 64;
/// A time younger than this, in seconds, reads in seconds.
const SECONDS_SHOWN_BELOW: i64 = 60;

/// Whether `slot` counts as taken: busy, or held with no live claim.
fn taken(slot: &GateSlot) -> bool {
    matches!(slot.state, GateSlotState::Busy | GateSlotState::Held)
}

/// How many of `slots` are busy or held.
#[must_use]
pub(crate) fn taken_count<'a>(slots: impl IntoIterator<Item = &'a GateSlot>) -> u32 {
    let count = slots.into_iter().filter(|slot| taken(slot)).count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The rail badge's count: the busy and held slots of every local pool,
/// leaving out the remote and builder pools.
#[must_use]
pub(crate) fn busy_count(state: &GateState) -> u32 {
    taken_count(state.pools.iter().flat_map(|pool| &pool.slots))
}

/// Where a pool kind sorts: heavy, then light, then a kind this build does
/// not know.
fn kind_rank(kind: GateSlotKind) -> u8 {
    match kind {
        GateSlotKind::Heavy => 0,
        GateSlotKind::Light => 1,
        GateSlotKind::Unknown => 2,
    }
}

/// A pool kind's name in a slot's name and a selector, lower-case.
#[must_use]
pub(crate) fn kind_name(kind: GateSlotKind) -> &'static str {
    match kind {
        GateSlotKind::Heavy => "heavy",
        GateSlotKind::Light => "light",
        GateSlotKind::Unknown => "unknown",
    }
}

/// A pool kind's name in a header, upper-case.
#[must_use]
pub(crate) fn kind_title(kind: GateSlotKind) -> &'static str {
    match kind {
        GateSlotKind::Heavy => "HEAVY",
        GateSlotKind::Light => "LIGHT",
        GateSlotKind::Unknown => "UNKNOWN",
    }
}

/// `pool`'s header text: `"<KIND> · <busy> of <count> busy"`, busy counting
/// its busy and held slots.
fn header_text(pool: &GatePool) -> String {
    format!(
        "{} · {} of {} busy",
        kind_title(pool.kind),
        taken_count(&pool.slots),
        pool.count
    )
}

/// The local pools' rows: per pool, heavy first, then light, then any kind
/// this build does not know, a header and then its slots by index, the
/// extra slots past the count last.
#[must_use]
pub(crate) fn rows(state: &GateState) -> Vec<GateRow> {
    let mut rows = Vec::new();
    for pool in local_pools(state) {
        rows.push(GateRow::PoolHeader {
            kind: pool.kind,
            text: header_text(pool),
        });
        rows.extend(slot_rows(pool.kind, &pool.slots));
    }
    rows
}

/// The local pools, heavy first, then light, then any kind this build does
/// not know.
#[must_use]
pub(crate) fn local_pools(state: &GateState) -> Vec<&GatePool> {
    let mut pools: Vec<&GatePool> = state.pools.iter().collect();
    pools.sort_by_key(|pool| kind_rank(pool.kind));
    pools
}

/// `slots` as rows of a pool of `kind`, by index with the extra slots past
/// the count last. A remote or builder pool's rows take
/// [`GateSlotKind::Unknown`], since they have no local kind.
#[must_use]
pub(crate) fn slot_rows(kind: GateSlotKind, slots: &[GateSlot]) -> Vec<GateRow> {
    let mut slots: Vec<&GateSlot> = slots.iter().collect();
    slots.sort_by_key(|slot| (slot.extra.unwrap_or(false), slot.index));
    slots
        .into_iter()
        .map(|slot| {
            let claim = slot.claim.as_ref();
            GateRow::Slot {
                kind,
                index: slot.index,
                state: slot.state,
                command: claim.and_then(|claim| claim.command.clone()),
                cwd: claim.and_then(|claim| claim.cwd.clone()),
                started: claim.and_then(|claim| claim.started),
                pid: claim.and_then(|claim| claim.pid),
                last_line: slot.last_line.clone(),
                stale_pid: slot.stale.as_ref().and_then(|stale| stale.pid),
                extra: slot.extra.unwrap_or(false),
                log: claim.and_then(|claim| claim.log.clone()),
                timeout_seconds: claim.and_then(|claim| claim.timeout_seconds),
                processes: slot.processes,
                command_key: claim.and_then(|claim| claim.command_key.clone()),
                repo: claim.and_then(|claim| claim.repo.clone()),
                reason: claim.and_then(|claim| claim.reason.clone()),
                expected: claim.and_then(|claim| claim.expected.clone()),
            }
        })
        .collect()
}

/// The next count a stepper press sets from `count`, one up or down;
/// `None` past [`MIN_COUNT`] to [`MAX_COUNT`].
#[must_use]
pub(crate) fn stepped(count: u32, up: bool) -> Option<u32> {
    let next = if up {
        count.checked_add(1)?
    } else {
        count.checked_sub(1)?
    };
    (MIN_COUNT..=MAX_COUNT).contains(&next).then_some(next)
}

/// The critical block's note: who holds the critical gate and how many
/// wait for it; `None` when nothing holds or waits.
#[must_use]
pub(crate) fn critical_note(state: &GateState) -> Option<String> {
    let critical = state.critical.as_ref()?;
    // The daemon sends the critical row even when its slot is free.
    let holder = critical
        .holder
        .as_ref()
        .filter(|slot| taken(slot))
        .map(holder_text);
    // A holder with no claim is one of the waiting gates itself.
    let unclaimed = critical.holder.as_ref().is_some_and(unclaimed_hold);
    let waiting = critical
        .waiting
        .len()
        .saturating_sub(usize::from(unclaimed));
    match (holder, waiting) {
        (None, 0) => None,
        (None, n) => Some(format!("{n} waiting")),
        (Some(holder), 0) => Some(holder),
        (Some(holder), n) => Some(format!("{holder} · {n} waiting")),
    }
}

/// Whether `slot` is held by a gate that has no claim on it yet.
fn unclaimed_hold(slot: &GateSlot) -> bool {
    slot.state == GateSlotState::Held && slot.claim.is_none()
}

/// What the taken critical row `slot` says about its holder. A held row with
/// no claim is a critical gate still waiting for the slots' holders.
fn holder_text(slot: &GateSlot) -> String {
    if unclaimed_hold(slot) {
        return "waiting for the other slots to empty".to_owned();
    }
    let command = slot
        .claim
        .as_ref()
        .and_then(|claim| claim.command.as_deref())
        .map_or_else(
            || "a gate with no claim".to_owned(),
            protocol::short_command,
        );
    format!("held by {command}")
}

/// The footer strip's text: `Gates <taken>/<total>` over the local pools.
#[must_use]
pub(crate) fn strip_text(state: &GateState) -> String {
    let total: u32 = state.pools.iter().map(|pool| pool.count).sum();
    format!("Gates {}/{total}", busy_count(state))
}

/// A busy row's tooltip: the full command and folder, then the log, the
/// ceiling and the process count, each line only when known.
#[must_use]
pub(crate) fn slot_tooltip(
    command: Option<&str>,
    cwd: Option<&str>,
    log: Option<&str>,
    timeout_seconds: Option<f64>,
    processes: u32,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.extend(command.map(str::to_owned));
    lines.extend(cwd.map(str::to_owned));
    lines.extend(log.map(|log| format!("Log: {log}")));
    lines.extend(timeout_seconds.map(|secs| format!("Ceiling: {secs:.0} s")));
    lines.push(format!("Processes: {processes}"));
    lines.join("\n")
}

/// Whether some time the panel shows, a claim's hold, a gate's wait or a
/// builder's reservation, still reads in seconds at `now`.
#[must_use]
pub(crate) fn fresh(state: &GateState, now: DateTime<Utc>) -> bool {
    let young = |time: Option<DateTime<Utc>>| {
        time.is_some_and(|time| (now - time).num_seconds() < SECONDS_SHOWN_BELOW)
    };
    let slots = state
        .pools
        .iter()
        .flat_map(|pool| &pool.slots)
        .chain(state.remote.iter().flat_map(|remote| &remote.slots))
        .chain(state.builders.iter().flat_map(|builder| &builder.slots));
    let waits = state
        .pools
        .iter()
        .flat_map(|pool| &pool.waiting)
        .chain(state.critical.iter().flat_map(|critical| &critical.waiting));
    slots
        .filter_map(|slot| slot.claim.as_ref())
        .any(|claim| young(claim.started))
        || waits.into_iter().any(|gate| young(gate.since))
        || state.queue.iter().any(|ticket| young(ticket.arrived))
        || builders::hold_times(state).any(young)
}

/// `n` as an English ordinal: `1st`, `2nd`, `3rd`, `4th`, `11th`, `21st`.
#[must_use]
pub(crate) fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// The key that sorts `time` oldest first, an unknown time last.
fn oldest_first(time: Option<DateTime<Utc>>) -> (bool, Option<DateTime<Utc>>) {
    (time.is_none(), time)
}

/// The queue tickets, oldest arrival first; a ticket with no arrival time
/// sorts last.
#[must_use]
pub(crate) fn queue(state: &GateState) -> Vec<&GateQueueTicket> {
    let mut tickets: Vec<&GateQueueTicket> = state.queue.iter().collect();
    tickets.sort_by_key(|ticket| oldest_first(ticket.arrived));
    tickets
}

/// The gates waiting for a slot of `pool`, oldest first; one with no start
/// time sorts last.
#[must_use]
pub(crate) fn pool_waiting(pool: &GatePool) -> Vec<&GateWaiting> {
    let mut waiting: Vec<&GateWaiting> = pool.waiting.iter().collect();
    waiting.sort_by_key(|gate| oldest_first(gate.since));
    waiting
}

/// A folder as a row shows it: its last two components joined by `/`; a
/// one-component path is itself.
#[must_use]
pub(crate) fn folder_label(path: &str) -> String {
    let parts: Vec<&str> = path
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    let from = parts.len().saturating_sub(2);
    parts[from..].join("/")
}

/// How far back the Recent runs block reaches for a finished run.
const RECENT_WINDOW: chrono::TimeDelta = chrono::TimeDelta::hours(2);
/// The most rows the Recent runs block shows.
const RECENT_MAX: usize = 5;
/// The most rows the Last 7 days block shows.
const WEEK_MAX: usize = 4;

/// How a recent run ended, as its row's glyph and word show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunResult {
    Ok,
    Running,
    Failed,
    /// Failed with status 124, the gate's timeout.
    TimedOut,
    Abandoned,
    /// A parent, covered, unrecorded or unknown run.
    Other,
}

impl RunResult {
    /// The row's leading glyph.
    #[must_use]
    pub(crate) fn glyph(self) -> &'static str {
        match self {
            Self::Ok => "✓",
            Self::Running => "◉",
            Self::Failed => "✕",
            Self::TimedOut => "⏱",
            Self::Abandoned => "⏸",
            Self::Other => "·",
        }
    }

    /// The word a bad row's second line carries.
    #[must_use]
    pub(crate) fn word(self) -> Option<&'static str> {
        match self {
            Self::Failed => Some("failed"),
            Self::TimedOut => Some("timed out"),
            Self::Abandoned => Some("abandoned"),
            Self::Ok | Self::Running | Self::Other => None,
        }
    }

    /// Whether the row is washed and barred in the danger colour.
    #[must_use]
    pub(crate) fn bad(self) -> bool {
        self.word().is_some()
    }
}

/// `run`'s result: its state, with a failure at status 124 timed out.
#[must_use]
pub(crate) fn run_result(run: &GateHistoryRun) -> RunResult {
    match run.state {
        GateRunState::Ok => RunResult::Ok,
        GateRunState::Running => RunResult::Running,
        GateRunState::Failed if run.status == Some(124) => RunResult::TimedOut,
        GateRunState::Failed => RunResult::Failed,
        GateRunState::Abandoned => RunResult::Abandoned,
        GateRunState::Unrecorded
        | GateRunState::Parent
        | GateRunState::Covered
        | GateRunState::Unknown => RunResult::Other,
    }
}

/// Whether `run` is still going: its gate is live or its state says so.
fn run_running(run: &GateHistoryRun) -> bool {
    run.running || run.state == GateRunState::Running
}

/// When `run` ended: its start plus its held time, else its start, else
/// when it queued.
#[must_use]
pub(crate) fn run_end(run: &GateHistoryRun) -> Option<DateTime<Utc>> {
    match (run.started, run.held_seconds) {
        (Some(started), Some(held)) => {
            Some(started + chrono::TimeDelta::milliseconds(rounded(held.max(0.0) * 1000.0)))
        }
        (Some(started), None) => Some(started),
        (None, _) => run.queued,
    }
}

/// `value` rounded to a whole number, saturating at the bounds of `i64`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a time in seconds or milliseconds is far inside i64; `as` saturates past it"
)]
fn rounded(value: f64) -> i64 {
    value.round() as i64
}

/// The runs the Recent runs block shows: `open` and `runs` merged by pid
/// and process start, the open entry winning; covered runs left out, as
/// their parent's row shows the work; a run kept while running or when it
/// ended within two hours of `now`; running runs first, then newest end
/// first; at most five.
#[must_use]
pub(crate) fn recent_runs<'a>(
    runs: &'a [GateHistoryRun],
    open: &'a [GateHistoryRun],
    now: DateTime<Utc>,
) -> Vec<&'a GateHistoryRun> {
    let key = |run: &GateHistoryRun| (run.pid, run.process_start);
    let mut merged: Vec<&GateHistoryRun> = open.iter().collect();
    merged.extend(
        runs.iter()
            .filter(|run| !open.iter().any(|live| key(live) == key(run))),
    );
    merged.retain(|run| {
        run.state != GateRunState::Covered
            && (run_running(run) || run_end(run).is_some_and(|end| now - end <= RECENT_WINDOW))
    });
    merged.sort_by_key(|run| std::cmp::Reverse((run_running(run), run_end(run))));
    merged.truncate(RECENT_MAX);
    merged
}

/// A held time as a row shows it: `42s`, `1m 48s`, `1h 03m`; empty when
/// unknown.
#[must_use]
pub(crate) fn held_text(seconds: Option<f64>) -> String {
    let Some(seconds) = seconds else {
        return String::new();
    };
    let seconds = rounded(seconds.max(0.0));
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m {:02}s", seconds % 60);
    }
    format!("{}h {:02}m", minutes / 60, minutes % 60)
}

/// A recent run's second line before its tag and age: the repo (the
/// folder's label with none), `· {kind} #{slot + 1}` (the kind alone with
/// no slot), on a bad row `· {word}` and ` · exit {status}`, then why it ran
/// here ([`builders::routing_text`]).
#[must_use]
pub(crate) fn run_detail(run: &GateHistoryRun) -> String {
    let repo = run
        .repo
        .clone()
        .or_else(|| run.cwd.as_deref().map(folder_label))
        .unwrap_or_default();
    let slot = match run.slot {
        Some(slot) => format!("{} #{}", run.kind, u64::from(slot) + 1),
        None => run.kind.clone(),
    };
    let mut detail = format!("{repo} · {slot}");
    if let Some(word) = run_result(run).word() {
        detail.push_str(" · ");
        detail.push_str(word);
        if let Some(status) = run.status {
            detail.push_str(" · exit ");
            detail.push_str(&status.to_string());
        }
    }
    if let Some(routing) = builders::routing_text(run) {
        detail.push_str(" · ");
        detail.push_str(&routing);
    }
    detail
}

/// A Last 7 days row's run count: `1 run`, else `{count} runs`.
#[must_use]
pub(crate) fn runs_text(count: u32) -> String {
    if count == 1 {
        "1 run".to_owned()
    } else {
        format!("{count} runs")
    }
}

/// The rows the Last 7 days block shows: the first four, in wire order.
#[must_use]
pub(crate) fn week_rows(summary: &[GateCommandSummary]) -> &[GateCommandSummary] {
    &summary[..summary.len().min(WEEK_MAX)]
}

/// The usual time of a live gate, in seconds: the `p50_seconds` of the
/// summary row whose command, repo and remote flag are the gate's
/// `command_key`, `repo` and `remote`; `None` with no key or no such row.
#[must_use]
pub(crate) fn usual(
    summary: &[GateCommandSummary],
    command_key: Option<&str>,
    repo: Option<&str>,
    remote: bool,
) -> Option<f64> {
    let key = command_key?;
    summary
        .iter()
        .find(|row| row.command == key && row.repo.as_deref() == repo && row.remote == remote)
        .map(|row| row.p50_seconds)
}

/// What the gate expects of the waiting gate `pid`, as its queue ticket
/// says it; `None` with no ticket.
#[must_use]
pub(crate) fn ticket_expected(state: &GateState, pid: u32) -> Option<&GateExpected> {
    state
        .queue
        .iter()
        .find(|ticket| ticket.pid == pid)
        .and_then(|ticket| ticket.expected.as_ref())
}

/// A usual time as a row shows it after its held time or age: ` / 4m`,
/// read as [`crate::needs_you::waited`] reads a wait.
#[must_use]
pub(crate) fn usual_text(seconds: f64) -> String {
    format!(" / {}", duration_text(seconds))
}

/// An expected length of `seconds`, read as [`crate::needs_you::waited`]
/// reads a wait.
fn duration_text(seconds: f64) -> String {
    let since = DateTime::<Utc>::UNIX_EPOCH;
    let now = since + chrono::TimeDelta::milliseconds(rounded(seconds.clamp(0.0, 1e9) * 1000.0));
    crate::needs_you::waited(now, since)
}

/// Whether a held time or age of `seconds` is over the `usual`.
#[must_use]
pub(crate) fn over_usual(seconds: i64, usual: Option<f64>) -> bool {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a held time in seconds is far inside f64's exact range"
    )]
    let seconds = seconds as f64;
    usual.is_some_and(|usual| seconds > usual)
}

/// How long the footer keeps a failed run's tail after it ended.
const TAIL_WINDOW: chrono::TimeDelta = chrono::TimeDelta::minutes(10);

/// The footer pill's tail for a run that failed lately.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FailureTail {
    /// `✕`, or `⏱` for a timeout.
    pub(crate) glyph: &'static str,
    /// `failed`, or `timed out` for a timeout.
    pub(crate) word: &'static str,
    /// The run's repo, else its folder's label; `None` with neither.
    pub(crate) repo: Option<String>,
    /// When the run ended, by [`run_end`].
    pub(crate) end: DateTime<Utc>,
}

impl FailureTail {
    /// The tail's text after the pill's count:
    /// ` · ✕ failed · {repo} · {ago} ago`, the repo part left out when
    /// unknown.
    #[must_use]
    pub(crate) fn text(&self, now: DateTime<Utc>) -> String {
        let mut text = format!(" · {} {}", self.glyph, self.word);
        if let Some(repo) = &self.repo {
            text.push_str(" · ");
            text.push_str(repo);
        }
        text.push_str(" · ");
        text.push_str(&crate::needs_you::waited(now, self.end));
        text.push_str(" ago");
        text
    }
}

/// The footer's failure tail: the newest failed run of `runs` by its end,
/// when it ended within ten minutes of `now`; a failure at status 124 is a
/// timeout. `None` when the newest failure is older or there is none.
#[must_use]
pub(crate) fn failure_tail(runs: &[GateHistoryRun], now: DateTime<Utc>) -> Option<FailureTail> {
    let (run, end) = runs
        .iter()
        .filter(|run| run.state == GateRunState::Failed)
        .filter_map(|run| run_end(run).map(|end| (run, end)))
        .max_by_key(|(_, end)| *end)?;
    if now - end > TAIL_WINDOW {
        return None;
    }
    let result = run_result(run);
    Some(FailureTail {
        glyph: result.glyph(),
        word: result.word().unwrap_or("failed"),
        repo: run
            .repo
            .clone()
            .or_else(|| run.cwd.as_deref().map(folder_label)),
        end,
    })
}

/// Whether some time the history shows, a recent run's age or the failure
/// tail's, still reads in seconds at `now`: a run of `runs` or `open` that
/// ended (or, running, started) under a minute ago.
#[must_use]
pub(crate) fn history_fresh(
    runs: &[GateHistoryRun],
    open: &[GateHistoryRun],
    now: DateTime<Utc>,
) -> bool {
    runs.iter()
        .chain(open)
        .filter_map(run_end)
        .any(|end| (now - end).num_seconds() < SECONDS_SHOWN_BELOW)
}

/// How many claims the client remembers ([`GateClaims`]).
pub(crate) const CLAIM_MEMORY: usize = 256;

/// How far a history run's start may lie from a gate run key's start and
/// still be that run's.
const RUN_MATCH_WINDOW: chrono::TimeDelta = chrono::TimeDelta::seconds(2);

/// A gate run's key: its gate's pid and when it took its slot.
pub(crate) type RunKey = (u32, DateTime<Utc>);

/// The key a run of the history is asked for with: its slot start, or its
/// process start before it took a slot; none for a run with neither.
#[must_use]
pub(crate) fn history_key(run: &GateHistoryRun) -> Option<RunKey> {
    Some((run.pid, run.started.or(run.process_start)?))
}

/// Whether `a` and `b` are one moment, give or take [`RUN_MATCH_WINDOW`].
fn near(a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    (a - b).abs() <= RUN_MATCH_WINDOW
}

/// How a history run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunStands {
    /// It waits for its slot.
    Queued,
    Running {
        since: DateTime<Utc>,
    },
    /// It ended with its [`run_result`], even while its gate is still live.
    Ended,
    /// Its gate is live, and nothing says since when it runs.
    Unknown,
}

/// How `run` stands. A parent or covered run takes no slot, so with no start
/// it runs since its process started.
fn run_stands(run: &GateHistoryRun) -> RunStands {
    if !run_running(run) {
        return RunStands::Ended;
    }
    let since = |at: Option<DateTime<Utc>>| {
        at.map_or(RunStands::Unknown, |since| RunStands::Running { since })
    };
    match run.state {
        GateRunState::Running if run.started.is_none() => RunStands::Queued,
        GateRunState::Parent | GateRunState::Covered => since(run.started.or(run.process_start)),
        GateRunState::Ok | GateRunState::Failed | GateRunState::Abandoned => RunStands::Ended,
        GateRunState::Running | GateRunState::Unrecorded | GateRunState::Unknown => {
            since(run.started)
        }
    }
}

/// Whether `run` still waits for its slot.
fn run_queued(run: &GateHistoryRun) -> bool {
    run_stands(run) == RunStands::Queued
}

/// Whether `key` names the history's `run`: its pid, with its slot start,
/// its process start or the start of the builder's slot it was sent back from
/// near the key's. A run the history last showed queued
/// may have taken its slot since, at a time only its claim holds; its gate
/// is live and so alone in its pid, so any later start is its own.
#[must_use]
pub(crate) fn key_of_run(run: &GateHistoryRun, (pid, at): RunKey) -> bool {
    let sent_back = run.remote_take.as_ref().and_then(|take| take.started);
    let times = [run.started, run.process_start, sent_back];
    run.pid == pid
        && (times.into_iter().flatten().any(|time| near(time, at))
            || (run_queued(run) && run.process_start.is_some_and(|start| at >= start)))
}

/// The history's run `key` names, `open` before `runs` and an ended entry
/// before one still going.
#[must_use]
pub(crate) fn history_run_of<'a>(
    key: RunKey,
    runs: &'a [GateHistoryRun],
    open: &'a [GateHistoryRun],
) -> Option<&'a GateHistoryRun> {
    let named = || open.iter().chain(runs).filter(|run| key_of_run(run, key));
    named()
        .find(|run| run_stands(run) == RunStands::Ended)
        .or_else(|| named().next())
}

/// Whether `a` and `b` name one run: the same pid at about the same time, or
/// both times of the history's `run`.
#[must_use]
pub(crate) fn same_run(a: RunKey, b: RunKey, run: Option<&GateHistoryRun>) -> bool {
    (a.0 == b.0 && near(a.1, b.1))
        || run.is_some_and(|run| key_of_run(run, a) && key_of_run(run, b))
}

/// Whether `run` gave the slot it took at `taken` back: a builder sent it
/// back since, so that claim's end is not the run's.
fn gave_back(run: &GateHistoryRun, taken: DateTime<Utc>) -> bool {
    run.remote_take
        .as_ref()
        .and_then(|take| take.fell_back_at)
        .is_some_and(|back| taken <= back)
}

/// The history's entry of the gate `pid` waiting for its slot.
#[must_use]
pub(crate) fn queued_run<'a>(
    pid: u32,
    runs: &'a [GateHistoryRun],
    open: &'a [GateHistoryRun],
) -> Option<&'a GateHistoryRun> {
    open.iter()
        .chain(runs)
        .find(|run| run.pid == pid && run_queued(run))
}

/// The slot the history's `run` took, named as [`GateClaimSeen::slot`] is;
/// none for a run that took none.
#[must_use]
pub(crate) fn run_slot(run: &GateHistoryRun) -> Option<String> {
    if run.kind == "critical" {
        return run.started.map(|_| run.kind.clone());
    }
    let pool = if run.remote {
        run.host.as_deref().unwrap_or("remote")
    } else {
        &run.kind
    };
    run.slot.map(|slot| format!("{pool} {slot}"))
}

/// A claim This PC's gate state showed, as the client remembers it: the
/// slot it held, named as the Gates rows name it (`heavy 0`, `remote 0`,
/// `<builder> 0`, `critical`), and the claim.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GateClaimSeen {
    pub(crate) slot: String,
    pub(crate) claim: GateClaim,
}

/// The claims with a pid, a start and a log that This PC's gate state
/// showed, kept after they leave it: the client's record of the runs whose
/// logs a gate log tab follows. At most [`CLAIM_MEMORY`], the least
/// recently seen dropped first.
#[derive(Debug, Default)]
pub(crate) struct GateClaims {
    /// Least recently seen first.
    seen: VecDeque<(RunKey, GateClaimSeen)>,
}

impl GateClaims {
    /// Remembers every claim of `state` with a pid, a start and a log; a
    /// claim seen again becomes the newest.
    pub(crate) fn remember(&mut self, state: &GateState) {
        for (slot, claim) in named_claims(state) {
            let (Some(pid), Some(started), Some(_)) = (claim.pid, claim.started, &claim.log) else {
                continue;
            };
            let seen = GateClaimSeen {
                slot,
                claim: claim.clone(),
            };
            self.see((pid, started), seen);
        }
    }

    fn see(&mut self, key: RunKey, seen: GateClaimSeen) {
        self.seen.retain(|(held, _)| *held != key);
        self.seen.push_back((key, seen));
        while self.seen.len() > CLAIM_MEMORY {
            self.seen.pop_front();
        }
    }

    /// The remembered claim of run `key`, else the newest of the same run,
    /// the history's `run` telling the times of one apart from another's. A
    /// claim the run gave back to a builder is none of its.
    #[must_use]
    pub(crate) fn get(&self, key: RunKey, run: Option<&GateHistoryRun>) -> Option<&GateClaimSeen> {
        let held = || {
            self.seen
                .iter()
                .rev()
                .filter(|((_, taken), _)| !run.is_some_and(|run| gave_back(run, *taken)))
        };
        held()
            .find(|(held, _)| *held == key)
            .or_else(|| held().find(|(held, _)| same_run(*held, key, run)))
            .map(|(_, seen)| seen)
    }
}

/// Every slot of `state` that can hold a claim: each local pool's, the
/// remote pool's, each builder's and the critical holder.
pub(crate) fn every_slot(state: &GateState) -> impl Iterator<Item = &GateSlot> {
    let pools = state.pools.iter().flat_map(|pool| &pool.slots);
    let remote = state.remote.iter().flat_map(|remote| &remote.slots);
    let builders = state.builders.iter().flat_map(|builder| &builder.slots);
    let critical = state
        .critical
        .iter()
        .filter_map(|critical| critical.holder.as_ref());
    pools.chain(remote).chain(builders).chain(critical)
}

/// Every claim of `state` with the name of the slot holding it: a local
/// pool's `<kind> <index>`, `remote <index>`, a builder's
/// `<name, host or id> <index>`, and `critical`.
fn named_claims(state: &GateState) -> Vec<(String, &GateClaim)> {
    let pools = state.pools.iter().flat_map(|pool| {
        let kind = kind_name(pool.kind);
        pool.slots
            .iter()
            .map(move |slot| (format!("{kind} {}", slot.index), slot))
    });
    let remote = state.remote.iter().flat_map(|pool| {
        pool.slots
            .iter()
            .map(|slot| (format!("remote {}", slot.index), slot))
    });
    let builders = state.builders.iter().flat_map(|pool| {
        let label = pool
            .name
            .clone()
            .or_else(|| pool.host.clone())
            .unwrap_or_else(|| pool.id.clone());
        pool.slots
            .iter()
            .map(move |slot| (format!("{label} {}", slot.index), slot))
    });
    let critical = state
        .critical
        .iter()
        .filter_map(|critical| critical.holder.as_ref())
        .map(|slot| ("critical".to_owned(), slot));
    pools
        .chain(remote)
        .chain(builders)
        .chain(critical)
        .filter_map(|(name, slot)| slot.claim.as_ref().map(|claim| (name, claim)))
        .collect()
}

/// How a gate log tab's run stands, as its header's chip shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum GateTabStatus {
    /// The history shows it waiting for its slot, and it has no claim yet.
    Queued,
    /// The live gate state holds its busy claim, taken at `since`, or the
    /// history alone shows it running.
    Running { since: DateTime<Utc> },
    /// Its claim is gone or was never seen; `result` is the matching history run's, none
    /// while no history run matches yet.
    Ended {
        result: Option<RunResult>,
        held_seconds: Option<f64>,
        status: Option<i64>,
    },
    /// Neither the client's claim memory, the gate state nor the history
    /// knows it.
    Unknown,
}

/// When the busy claim `state` holds of run `key`, the history's `run`, took
/// its slot; none without one.
pub(crate) fn claim_busy_since(
    state: &GateState,
    key: RunKey,
    run: Option<&GateHistoryRun>,
) -> Option<DateTime<Utc>> {
    every_slot(state)
        .filter(|slot| slot.state == GateSlotState::Busy)
        .filter_map(|slot| slot.claim.as_ref())
        .filter_map(|claim| claim.pid.zip(claim.started))
        .find(|held| same_run(*held, key, run))
        .map(|(_, since)| since)
}

/// The history's row of a gate log tab's run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HistoryRow<'a> {
    pub(crate) run: &'a GateHistoryRun,
    /// Whether the row is one kept after a later reply came without it.
    pub(crate) left: bool,
}

impl HistoryRow<'_> {
    /// Whether the run was still going when it left the history, so no reply
    /// will say how it ended.
    fn left_going(self) -> bool {
        self.left && run_stands(self.run) != RunStands::Ended
    }
}

/// The two lists of a history reply, `runs` then `open`.
pub(crate) type HistoryLists<'a> = (&'a [GateHistoryRun], &'a [GateHistoryRun]);

/// The last history row of each gate log tab of one host, so a run that
/// leaves the history keeps its result, slot and log in its tab.
#[derive(Debug, Default)]
pub(crate) struct KeptRuns {
    kept: Vec<KeptRun>,
}

/// A tab's run key with the last history row it named.
#[derive(Debug)]
struct KeptRun {
    key: RunKey,
    run: GateHistoryRun,
    /// Whether the last reply came without it.
    left: bool,
}

impl KeptRuns {
    /// Takes a history reply for the tabs' `keys`: each keeps the reply's
    /// row, else the one kept before, else its row in the reply `replaced` by
    /// this one. A key with no tab goes.
    pub(crate) fn answered(
        &mut self,
        keys: &[RunKey],
        reply: HistoryLists<'_>,
        replaced: Option<HistoryLists<'_>>,
    ) {
        let row = |key, (runs, open): HistoryLists<'_>| history_run_of(key, runs, open).cloned();
        let kept = keys
            .iter()
            .filter_map(|&key| {
                let listed = row(key, reply);
                let left = listed.is_none();
                let before = || self.kept.iter().find(|kept| kept.key == key);
                let run = listed
                    .or_else(|| before().map(|kept| kept.run.clone()))
                    .or_else(|| row(key, replaced?))?;
                Some(KeptRun { key, run, left })
            })
            .collect();
        self.kept = kept;
    }

    /// Drops every row whose key is not one of the tabs' `keys`.
    pub(crate) fn retain(&mut self, keys: &[RunKey]) {
        self.kept.retain(|kept| keys.contains(&kept.key));
    }

    /// The row kept for the tab of `key`, else for a tab naming the same run
    /// by another of its times.
    #[must_use]
    pub(crate) fn get(&self, key: RunKey) -> Option<HistoryRow<'_>> {
        self.kept
            .iter()
            .find(|kept| kept.key == key)
            .or_else(|| self.kept.iter().find(|kept| key_of_run(&kept.run, key)))
            .map(|kept| HistoryRow {
                run: &kept.run,
                left: kept.left,
            })
    }
}

/// What a gate log tab's host can tell of its run, for
/// [`waits_for_history`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct HistoryAsk {
    /// The host has a gate state and its daemon knows the history request.
    pub(crate) can_ask: bool,
    /// The host answered a history request since it connected.
    pub(crate) answered: bool,
    /// The host's gate state shows the run's busy claim.
    pub(crate) claim_busy: bool,
}

/// Whether a gate log tab whose run stands as `status`, with the history's
/// `row` of it, waits for its host's next history reply: one that can still
/// change what the tab shows and that no gate state push will bring.
#[must_use]
pub(crate) fn waits_for_history(
    status: GateTabStatus,
    row: Option<HistoryRow<'_>>,
    ask: HistoryAsk,
) -> bool {
    ask.can_ask
        && match status {
            GateTabStatus::Queued => true,
            GateTabStatus::Running { .. } => !ask.claim_busy,
            GateTabStatus::Ended { result: None, .. } => !row.is_some_and(HistoryRow::left_going),
            GateTabStatus::Ended { .. } => false,
            GateTabStatus::Unknown => !ask.answered,
        }
}

/// The status of run `key`'s gate log tab: unknown with no gate state;
/// running while `state` holds its busy claim; ended with the result of its
/// history `row` once that run has ended; ended with no result when the run
/// left the history while going, or while only the claim memory
/// (`remembered`) says it is over; else as the history run stands; else
/// unknown.
#[must_use]
pub(crate) fn gate_tab_status(
    key: RunKey,
    state: Option<&GateState>,
    remembered: bool,
    row: Option<HistoryRow<'_>>,
) -> GateTabStatus {
    let Some(state) = state else {
        return GateTabStatus::Unknown;
    };
    if let Some(since) = claim_busy_since(state, key, row.map(|row| row.run)) {
        return GateTabStatus::Running { since };
    }
    let no_result = GateTabStatus::Ended {
        result: None,
        held_seconds: None,
        status: None,
    };
    let Some(row) = row else {
        return if remembered {
            no_result
        } else {
            GateTabStatus::Unknown
        };
    };
    match run_stands(row.run) {
        RunStands::Ended => GateTabStatus::Ended {
            result: Some(run_result(row.run)),
            held_seconds: row.run.held_seconds,
            status: row.run.status,
        },
        _ if row.left || remembered => no_result,
        RunStands::Queued => GateTabStatus::Queued,
        RunStands::Running { since } => GateTabStatus::Running { since },
        RunStands::Unknown => GateTabStatus::Unknown,
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use protocol::{
        GateClaim, GateCommandSummary, GateCriticalState, GateHistoryRun, GateRunState,
    };

    fn time(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .expect("an RFC 3339 time")
            .with_timezone(&Utc)
    }

    fn slot(index: u32, state: GateSlotState) -> GateSlot {
        GateSlot {
            index,
            name: format!("gate-slot-{index}"),
            state,
            claim: None,
            stale: None,
            processes: 0,
            last_line: None,
            critical: false,
            extra: Some(false),
        }
    }

    fn claim(pid: u32) -> GateClaim {
        GateClaim {
            pid: Some(pid),
            started: Some(time("2026-11-05T09:58:00Z")),
            cwd: Some(r"X:\dev\repo".to_owned()),
            command: Some("cargo nextest run".to_owned()),
            log: None,
            timeout_seconds: None,
            command_key: None,
            repo: None,
            reason: None,
            expected: None,
        }
    }

    fn pool(kind: GateSlotKind, count: u32, slots: Vec<GateSlot>) -> GatePool {
        GatePool {
            kind,
            count,
            default: count,
            set: None,
            problem: None,
            slots,
            waiting: Vec::new(),
        }
    }

    fn state(pools: Vec<GatePool>) -> GateState {
        GateState {
            now: None,
            machine: "BOX".to_owned(),
            processors: 16,
            critical: None,
            queue: Vec::new(),
            pools,
            remote: None,
            builders: Vec::new(),
            covered: Vec::new(),
        }
    }

    fn ticket(pid: u32, arrived: Option<&str>) -> GateQueueTicket {
        GateQueueTicket {
            kind: "heavy".to_owned(),
            holds: false,
            remote: false,
            pool: None,
            pinned: false,
            pid,
            arrived: arrived.map(time),
            age_seconds: 0.0,
            cwd: None,
            command_line: None,
            reason: None,
            expected: None,
            command_key: None,
            repo: None,
            also_pools: Vec::new(),
        }
    }

    fn waiter(pid: u32, since: Option<&str>) -> GateWaiting {
        GateWaiting {
            pid,
            since: since.map(time),
            cwd: None,
            command_line: String::new(),
            command_key: None,
            repo: None,
        }
    }

    /// A row as one line, every field read, so a test compares rows whole.
    fn line(row: &GateRow) -> String {
        match row {
            GateRow::PoolHeader { kind, text } => format!("header {kind:?} {text}"),
            GateRow::Slot {
                kind,
                index,
                state,
                command,
                cwd,
                started,
                pid,
                last_line,
                stale_pid,
                extra,
                log,
                timeout_seconds,
                processes,
                command_key: _,
                repo: _,
                reason: _,
                expected: _,
            } => format!(
                "slot {kind:?} {index} {state:?} {command:?} {cwd:?} {} {pid:?} {last_line:?} {stale_pid:?} {extra} {log:?} {timeout_seconds:?} {processes}",
                started.is_some()
            ),
        }
    }

    #[test]
    fn busy_count_counts_busy_and_held_local_slots() {
        let mut gates = state(vec![
            pool(
                GateSlotKind::Heavy,
                3,
                vec![
                    slot(0, GateSlotState::Busy),
                    slot(1, GateSlotState::Held),
                    slot(2, GateSlotState::Free),
                ],
            ),
            pool(
                GateSlotKind::Light,
                2,
                vec![
                    slot(0, GateSlotState::Busy),
                    slot(1, GateSlotState::Unknown),
                ],
            ),
        ]);
        gates.remote = Some(protocol::GateRemotePool {
            count: 1,
            problem: None,
            name: None,
            slots: vec![slot(0, GateSlotState::Busy)],
            hold: None,
            held_back: Vec::new(),
            own_slots: None,
        });
        gates.builders = vec![protocol::GateBuilderPool {
            id: "b1".to_owned(),
            name: None,
            host: None,
            os: None,
            count: 1,
            problem: None,
            routed: true,
            slots: vec![slot(0, GateSlotState::Held)],
            hold: None,
            held_back: Vec::new(),
            own_slots: None,
        }];
        assert_eq!(
            busy_count(&gates),
            3,
            "busy and held in both local pools; not free, unknown, remote or builder slots"
        );
        assert_eq!(busy_count(&state(Vec::new())), 0);
    }

    #[test]
    fn rows_put_heavy_then_light_then_unknown_with_extras_last() {
        let busy = GateSlot {
            claim: Some(claim(41)),
            last_line: Some("Compiling".to_owned()),
            ..slot(1, GateSlotState::Busy)
        };
        let free_stale = GateSlot {
            stale: Some(claim(40)),
            ..slot(0, GateSlotState::Free)
        };
        let extra = GateSlot {
            claim: Some(claim(42)),
            extra: Some(true),
            ..slot(2, GateSlotState::Busy)
        };
        let gates = state(vec![
            pool(GateSlotKind::Unknown, 1, vec![slot(0, GateSlotState::Free)]),
            pool(GateSlotKind::Light, 1, vec![slot(0, GateSlotState::Held)]),
            pool(GateSlotKind::Heavy, 2, vec![extra, busy, free_stale]),
        ]);
        let lines: Vec<String> = rows(&gates).iter().map(line).collect();
        assert_eq!(
            lines,
            [
                "header Heavy HEAVY · 2 of 2 busy",
                "slot Heavy 0 Free None None false None None Some(40) false None None 0",
                r#"slot Heavy 1 Busy Some("cargo nextest run") Some("X:\\dev\\repo") true Some(41) Some("Compiling") None false None None 0"#,
                r#"slot Heavy 2 Busy Some("cargo nextest run") Some("X:\\dev\\repo") true Some(42) None None true None None 0"#,
                "header Light LIGHT · 1 of 1 busy",
                "slot Light 0 Held None None false None None None false None None 0",
                "header Unknown UNKNOWN · 0 of 1 busy",
                "slot Unknown 0 Free None None false None None None false None None 0",
            ]
        );
    }

    #[test]
    fn queue_is_oldest_first_with_no_time_last() {
        let mut gates = state(Vec::new());
        gates.queue = vec![
            ticket(1, None),
            ticket(2, Some("2026-11-05T10:00:00Z")),
            ticket(3, Some("2026-11-05T09:00:00Z")),
        ];
        let pids: Vec<u32> = queue(&gates).iter().map(|t| t.pid).collect();
        assert_eq!(pids, [3, 2, 1]);
    }

    #[test]
    fn pool_waiting_is_oldest_first_with_no_time_last() {
        let mut heavy = pool(GateSlotKind::Heavy, 1, Vec::new());
        heavy.waiting = vec![
            waiter(1, None),
            waiter(2, Some("2026-11-05T10:00:00Z")),
            waiter(3, Some("2026-11-05T09:00:00Z")),
        ];
        let pids: Vec<u32> = pool_waiting(&heavy).iter().map(|w| w.pid).collect();
        assert_eq!(pids, [3, 2, 1]);
        let none: Vec<u32> = pool_waiting(&pool(GateSlotKind::Light, 1, Vec::new()))
            .iter()
            .map(|w| w.pid)
            .collect();
        assert_eq!(none, Vec::<u32>::new());
    }

    #[test]
    fn stepped_stays_within_one_to_sixty_four() {
        assert_eq!(stepped(3, true), Some(4));
        assert_eq!(stepped(3, false), Some(2));
        assert_eq!(stepped(64, true), None, "64 is the most");
        assert_eq!(stepped(1, false), None, "1 is the least");
        assert_eq!(
            stepped(0, true),
            Some(1),
            "an out-of-range count steps back in"
        );
        assert_eq!(stepped(65, false), Some(64));
    }

    #[test]
    fn critical_note_names_the_holder_and_the_waiting_count() {
        let mut gates = state(Vec::new());
        assert_eq!(critical_note(&gates), None, "no critical state");
        gates.critical = Some(GateCriticalState {
            holder: None,
            waiting: Vec::new(),
        });
        assert_eq!(critical_note(&gates), None, "no holder and no waiter");
        gates.critical = Some(GateCriticalState {
            holder: None,
            waiting: vec![waiter(1, None)],
        });
        assert_eq!(critical_note(&gates).as_deref(), Some("1 waiting"));
        gates.critical = Some(GateCriticalState {
            holder: Some(GateSlot {
                claim: Some(claim(7)),
                ..slot(0, GateSlotState::Busy)
            }),
            waiting: vec![waiter(1, None), waiter(2, None)],
        });
        assert_eq!(
            critical_note(&gates).as_deref(),
            Some("held by cargo nextest run · 2 waiting")
        );
    }

    /// [`critical_note`] of a holder with no claim in `state`, `waiting` gates behind it.
    fn unclaimed_note(state: GateSlotState, waiting: u32) -> Option<String> {
        let mut gates = self::state(Vec::new());
        gates.critical = Some(GateCriticalState {
            holder: Some(slot(0, state)),
            waiting: (0..waiting).map(|pid| waiter(pid, None)).collect(),
        });
        critical_note(&gates)
    }

    #[test]
    fn a_free_or_unknown_critical_row_holds_nothing() {
        for state in [GateSlotState::Free, GateSlotState::Unknown] {
            assert_eq!(unclaimed_note(state, 0), None, "{state:?}");
            assert_eq!(
                unclaimed_note(state, 2).as_deref(),
                Some("2 waiting"),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_held_critical_row_with_no_claim_is_waiting_not_holding() {
        let alone = unclaimed_note(GateSlotState::Held, 0).expect("a held row has a note");
        assert!(!alone.starts_with("held by"), "{alone}");
        assert!(alone.contains("slots"), "{alone}");
        let own_only = unclaimed_note(GateSlotState::Held, 1).expect("a held row has a note");
        assert_eq!(own_only, alone);
        let behind = unclaimed_note(GateSlotState::Held, 3).expect("a held row has a note");
        assert_eq!(behind, format!("{alone} · 2 waiting"));
        let busy = unclaimed_note(GateSlotState::Busy, 0).expect("a busy row has a note");
        assert!(busy.starts_with("held by "), "{busy}");
    }

    #[test]
    fn a_huge_usual_time_from_a_gate_file_is_text_not_a_panic() {
        for seconds in [1e300, f64::MAX] {
            assert!(!usual_text(seconds).is_empty(), "{seconds}");
        }
    }

    #[test]
    fn strip_text_counts_the_taken_local_slots_of_their_total() {
        let mut gates = state(vec![
            pool(
                GateSlotKind::Heavy,
                3,
                vec![
                    slot(0, GateSlotState::Busy),
                    slot(1, GateSlotState::Held),
                    slot(2, GateSlotState::Free),
                ],
            ),
            pool(
                GateSlotKind::Light,
                2,
                vec![slot(0, GateSlotState::Busy), slot(1, GateSlotState::Free)],
            ),
        ]);
        gates.remote = Some(protocol::GateRemotePool {
            count: 1,
            problem: None,
            name: None,
            slots: vec![slot(0, GateSlotState::Busy)],
            hold: None,
            held_back: Vec::new(),
            own_slots: None,
        });
        assert_eq!(
            strip_text(&gates),
            "Gates 3/5",
            "the remote pool is left out"
        );
    }

    #[test]
    fn slot_tooltip_lists_command_folder_log_ceiling_and_processes() {
        assert_eq!(
            slot_tooltip(
                Some("cargo nextest run"),
                Some(r"X:\dev\repo"),
                Some(r"C:\logs\g.log"),
                Some(600.0),
                3
            ),
            "cargo nextest run\nX:\\dev\\repo\nLog: C:\\logs\\g.log\nCeiling: 600 s\nProcesses: 3"
        );
        assert_eq!(slot_tooltip(None, None, None, None, 0), "Processes: 0");
    }

    #[test]
    fn fresh_holds_while_a_claim_or_a_wait_is_under_a_minute() {
        let now = time("2026-11-05T10:00:00Z");
        let young = GateSlot {
            claim: Some(GateClaim {
                started: Some(time("2026-11-05T09:59:30Z")),
                ..claim(1)
            }),
            ..slot(0, GateSlotState::Busy)
        };
        assert!(fresh(
            &state(vec![pool(GateSlotKind::Heavy, 1, vec![young])]),
            now
        ));
        let old = GateSlot {
            claim: Some(claim(1)),
            ..slot(0, GateSlotState::Busy)
        };
        assert!(
            !fresh(&state(vec![pool(GateSlotKind::Heavy, 1, vec![old])]), now),
            "two minutes held"
        );
        let mut light = pool(GateSlotKind::Light, 1, Vec::new());
        light.waiting = vec![waiter(2, Some("2026-11-05T09:59:50Z"))];
        assert!(fresh(&state(vec![light]), now), "a young wait");
        assert!(!fresh(&state(Vec::new()), now));
    }

    #[test]
    fn ordinal_reads_1st_2nd_3rd_then_th() {
        let read: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22]
            .into_iter()
            .map(ordinal)
            .collect();
        assert_eq!(
            read,
            [
                "1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd"
            ]
        );
    }

    #[test]
    fn folder_label_is_the_last_two_components() {
        assert_eq!(
            folder_label(r"X:\dev\rustling-tulip.wt\rt-12"),
            "rustling-tulip.wt/rt-12"
        );
        assert_eq!(folder_label("/home/me/src/repo/"), "src/repo");
        assert_eq!(folder_label("repo"), "repo", "one component is itself");
        assert_eq!(folder_label(""), "");
    }

    /// The fixed now the history tests measure from.
    fn history_now() -> DateTime<Utc> {
        time("2026-11-05T12:00:00Z")
    }

    /// A finished run of `pid` in `state` that held its slot one minute and
    /// ended `ago` minutes before [`history_now`].
    fn history_run(pid: u32, state: GateRunState, ago: i64) -> GateHistoryRun {
        let end = history_now() - chrono::Duration::minutes(ago);
        GateHistoryRun {
            command: format!("cargo test {pid}"),
            cwd: Some(r"X:\dev\repo".to_owned()),
            repo: Some("repo".to_owned()),
            kind: "heavy".to_owned(),
            slot: Some(0),
            remote: false,
            host: None,
            fallback: None,
            reason: None,
            pid,
            process_start: Some(end - chrono::Duration::minutes(2)),
            parent_pid: None,
            state,
            running: false,
            queued: Some(end - chrono::Duration::minutes(2)),
            started: Some(end - chrono::Duration::minutes(1)),
            waited_seconds: Some(60.0),
            held_seconds: Some(60.0),
            status: (state == GateRunState::Ok).then_some(0),
            verdict: None,
            wall_seconds: None,
            adjusted_seconds: None,
            abandoned: Vec::new(),
            remote_take: None,
            cold: None,
            critical_pid: None,
            log: None,
            log_overwritten: false,
            not_routed: None,
            fell_back: Vec::new(),
        }
    }

    fn pids(runs: &[&GateHistoryRun]) -> Vec<u32> {
        runs.iter().map(|run| run.pid).collect()
    }

    #[test]
    fn recent_runs_dedupe_runs_and_open_with_the_open_entry_winning() {
        let ended = history_run(10, GateRunState::Ok, 5);
        let mut live = history_run(10, GateRunState::Running, 5);
        live.running = true;
        let other = history_run(11, GateRunState::Ok, 7);
        let runs = [ended, other];
        let open = [live];
        let recent = recent_runs(&runs, &open, history_now());
        assert_eq!(pids(&recent), [10, 11]);
        assert_eq!(
            recent[0].state,
            GateRunState::Running,
            "the open entry wins"
        );

        let mut restarted = history_run(10, GateRunState::Failed, 3);
        restarted.process_start = Some(history_now() - chrono::Duration::minutes(4));
        let runs = [restarted];
        let recent = recent_runs(&runs, &open, history_now());
        assert_eq!(
            recent.len(),
            2,
            "the same pid with another process start is another run"
        );
    }

    #[test]
    fn recent_runs_skip_covered_runs() {
        let runs = [
            history_run(1, GateRunState::Covered, 1),
            history_run(2, GateRunState::Parent, 2),
        ];
        assert_eq!(pids(&recent_runs(&runs, &[], history_now())), [2]);
    }

    #[test]
    fn recent_runs_drop_a_run_that_ended_more_than_two_hours_ago() {
        let runs = [
            history_run(1, GateRunState::Ok, 121),
            history_run(2, GateRunState::Ok, 119),
        ];
        assert_eq!(pids(&recent_runs(&runs, &[], history_now())), [2]);

        let mut queued_only = history_run(3, GateRunState::Abandoned, 0);
        queued_only.started = None;
        queued_only.held_seconds = None;
        queued_only.queued = Some(history_now() - chrono::Duration::minutes(121));
        assert_eq!(
            pids(&recent_runs(&[queued_only], &[], history_now())),
            [0u32; 0],
            "with no start, the queue time is the end"
        );
    }

    #[test]
    fn recent_runs_keep_a_running_run_whatever_its_age() {
        let mut old = history_run(1, GateRunState::Running, 600);
        old.running = true;
        old.held_seconds = None;
        assert_eq!(pids(&recent_runs(&[], &[old], history_now())), [1]);
    }

    #[test]
    fn recent_runs_are_newest_first_and_at_most_five() {
        let mut running = history_run(9, GateRunState::Running, 90);
        running.running = true;
        let runs = [
            history_run(1, GateRunState::Ok, 50),
            history_run(2, GateRunState::Ok, 10),
            history_run(3, GateRunState::Failed, 30),
            history_run(4, GateRunState::Ok, 20),
            history_run(5, GateRunState::Ok, 40),
            history_run(6, GateRunState::Ok, 60),
        ];
        assert_eq!(
            pids(&recent_runs(&runs, &[running], history_now())),
            [9, 2, 4, 3, 5],
            "a running run first, then by end, newest first; five kept"
        );
    }

    #[test]
    fn run_result_maps_each_state_and_124_to_timed_out() {
        let result = |state, status| {
            let mut run = history_run(1, state, 1);
            run.status = status;
            run_result(&run)
        };
        assert_eq!(result(GateRunState::Ok, Some(0)), RunResult::Ok);
        assert_eq!(result(GateRunState::Running, None), RunResult::Running);
        assert_eq!(result(GateRunState::Failed, Some(1)), RunResult::Failed);
        assert_eq!(result(GateRunState::Failed, None), RunResult::Failed);
        assert_eq!(result(GateRunState::Failed, Some(124)), RunResult::TimedOut);
        assert_eq!(result(GateRunState::Abandoned, None), RunResult::Abandoned);
        for state in [
            GateRunState::Parent,
            GateRunState::Unrecorded,
            GateRunState::Unknown,
            GateRunState::Covered,
        ] {
            assert_eq!(result(state, None), RunResult::Other, "{state:?}");
        }

        let shown = |result: RunResult| (result.glyph(), result.word(), result.bad());
        assert_eq!(shown(RunResult::Ok), ("✓", None, false));
        assert_eq!(shown(RunResult::Running), ("◉", None, false));
        assert_eq!(shown(RunResult::Failed), ("✕", Some("failed"), true));
        assert_eq!(shown(RunResult::TimedOut), ("⏱", Some("timed out"), true));
        assert_eq!(shown(RunResult::Abandoned), ("⏸", Some("abandoned"), true));
        assert_eq!(shown(RunResult::Other), ("·", None, false));
    }

    #[test]
    fn held_text_reads_seconds_minutes_and_hours() {
        assert_eq!(held_text(None), "");
        assert_eq!(held_text(Some(42.0)), "42s");
        assert_eq!(held_text(Some(108.0)), "1m 48s");
        assert_eq!(held_text(Some(3780.0)), "1h 03m");
    }

    #[test]
    fn runs_text_is_singular_for_one_run() {
        assert_eq!(runs_text(1), "1 run");
        assert_eq!(runs_text(2), "2 runs");
    }

    #[test]
    fn week_rows_are_the_first_four_in_wire_order() {
        let row = |command: &str, count| GateCommandSummary {
            command: command.to_owned(),
            repo: Some("repo".to_owned()),
            remote: false,
            count,
            p50_seconds: 60.0,
            p90_seconds: 90.0,
            max_seconds: 120.0,
        };
        let summary = [
            row("a", 1),
            row("b", 9),
            row("c", 3),
            row("d", 7),
            row("e", 20),
        ];
        let commands: Vec<&str> = week_rows(&summary)
            .iter()
            .map(|row| row.command.as_str())
            .collect();
        assert_eq!(commands, ["a", "b", "c", "d"]);
        assert!(week_rows(&summary[..2]).len() == 2, "fewer than four stay");
    }

    /// A summary row of `command` in `repo`, local or `remote`, whose
    /// median is `p50` seconds.
    fn summary_row(command: &str, repo: &str, remote: bool, p50: f64) -> GateCommandSummary {
        GateCommandSummary {
            command: command.to_owned(),
            repo: Some(repo.to_owned()),
            remote,
            count: 5,
            p50_seconds: p50,
            p90_seconds: p50 * 2.0,
            max_seconds: p50 * 3.0,
        }
    }

    #[test]
    fn usual_is_the_p50_of_the_row_matching_key_repo_and_remote() {
        let summary = [
            summary_row("cargo test", "other", false, 10.0),
            summary_row("cargo build", "repo", false, 20.0),
            summary_row("cargo test", "repo", false, 30.0),
            summary_row("cargo test", "repo", true, 40.0),
        ];
        assert_eq!(
            usual(&summary, Some("cargo test"), Some("repo"), false),
            Some(30.0)
        );
        assert_eq!(
            usual(&summary, Some("cargo test"), Some("repo"), true),
            Some(40.0)
        );
        assert_eq!(
            usual(&summary, Some("cargo test"), Some("other"), false),
            Some(10.0)
        );
    }

    #[test]
    fn usual_ignores_a_local_row_for_a_remote_gate() {
        let summary = [summary_row("cargo test", "repo", false, 30.0)];
        assert_eq!(
            usual(&summary, Some("cargo test"), Some("repo"), true),
            None
        );
    }

    #[test]
    fn usual_is_none_with_no_matching_row() {
        let summary = [summary_row("cargo test", "repo", false, 30.0)];
        assert_eq!(
            usual(&summary, Some("cargo build"), Some("repo"), false),
            None
        );
        assert_eq!(usual(&summary, Some("cargo test"), None, false), None);
        assert_eq!(usual(&[], Some("cargo test"), Some("repo"), false), None);
    }

    #[test]
    fn usual_is_none_with_no_command_key() {
        let summary = [summary_row("cargo test", "repo", false, 30.0)];
        assert_eq!(usual(&summary, None, Some("repo"), false), None);
    }

    #[test]
    fn failure_tail_shows_a_run_failed_nine_minutes_ago() {
        let mut run = history_run(7, GateRunState::Failed, 9);
        run.status = Some(1);
        let tail = failure_tail(&[run], history_now()).expect("a tail");
        assert_eq!(tail.glyph, "✕");
        assert_eq!(tail.word, "failed");
        assert_eq!(tail.repo.as_deref(), Some("repo"));
        assert_eq!(tail.end, history_now() - chrono::Duration::minutes(9));
        assert_eq!(tail.text(history_now()), " · ✕ failed · repo · 9m ago");
    }

    #[test]
    fn failure_tail_drops_a_run_failed_eleven_minutes_ago() {
        let run = history_run(7, GateRunState::Failed, 11);
        assert_eq!(failure_tail(&[run], history_now()), None);
    }

    #[test]
    fn failure_tail_reads_status_124_as_timed_out() {
        let mut run = history_run(7, GateRunState::Failed, 3);
        run.status = Some(124);
        let tail = failure_tail(&[run], history_now()).expect("a tail");
        assert_eq!(tail.glyph, "⏱");
        assert_eq!(tail.word, "timed out");
    }

    #[test]
    fn failure_tail_takes_the_newest_of_two_failed_runs() {
        let mut older = history_run(1, GateRunState::Failed, 8);
        older.repo = Some("older".to_owned());
        let mut newer = history_run(2, GateRunState::Failed, 2);
        newer.repo = Some("newer".to_owned());
        let tail = failure_tail(&[older, newer], history_now()).expect("a tail");
        assert_eq!(tail.repo.as_deref(), Some("newer"));
    }

    #[test]
    fn failure_tail_is_none_for_an_ok_run() {
        let run = history_run(7, GateRunState::Ok, 1);
        assert_eq!(failure_tail(&[run], history_now()), None);
    }

    /// [`claim`] of `pid` with a log.
    fn logged(pid: u32) -> GateClaim {
        GateClaim {
            log: Some(format!(r"C:\logs\{pid}.log")),
            ..claim(pid)
        }
    }

    fn busy(index: u32, claim: GateClaim) -> GateSlot {
        GateSlot {
            claim: Some(claim),
            ..slot(index, GateSlotState::Busy)
        }
    }

    fn key(pid: u32) -> RunKey {
        (pid, time("2026-11-05T09:58:00Z"))
    }

    /// A gate state whose one heavy slot holds nothing.
    fn idle() -> GateState {
        state(vec![pool(GateSlotKind::Heavy, 1, vec![])])
    }

    /// [`gate_tab_status`] of run `key` with the row a history of `runs` and
    /// `open` holds of it.
    fn status_of(
        key: RunKey,
        state: Option<&GateState>,
        remembered: bool,
        runs: &[GateHistoryRun],
        open: &[GateHistoryRun],
    ) -> GateTabStatus {
        let row = history_run_of(key, runs, open).map(|run| HistoryRow { run, left: false });
        gate_tab_status(key, state, remembered, row)
    }

    /// A failed run (exit 1) of `pid` that took its slot `late_ms` after
    /// [`key`]'s start.
    fn failed_run(pid: u32, late_ms: i64) -> GateHistoryRun {
        GateHistoryRun {
            started: Some(key(pid).1 + chrono::TimeDelta::milliseconds(late_ms)),
            status: Some(1),
            ..history_run(pid, GateRunState::Failed, 5)
        }
    }

    #[test]
    fn gate_tab_status_is_running_while_the_claim_is_busy() {
        let live = state(vec![pool(
            GateSlotKind::Heavy,
            1,
            vec![busy(0, logged(4100))],
        )]);
        assert_eq!(
            status_of(key(4100), Some(&live), true, &[], &[]),
            GateTabStatus::Running { since: key(4100).1 }
        );
        let held = state(vec![pool(
            GateSlotKind::Heavy,
            1,
            vec![GateSlot {
                claim: Some(logged(4100)),
                ..slot(0, GateSlotState::Free)
            }],
        )]);
        assert_ne!(
            status_of(key(4100), Some(&held), true, &[], &[]),
            GateTabStatus::Running { since: key(4100).1 },
            "a claim on a slot that is not busy is not running"
        );
    }

    #[test]
    fn gate_tab_status_reads_the_matching_history_run() {
        let empty = idle();
        // A decoy of another pid that started at the key's start, and passed.
        let decoy = GateHistoryRun {
            started: Some(key(4101).1),
            ..history_run(4101, GateRunState::Ok, 5)
        };
        let runs = [decoy, failed_run(4100, 1500)];
        assert_eq!(
            status_of(key(4100), Some(&empty), true, &runs, &[]),
            GateTabStatus::Ended {
                result: Some(RunResult::Failed),
                held_seconds: Some(60.0),
                status: Some(1),
            }
        );
        let ok = history_run(4100, GateRunState::Ok, 5);
        let open = [GateHistoryRun {
            started: Some(key(4100).1),
            ..ok
        }];
        assert_eq!(
            status_of(key(4100), Some(&empty), true, &runs, &open),
            GateTabStatus::Ended {
                result: Some(RunResult::Ok),
                held_seconds: Some(60.0),
                status: Some(0),
            },
            "the open entry wins"
        );
    }

    #[test]
    fn gate_tab_status_ignores_a_history_run_started_over_2s_away() {
        let runs = [failed_run(4100, 2500), failed_run(4100, -2500)];
        assert_eq!(
            status_of(key(4100), Some(&idle()), true, &runs, &[]),
            GateTabStatus::Ended {
                result: None,
                held_seconds: None,
                status: None,
            }
        );
    }

    #[test]
    fn gate_tab_status_is_ended_without_a_known_result() {
        let ended = GateTabStatus::Ended {
            result: None,
            held_seconds: None,
            status: None,
        };
        let empty = idle();
        assert_eq!(status_of(key(4100), Some(&empty), true, &[], &[]), ended);
        assert_eq!(
            status_of(key(4100), Some(&empty), false, &[], &[]),
            GateTabStatus::Unknown,
            "no memory, no claim and no history run: unknown"
        );
    }

    /// Gate `pid`'s run as the history shows it waiting for its slot, its
    /// process started ten minutes before [`key`]'s start.
    fn waiting_run(pid: u32) -> GateHistoryRun {
        GateHistoryRun {
            process_start: Some(key(pid).1 - chrono::TimeDelta::minutes(10)),
            started: None,
            running: true,
            held_seconds: None,
            status: None,
            ..history_run(pid, GateRunState::Running, 0)
        }
    }

    #[test]
    fn gate_tab_status_falls_back_to_the_history_with_no_claim_seen() {
        let runs = [failed_run(4100, 0)];
        let by_start = status_of(key(4100), Some(&idle()), false, &runs, &[]);
        assert_eq!(
            by_start,
            GateTabStatus::Ended {
                result: Some(RunResult::Failed),
                held_seconds: Some(60.0),
                status: Some(1),
            }
        );
        let process = (4100, runs[0].process_start.expect("a process start"));
        assert_eq!(
            status_of(process, Some(&idle()), false, &runs, &[]),
            by_start,
            "its process start names it too"
        );
    }

    #[test]
    fn gate_tab_status_follows_a_queued_run_into_its_claim() {
        let queued = [waiting_run(4100)];
        let asked = history_key(&queued[0]).expect("a queued run has a key");
        assert_eq!(
            status_of(asked, Some(&idle()), false, &queued, &[]),
            GateTabStatus::Queued
        );
        let live = state(vec![pool(
            GateSlotKind::Heavy,
            1,
            vec![busy(0, logged(4100))],
        )]);
        let running = GateTabStatus::Running { since: key(4100).1 };
        assert_eq!(
            status_of(asked, Some(&live), true, &queued, &[]),
            running,
            "a history from before the slot was taken"
        );
        let taken = [GateHistoryRun {
            started: Some(key(4100).1),
            ..waiting_run(4100)
        }];
        assert_eq!(
            status_of(asked, Some(&live), true, &taken, &[]),
            running,
            "a history from after it"
        );
        assert_eq!(
            status_of(asked, Some(&idle()), false, &taken, &[]),
            running,
            "the history alone says it runs"
        );
    }

    #[test]
    fn gate_tab_status_keeps_another_run_of_the_pid_out() {
        let live = state(vec![pool(
            GateSlotKind::Heavy,
            1,
            vec![busy(0, logged(4100))],
        )]);
        let old = GateHistoryRun {
            process_start: Some(key(4100).1 - chrono::TimeDelta::days(1)),
            started: Some(key(4100).1 - chrono::TimeDelta::days(1)),
            ..history_run(4100, GateRunState::Ok, 5)
        };
        let asked = history_key(&old).expect("a run with a start has a key");
        assert_eq!(
            status_of(asked, Some(&live), false, &[old], &[]),
            GateTabStatus::Ended {
                result: Some(RunResult::Ok),
                held_seconds: Some(60.0),
                status: Some(0),
            }
        );
    }

    /// `minutes` after [`key`]'s start.
    fn later(minutes: i64) -> DateTime<Utc> {
        key(0).1 + chrono::TimeDelta::minutes(minutes)
    }

    /// [`waiting_run`] of `pid` sent back at `later(1)` by the builder it took
    /// a slot of at [`key`]'s start.
    fn sent_back_run(pid: u32) -> GateHistoryRun {
        GateHistoryRun {
            remote_take: Some(protocol::GateRemoteTake {
                started: Some(key(pid).1),
                waited_seconds: None,
                fell_back_at: Some(later(1)),
            }),
            slot: None,
            ..waiting_run(pid)
        }
    }

    /// Gate `pid`'s claim of a slot taken at `started`.
    fn claimed_at(pid: u32, started: DateTime<Utc>) -> GateClaim {
        GateClaim {
            started: Some(started),
            ..logged(pid)
        }
    }

    /// A gate state whose one heavy slot `claim` keeps busy.
    fn busy_with(claim: GateClaim) -> GateState {
        state(vec![pool(GateSlotKind::Heavy, 1, vec![busy(0, claim)])])
    }

    /// [`gate_tab_status`] of `asked` as the view reads it: the claims seen
    /// so far and the history's `run`.
    fn read(
        asked: RunKey,
        now: &GateState,
        claims: &GateClaims,
        run: &GateHistoryRun,
    ) -> GateTabStatus {
        let run = key_of_run(run, asked).then_some(run);
        let remembered = claims.get(asked, run).is_some();
        let row = run.map(|run| HistoryRow { run, left: false });
        gate_tab_status(asked, Some(now), remembered, row)
    }

    #[test]
    fn a_run_a_builder_sent_back_is_one_run_through_its_three_slots() {
        let asked = key(4100);
        let mut claims = GateClaims::default();
        let away = busy_with(claimed_at(4100, asked.1));
        claims.remember(&away);
        let on_builder = GateHistoryRun {
            started: Some(asked.1),
            ..waiting_run(4100)
        };
        assert_eq!(
            read(asked, &away, &claims, &on_builder),
            GateTabStatus::Running { since: asked.1 },
            "on the builder"
        );

        let back = sent_back_run(4100);
        assert_eq!(
            read(asked, &idle(), &claims, &back),
            GateTabStatus::Queued,
            "sent back"
        );
        assert!(
            claims.get(asked, Some(&back)).is_none(),
            "the claim it gave back is no slot of its"
        );
        assert_eq!(run_slot(&back), None);

        let here = busy_with(claimed_at(4100, later(2)));
        claims.remember(&here);
        let local = GateHistoryRun {
            started: Some(later(2)),
            ..back
        };
        assert_eq!(
            read(asked, &here, &claims, &local),
            GateTabStatus::Running { since: later(2) },
            "on its local slot"
        );
        let seen = claims.get(asked, Some(&local)).expect("the local claim");
        assert_eq!(seen.claim.started, Some(later(2)));
        assert!(same_run(asked, (4100, later(2)), Some(&local)));
    }

    #[test]
    fn a_claim_given_back_is_skipped_for_a_newer_one() {
        let asked = key(4100);
        let run = sent_back_run(4100);
        let mut claims = GateClaims::default();
        claims.remember(&busy_with(claimed_at(4100, later(1))));
        assert!(
            claims.get(asked, Some(&run)).is_none(),
            "one taken at the moment of the fallback is given back too"
        );
        claims.remember(&busy_with(claimed_at(4100, later(3))));
        claims.remember(&busy_with(claimed_at(4100, asked.1)));
        for started in [None, Some(later(3))] {
            let run = GateHistoryRun {
                started,
                ..run.clone()
            };
            let seen = claims.get(asked, Some(&run)).expect("the newer claim");
            assert_eq!(seen.claim.started, Some(later(3)), "{started:?}");
        }
    }

    /// Every state a history run can be in.
    const STATES: [GateRunState; 8] = [
        GateRunState::Ok,
        GateRunState::Failed,
        GateRunState::Abandoned,
        GateRunState::Running,
        GateRunState::Unrecorded,
        GateRunState::Parent,
        GateRunState::Covered,
        GateRunState::Unknown,
    ];

    /// Gate 4100's run in `run_state`, its own gate live or not, started at
    /// [`key`]'s start or not at all.
    fn run_in(run_state: GateRunState, live: bool, started: bool) -> GateHistoryRun {
        GateHistoryRun {
            state: run_state,
            running: live,
            started: started.then_some(key(4100).1),
            ..waiting_run(4100)
        }
    }

    #[test]
    fn a_live_runs_status_follows_its_state() {
        let took = key(4100).1;
        let began = waiting_run(4100).process_start.expect("a process start");
        let ended = |result| GateTabStatus::Ended {
            result: Some(result),
            held_seconds: None,
            status: None,
        };
        for run_state in STATES {
            for started in [true, false] {
                let run = run_in(run_state, true, started);
                let since = if started { took } else { began };
                let expected = match run_state {
                    GateRunState::Running if !started => GateTabStatus::Queued,
                    GateRunState::Running | GateRunState::Parent | GateRunState::Covered => {
                        GateTabStatus::Running { since }
                    }
                    GateRunState::Ok => ended(RunResult::Ok),
                    GateRunState::Failed => ended(RunResult::Failed),
                    GateRunState::Abandoned => ended(RunResult::Abandoned),
                    GateRunState::Unrecorded | GateRunState::Unknown if started => {
                        GateTabStatus::Running { since }
                    }
                    GateRunState::Unrecorded | GateRunState::Unknown => GateTabStatus::Unknown,
                };
                let asked = history_key(&run).expect("a key");
                assert_eq!(
                    status_of(asked, Some(&idle()), false, &[run], &[]),
                    expected,
                    "{run_state:?}, started: {started}"
                );
            }
        }
        let timeless = GateHistoryRun {
            process_start: None,
            ..run_in(GateRunState::Parent, true, false)
        };
        let row = HistoryRow {
            run: &timeless,
            left: false,
        };
        assert_eq!(
            gate_tab_status(key(4100), Some(&idle()), false, Some(row)),
            GateTabStatus::Unknown,
            "with no time at all"
        );
    }

    #[test]
    fn a_run_that_is_not_live_has_ended_with_its_result() {
        for run_state in STATES {
            if run_state == GateRunState::Running {
                continue;
            }
            for started in [true, false] {
                let run = run_in(run_state, false, started);
                let expected = GateTabStatus::Ended {
                    result: Some(run_result(&run)),
                    held_seconds: None,
                    status: None,
                };
                let asked = history_key(&run).expect("a key");
                assert_eq!(
                    status_of(asked, Some(&idle()), true, &[run], &[]),
                    expected,
                    "{run_state:?}, started: {started}"
                );
            }
        }
    }

    #[test]
    fn only_a_running_run_with_no_start_is_queued() {
        for run_state in STATES {
            for started in [true, false] {
                let run = [run_in(run_state, true, started)];
                assert_eq!(
                    queued_run(4100, &run, &[]).is_some(),
                    run_state == GateRunState::Running && !started,
                    "{run_state:?}, started: {started}"
                );
            }
        }
    }

    #[test]
    fn a_kept_run_that_was_going_ended_with_no_result() {
        let ended = GateTabStatus::Ended {
            result: None,
            held_seconds: None,
            status: None,
        };
        let going = waiting_run(4100);
        let asked = history_key(&going).expect("a key");
        let left = |run| Some(HistoryRow { run, left: true });
        assert_eq!(
            gate_tab_status(asked, Some(&idle()), false, left(&going)),
            ended
        );
        assert_eq!(
            gate_tab_status(asked, Some(&busy_with(logged(4100))), true, left(&going)),
            GateTabStatus::Running { since: key(4100).1 },
            "its busy claim says it runs"
        );
        let failed = failed_run(4100, 0);
        assert_eq!(
            gate_tab_status(key(4100), Some(&idle()), false, left(&failed)),
            GateTabStatus::Ended {
                result: Some(RunResult::Failed),
                held_seconds: Some(60.0),
                status: Some(1),
            },
            "a run that had ended keeps its result"
        );
    }

    #[test]
    fn a_tabs_row_is_kept_once_its_run_leaves_the_history() {
        let asked = key(4100);
        let failed = failed_run(4100, 0);
        let listed = [failed.clone()];
        let keys = [asked];
        let mut kept = KeptRuns::default();
        kept.answered(&keys, (&listed, &[]), None);
        let row = |run, left| Some(HistoryRow { run, left });
        assert_eq!(kept.get(asked), row(&failed, false), "still listed");
        kept.answered(&keys, (&[], &[]), Some((&listed, &[])));
        kept.answered(&keys, (&[], &[]), Some((&[], &[])));
        assert_eq!(kept.get(asked), row(&failed, true), "left the history");
        let took = (4100, failed.process_start.expect("a process start"));
        assert_eq!(kept.get(took), row(&failed, true), "by its other time");
        assert_eq!(kept.get(key(4101)), None);

        kept.answered(&keys, (&[], &listed), Some((&[], &[])));
        assert_eq!(kept.get(asked), row(&failed, false), "listed again");
        kept.answered(&[], (&[], &listed), None);
        assert_eq!(kept.get(asked), None, "a reply drops a key with no tab");

        kept.answered(&keys, (&[], &[]), Some((&listed, &[])));
        assert_eq!(
            kept.get(asked),
            row(&failed, true),
            "a tab opened since the replaced reply takes its row"
        );
        kept.retain(&keys);
        assert!(kept.get(asked).is_some());
        kept.retain(&[key(4101)]);
        assert_eq!(kept.get(asked), None, "its tab closed");
    }

    #[test]
    fn a_tab_waits_for_what_only_the_history_can_tell() {
        let ask = HistoryAsk {
            can_ask: true,
            answered: true,
            claim_busy: false,
        };
        let first = HistoryAsk {
            answered: false,
            ..ask
        };
        let claimed = HistoryAsk {
            claim_busy: true,
            ..ask
        };
        let running = GateTabStatus::Running { since: key(4100).1 };
        let ended = |result| GateTabStatus::Ended {
            result,
            held_seconds: None,
            status: None,
        };
        let (going, failed) = (waiting_run(4100), failed_run(4100, 0));
        let row = |run, left| Some(HistoryRow { run, left });
        let passed = ended(Some(RunResult::Ok));
        let table = [
            (
                "queued",
                GateTabStatus::Queued,
                row(&going, false),
                ask,
                true,
            ),
            ("running, no claim", running, row(&going, false), ask, true),
            ("running, its claim busy", running, None, claimed, false),
            ("ended, no result", ended(None), None, ask, true),
            (
                "ended, listed as going",
                ended(None),
                row(&going, false),
                ask,
                true,
            ),
            (
                "ended, left while going",
                ended(None),
                row(&going, true),
                ask,
                false,
            ),
            (
                "ended with a result",
                passed,
                row(&failed, false),
                first,
                false,
            ),
            (
                "ended with a kept result",
                passed,
                row(&failed, true),
                ask,
                false,
            ),
            (
                "unknown, no reply yet",
                GateTabStatus::Unknown,
                None,
                first,
                true,
            ),
            (
                "unknown after a reply",
                GateTabStatus::Unknown,
                None,
                ask,
                false,
            ),
        ];
        for (name, status, row, ask, waits) in table {
            assert_eq!(waits_for_history(status, row, ask), waits, "{name}");
            let mute = HistoryAsk {
                can_ask: false,
                ..ask
            };
            assert!(
                !waits_for_history(status, row, mute),
                "{name}, on a host with no history to ask for"
            );
        }
    }

    #[test]
    fn gate_claim_memory_finds_a_queued_runs_claim_by_its_process_start() {
        let mut claims = GateClaims::default();
        claims.remember(&state(vec![pool(
            GateSlotKind::Heavy,
            1,
            vec![busy(0, logged(4100))],
        )]));
        let run = waiting_run(4100);
        let asked = history_key(&run).expect("a queued run has a key");
        assert!(claims.get(asked, None).is_none(), "nothing ties them");
        let seen = claims.get(asked, Some(&run)).expect("the run's claim");
        assert_eq!(seen.claim, logged(4100));
    }

    #[test]
    fn a_history_runs_slot_is_named_as_the_rows_name_it() {
        let run = history_run(4100, GateRunState::Ok, 5);
        assert_eq!(run_slot(&run).as_deref(), Some("heavy 0"));
        let remote = GateHistoryRun {
            remote: true,
            slot: Some(2),
            ..run.clone()
        };
        assert_eq!(run_slot(&remote).as_deref(), Some("remote 2"));
        let builder = GateHistoryRun {
            host: Some("mac-1".to_owned()),
            ..remote
        };
        assert_eq!(run_slot(&builder).as_deref(), Some("mac-1 2"));
        let critical = GateHistoryRun {
            kind: "critical".to_owned(),
            slot: None,
            ..run.clone()
        };
        assert_eq!(run_slot(&critical).as_deref(), Some("critical"));
        let none = GateHistoryRun { slot: None, ..run };
        assert_eq!(run_slot(&none), None);
    }

    #[test]
    fn gate_tab_status_waits_on_a_run_history_still_shows_running() {
        let still = GateHistoryRun {
            started: Some(key(4100).1),
            running: true,
            held_seconds: None,
            status: None,
            ..history_run(4100, GateRunState::Running, 0)
        };
        let ended = GateTabStatus::Ended {
            result: None,
            held_seconds: None,
            status: None,
        };
        assert_eq!(
            status_of(
                key(4100),
                Some(&idle()),
                true,
                &[],
                std::slice::from_ref(&still)
            ),
            ended,
            "an open run still running has no result yet"
        );
        let unrecorded_live = GateHistoryRun {
            state: GateRunState::Unrecorded,
            ..still
        };
        assert_eq!(
            status_of(key(4100), Some(&idle()), true, &[unrecorded_live], &[]),
            ended,
            "a run whose gate is still live has no result yet"
        );
    }

    #[test]
    fn gate_tab_status_is_unknown_without_gate_state() {
        assert_eq!(
            status_of(key(4100), None, true, &[failed_run(4100, 0)], &[]),
            GateTabStatus::Unknown
        );
        assert_eq!(
            status_of(key(4100), None, true, &[], &[]),
            GateTabStatus::Unknown
        );
    }

    #[test]
    fn gate_claim_memory_keeps_a_finished_claim() {
        let mut claims = GateClaims::default();
        let mut live = state(vec![pool(
            GateSlotKind::Light,
            2,
            vec![busy(1, logged(4100)), busy(0, claim(4200))],
        )]);
        live.remote = Some(protocol::GateRemotePool {
            count: 1,
            problem: None,
            name: None,
            slots: vec![busy(0, logged(4300))],
            hold: None,
            held_back: Vec::new(),
            own_slots: None,
        });
        claims.remember(&live);
        claims.remember(&state(vec![pool(GateSlotKind::Light, 2, vec![])]));
        let seen = claims
            .get(key(4100), None)
            .expect("the finished claim is kept");
        assert_eq!(seen.slot, "light 1");
        assert_eq!(seen.claim, logged(4100));
        assert_eq!(
            claims.get(key(4300), None).map(|seen| seen.slot.as_str()),
            Some("remote 0")
        );
        assert!(claims.get(key(4200), None).is_none(), "a claim with no log");
    }

    #[test]
    fn gate_claim_memory_drops_the_least_recently_seen_past_its_bound() {
        let mut claims = GateClaims::default();
        let bound = u32::try_from(CLAIM_MEMORY).expect("a small bound");
        let slots = (0..bound).map(|n| busy(n, logged(n))).collect();
        claims.remember(&state(vec![pool(GateSlotKind::Heavy, bound, slots)]));
        assert!(claims.get(key(0), None).is_some() && claims.get(key(bound - 1), None).is_some());
        claims.remember(&state(vec![pool(
            GateSlotKind::Heavy,
            2,
            vec![busy(0, logged(0)), busy(1, logged(9999))],
        )]));
        assert!(claims.get(key(0), None).is_some(), "seen again: newest");
        assert!(claims.get(key(9999), None).is_some(), "the new claim");
        assert!(
            claims.get(key(1), None).is_none(),
            "the least recently seen goes"
        );
        assert!(claims.get(key(2), None).is_some());
        assert_eq!(claims.seen.len(), CLAIM_MEMORY);
    }
}
