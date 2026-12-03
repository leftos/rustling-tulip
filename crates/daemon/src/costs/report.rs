//! The costs report, built from plain data: the share ledger's hours split
//! across each hour's usage weights, bucketed into local days, and summed into
//! the tiles, the 30 daily bars and the By repository, By day and By session
//! tables. Pure: the caller resolves every folder's repo and every
//! conversation's session first ([`ReportInput`]).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use agent_api::accounts::{AccountPrice, DispatchSpend, SpendRun, UsageWeight};
use chrono::{
    DateTime, Datelike as _, Days, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta,
    TimeZone, Utc,
};

pub(crate) use agent_api::accounts::{ShareLedger, UsageWeights};

/// The By repository row for share and weights no registered or git repo holds.
pub(crate) const NOT_MATCHED: &str = "Not matched to a repository";

/// The By session row for conversations no session names, and unweighted share.
pub(crate) const OTHER_SESSIONS: &str = "Other sessions";

/// Minutes in a day: how far [`first_valid`] looks for a day's start.
const MINUTES_IN_A_DAY: i64 = 24 * 60;

/// Local days in the Week tile and range.
const WEEK_DAYS: u32 = 7;

/// Local days in the Month tile and range, the bars and the By day table.
const MONTH_DAYS: u32 = 30;

/// The repo a working folder belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum RepoName {
    /// The registered repo's name, or the git repo's main checkout folder name.
    Matched(String),
    /// No registered or git repo holds the folder.
    Unmatched,
}

impl RepoName {
    /// The name a table shows: the repo's, or [`NOT_MATCHED`].
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Matched(name) => name,
            Self::Unmatched => NOT_MATCHED,
        }
    }
}

/// The session that names a conversation: its label, and its repo's name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionLabel {
    pub(crate) label: String,
    pub(crate) repo: Option<String>,
}

/// What a report is built from.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ReportInput {
    pub(crate) ledger: ShareLedger,
    pub(crate) weights: UsageWeights,
    /// The repo of every working folder the weights name.
    pub(crate) repos: HashMap<String, RepoName>,
    /// The session of each conversation a session names.
    pub(crate) sessions: HashMap<String, SessionLabel>,
    /// What dispatched runs spent at a provider billed by the token.
    pub(crate) dispatch: DispatchSpend,
    /// What another host's report already counted, by account identity:
    /// every hour inside one of an identity's spans leaves that identity's
    /// part out ([`hour_share`]), and an identity whose subscription was
    /// counted leaves its accounts and their subscriptions out.
    pub(crate) skip: BTreeMap<String, Skip>,
}

/// What another host's report counted for one account identity.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Skip {
    /// Whether that host counted the identity's subscription.
    pub(crate) subscription: bool,
    /// The spans of hours whose share that host counted: each the first and
    /// the last hour key (RFC 3339, the UTC hour's start), inclusive. A span
    /// with an edge that is no time covers nothing.
    pub(crate) spans: Vec<(String, String)>,
}

/// What a report counted for one account identity.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Counted {
    /// Whether the report counted the subscription of an account saved here
    /// with this identity.
    pub(crate) subscription: bool,
    /// The runs of hours whose share it counted for the identity, oldest
    /// first: each the first and the last hour key of the run, inclusive. A
    /// run breaks wherever a skipped span lies between two counted hours.
    pub(crate) spans: Vec<(String, String)>,
}

/// A share, an API figure and the dispatched runs' spend, in US dollars.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[expect(
    clippy::struct_field_names,
    reason = "the wire's names: each figure is in US dollars"
)]
pub(crate) struct Figures {
    pub(crate) share_usd: f64,
    pub(crate) api_usd: f64,
    pub(crate) dispatch_usd: f64,
}

/// One tile: a range's share and API figures, what the subscriptions cost
/// over its days (`None` for All), and whether it starts before counting did.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Tile {
    pub(crate) share_usd: f64,
    pub(crate) api_usd: f64,
    /// The dispatched runs' spend; not part of the share.
    pub(crate) dispatch_usd: f64,
    pub(crate) subscriptions_usd: Option<f64>,
    pub(crate) partly_counted: bool,
}

/// The four tiles: today, the 7 and 30 local days ending today, and every hour.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Tiles {
    pub(crate) today: Tile,
    pub(crate) week: Tile,
    pub(crate) month: Tile,
    pub(crate) all: Tile,
}

/// One local day's bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Bar {
    pub(crate) day: NaiveDate,
    pub(crate) share_usd: f64,
    pub(crate) api_usd: f64,
    pub(crate) dispatch_usd: f64,
}

/// One By repository row: the repo's figures today, over 7 and over 30 days.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RepoRow {
    pub(crate) repo: RepoName,
    /// The repo's name, or [`NOT_MATCHED`].
    pub(crate) label: String,
    pub(crate) today: Figures,
    pub(crate) week: Figures,
    pub(crate) month: Figures,
}

/// One By day row: a local day's figures and how many conversations spent in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DayRow {
    pub(crate) day: NaiveDate,
    pub(crate) share_usd: f64,
    pub(crate) api_usd: f64,
    pub(crate) dispatch_usd: f64,
    pub(crate) sessions: usize,
}

/// One By session row.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SessionRow {
    /// The session's label, or [`OTHER_SESSIONS`].
    pub(crate) label: String,
    pub(crate) repo: Option<String>,
    pub(crate) share_usd: f64,
    pub(crate) api_usd: f64,
}

/// The By session table for each of today, 7 days and 30 days.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct SessionLists {
    pub(crate) today: Vec<SessionRow>,
    pub(crate) week: Vec<SessionRow>,
    pub(crate) month: Vec<SessionRow>,
}

/// The costs report.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CostsReport {
    pub(crate) tiles: Tiles,
    /// The saved accounts' monthly prices over the days in the current UTC month.
    pub(crate) subscriptions_per_day_usd: f64,
    /// The 30 local days ending today, oldest first.
    pub(crate) bars: Vec<Bar>,
    /// Sorted by 30-day share, highest first, then name; [`NOT_MATCHED`] last.
    pub(crate) by_repository: Vec<RepoRow>,
    /// The 30 local days ending today, newest first.
    pub(crate) by_day: Vec<DayRow>,
    pub(crate) by_session: SessionLists,
    /// The price used per account; an account whose identity was skipped
    /// with its subscription is left out.
    pub(crate) accounts: Vec<AccountPrice>,
    /// Every non-empty account identity this report counted: the identity of
    /// every account in [`Self::accounts`], with its subscription flagged,
    /// and of every part of an hour's share not skipped, with the spans of
    /// those hours.
    pub(crate) counted: BTreeMap<String, Counted>,
    /// When counting began: the later of the share's and the weights' first
    /// hour; `None` while either has none.
    pub(crate) since: Option<DateTime<Utc>>,
    /// The name of the provider the dispatched runs' spend is at.
    pub(crate) dispatch_label: Option<String>,
}

/// The report on `input` for the local day `today` in `tz`.
pub(crate) fn build<Tz: TimeZone>(input: &ReportInput, today: NaiveDate, tz: &Tz) -> CostsReport {
    let slices = slices(input, tz);
    let spans = Spans::ending(today);
    let since = since(input);
    let accounts = kept_accounts(input);
    let per_day = subscriptions_per_day(&accounts, today, tz);
    let counting = Counting {
        since,
        earliest: earliest(input),
    };
    let days = per_day_totals(&slices);
    CostsReport {
        tiles: tiles(&slices, &spans, per_day, &counting, tz),
        subscriptions_per_day_usd: per_day,
        bars: bars(&days, today),
        by_repository: by_repository(&slices, &spans),
        by_day: by_day(&days, today),
        by_session: SessionLists {
            today: by_session(&slices, spans.today, &input.sessions),
            week: by_session(&slices, spans.week, &input.sessions),
            month: by_session(&slices, spans.month, &input.sessions),
        },
        counted: counted(input, &accounts),
        accounts,
        since,
        dispatch_label: input.dispatch.label.clone(),
    }
}

/// One hour's share and API figure for one conversation (`None`: share no
/// weight claimed) in one repo, on the local day the hour starts in; or one
/// dispatched run's spend in its repo on the local day it started.
struct Slice<'a> {
    day: NaiveDate,
    repo: RepoName,
    conversation: Option<&'a str>,
    share: f64,
    api: f64,
    /// A dispatched run's spend; 0 on a slice of an hour.
    dispatch: f64,
}

impl Figures {
    fn add(&mut self, slice: &Slice<'_>) {
        self.share_usd += slice.share;
        self.api_usd += slice.api;
        self.dispatch_usd += slice.dispatch;
    }
}

/// `days` local days ending on `last`.
#[derive(Clone, Copy)]
struct Span {
    first: NaiveDate,
    last: NaiveDate,
    days: u32,
}

impl Span {
    fn ending(last: NaiveDate, days: u32) -> Self {
        let first = last
            .checked_sub_days(Days::new(u64::from(days.saturating_sub(1))))
            .unwrap_or(NaiveDate::MIN);
        Self { first, last, days }
    }

    fn holds(self, day: NaiveDate) -> bool {
        self.first <= day && day <= self.last
    }
}

/// Today, and the 7 and 30 local days ending today.
struct Spans {
    today: Span,
    week: Span,
    month: Span,
}

impl Spans {
    fn ending(today: NaiveDate) -> Self {
        Self {
            today: Span::ending(today, 1),
            week: Span::ending(today, WEEK_DAYS),
            month: Span::ending(today, MONTH_DAYS),
        }
    }
}

/// When counting began ([`CostsReport::since`]), and the first hour either
/// source holds.
struct Counting {
    since: Option<DateTime<Utc>>,
    earliest: Option<DateTime<Utc>>,
}

impl Counting {
    /// Whether a range starting at `start` (`None`: the first hour either
    /// source holds) starts before counting did: before [`Self::since`], or
    /// at all while one source has data and the other none.
    fn partly(&self, start: Option<DateTime<Utc>>) -> bool {
        let Some(start) = start.or(self.earliest) else {
            return false;
        };
        self.since
            .map_or(self.earliest.is_some(), |since| start < since)
    }
}

/// The UTC instant an hour key (RFC 3339) names; `None` for a key that is no time.
fn parse_hour(hour: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(hour)
        .ok()
        .map(|start| start.with_timezone(&Utc))
}

fn first_hour<'a>(hours: impl Iterator<Item = &'a String>) -> Option<DateTime<Utc>> {
    hours.filter_map(|hour| parse_hour(hour)).min()
}

/// The later of the share's first hour and the weights' first hour.
fn since(input: &ReportInput) -> Option<DateTime<Utc>> {
    let share = first_hour(input.ledger.hours.keys())?;
    let weights = first_hour(input.weights.hours.keys())?;
    Some(share.max(weights))
}

/// The first hour either source holds.
fn earliest(input: &ReportInput) -> Option<DateTime<Utc>> {
    first_hour(input.ledger.hours.keys().chain(input.weights.hours.keys()))
}

/// Every hour's share split across its weights by weight; an hour with share
/// and no weight gives it to [`RepoName::Unmatched`] and no conversation.
fn slices<'a, Tz: TimeZone>(input: &'a ReportInput, tz: &Tz) -> Vec<Slice<'a>> {
    let hours: BTreeSet<&String> = input
        .ledger
        .hours
        .keys()
        .chain(input.weights.hours.keys())
        .collect();
    let mut out = Vec::new();
    for hour in hours {
        let Some(start) = parse_hour(hour) else {
            continue;
        };
        let day = start.with_timezone(tz).date_naive();
        let share = hour_share(input, hour);
        let weights = input.weights.hours.get(hour).map_or(&[][..], Vec::as_slice);
        split_hour(&input.repos, (day, share), weights, &mut out);
    }
    out.extend(
        input
            .dispatch
            .runs
            .iter()
            .filter(|run| run.usd > 0.0)
            .map(|run| dispatch_slice(run, tz)),
    );
    out
}

/// The share of `hour` the report counts: the ledger's total for it less the
/// part of each non-empty identity whose [`ReportInput::skip`] spans hold
/// it, never below 0.
fn hour_share(input: &ReportInput, hour: &str) -> f64 {
    let total = input.ledger.hours.get(hour).copied().unwrap_or_default();
    let Some(parts) = input.ledger.identity_hours.get(hour) else {
        return total;
    };
    let skipped: f64 = parts
        .iter()
        .filter(|(identity, _)| !identity.is_empty() && is_skipped(input, identity, hour))
        .map(|(_, usd)| *usd)
        .sum();
    (total - skipped).max(0.0)
}

/// The first and last hour of a span, as instants.
type Instants = (DateTime<Utc>, DateTime<Utc>);

/// The spans of `skip` whose edges both parse, as instants; a span with an
/// unparsable edge is left out, so it covers nothing.
fn parsed_spans(skip: &Skip) -> impl Iterator<Item = Instants> + '_ {
    skip.spans
        .iter()
        .filter_map(|(first, last)| Some((parse_hour(first)?, parse_hour(last)?)))
}

/// Whether one of the spans [`ReportInput::skip`] lists for `identity`
/// holds `hour`, edges included.
fn is_skipped(input: &ReportInput, identity: &str, hour: &str) -> bool {
    let Some(at) = parse_hour(hour) else {
        return false;
    };
    input
        .skip
        .get(identity)
        .is_some_and(|skip| parsed_spans(skip).any(|(first, last)| first <= at && at <= last))
}

/// The ledger's accounts but those whose non-empty identity has a
/// [`ReportInput::skip`] entry with [`Skip::subscription`] set.
fn kept_accounts(input: &ReportInput) -> Vec<AccountPrice> {
    input
        .ledger
        .accounts
        .iter()
        .filter(|account| {
            account.identity.is_empty()
                || !input
                    .skip
                    .get(&account.identity)
                    .is_some_and(|skip| skip.subscription)
        })
        .cloned()
        .collect()
}

/// [`CostsReport::counted`]: each non-empty identity of `accounts` with
/// [`Counted::subscription`] set, and each non-empty identity with counted
/// share (a part above 0 in an hour no skip span of it holds) with the spans
/// of those hours ([`counted_spans`]).
fn counted(input: &ReportInput, accounts: &[AccountPrice]) -> BTreeMap<String, Counted> {
    let mut counted: BTreeMap<String, Counted> = accounts
        .iter()
        .filter(|account| !account.identity.is_empty())
        .map(|account| {
            let counted = Counted {
                subscription: true,
                spans: Vec::new(),
            };
            (account.identity.clone(), counted)
        })
        .collect();
    for (identity, hours) in counted_hours(input) {
        let spans = counted_spans(hours, input.skip.get(identity));
        counted.entry(identity.to_owned()).or_default().spans = spans;
    }
    counted
}

/// Each non-empty identity's hours with a part above 0 that no skip span of
/// it holds, as instants with their keys; an hour key that is no time is left
/// out.
fn counted_hours(input: &ReportInput) -> BTreeMap<&str, Vec<(DateTime<Utc>, &str)>> {
    let mut hours: BTreeMap<&str, Vec<(DateTime<Utc>, &str)>> = BTreeMap::new();
    for (hour, parts) in &input.ledger.identity_hours {
        let Some(at) = parse_hour(hour) else {
            continue;
        };
        for (identity, usd) in parts {
            if *usd > 0.0 && !identity.is_empty() && !is_skipped(input, identity, hour) {
                hours.entry(identity).or_default().push((at, hour));
            }
        }
    }
    hours
}

/// The spans of an identity's counted `hours`: sorted, each run of them one
/// span from its first hour to its last, a run breaking where a span of
/// `skip` lies strictly between two consecutive counted hours.
fn counted_spans(
    mut hours: Vec<(DateTime<Utc>, &str)>,
    skip: Option<&Skip>,
) -> Vec<(String, String)> {
    hours.sort_unstable();
    let skipped: Vec<Instants> = skip
        .map(|skip| parsed_spans(skip).collect())
        .unwrap_or_default();
    let mut spans: Vec<(String, String)> = Vec::new();
    let mut previous: Option<DateTime<Utc>> = None;
    for (at, hour) in hours {
        let breaks = previous.is_none_or(|previous| {
            skipped
                .iter()
                .any(|&(first, last)| first <= last && previous < first && last < at)
        });
        match spans.last_mut() {
            Some(span) if !breaks => hour.clone_into(&mut span.1),
            _ => spans.push((hour.to_owned(), hour.to_owned())),
        }
        previous = Some(at);
    }
    spans
}

/// A dispatched run's slice: its local day, and the repo whose name is its
/// `repo` (none for an empty name).
fn dispatch_slice<'a, Tz: TimeZone>(run: &SpendRun, tz: &Tz) -> Slice<'a> {
    let repo = if run.repo.is_empty() {
        RepoName::Unmatched
    } else {
        RepoName::Matched(run.repo.clone())
    };
    Slice {
        day: run.at.with_timezone(tz).date_naive(),
        repo,
        conversation: None,
        share: 0.0,
        api: 0.0,
        dispatch: run.usd,
    }
}

/// One hour's `(day, share)` split across its `weights` into `out`.
fn split_hour<'a>(
    repos: &HashMap<String, RepoName>,
    (day, share): (NaiveDate, f64),
    weights: &'a [UsageWeight],
    out: &mut Vec<Slice<'a>>,
) {
    let total: f64 = weights.iter().map(|weight| weight.usd).sum();
    let split = total > 0.0;
    for weight in weights {
        out.push(Slice {
            day,
            repo: repos
                .get(&weight.cwd)
                .cloned()
                .unwrap_or(RepoName::Unmatched),
            conversation: Some(&weight.conversation),
            share: if split {
                share * weight.usd / total
            } else {
                0.0
            },
            api: weight.usd,
            dispatch: 0.0,
        });
    }
    if !split && share.abs() > 0.0 {
        out.push(Slice {
            day,
            repo: RepoName::Unmatched,
            conversation: None,
            share,
            api: 0.0,
            dispatch: 0.0,
        });
    }
}

/// The saved accounts' monthly prices over the days in the UTC month that
/// holds local midnight of `today`.
fn subscriptions_per_day<Tz: TimeZone>(
    accounts: &[AccountPrice],
    today: NaiveDate,
    tz: &Tz,
) -> f64 {
    let month = midnight_utc(today, tz).date_naive();
    let days = (28..=31)
        .rev()
        .find(|day| NaiveDate::from_ymd_opt(month.year(), month.month(), *day).is_some())
        .unwrap_or(30);
    accounts
        .iter()
        .map(|account| account.price_usd)
        .sum::<f64>()
        / f64::from(days)
}

/// The UTC instant `day` starts at in `tz`: local midnight, or the first
/// valid local time after it when the zone skips midnight ([`first_valid`]).
fn midnight_utc<Tz: TimeZone>(day: NaiveDate, tz: &Tz) -> DateTime<Utc> {
    first_valid(day, |local| {
        tz.from_local_datetime(&local)
            .map(|at| at.with_timezone(&Utc))
    })
}

/// The UTC instant of the first local time on `day`, from midnight on by the
/// minute, that `at` resolves (the earlier of two when it repeats); UTC
/// midnight when no minute of the day resolves.
fn first_valid(
    day: NaiveDate,
    at: impl Fn(NaiveDateTime) -> LocalResult<DateTime<Utc>>,
) -> DateTime<Utc> {
    let midnight = day.and_time(NaiveTime::MIN);
    (0..MINUTES_IN_A_DAY)
        .filter_map(|minute| midnight.checked_add_signed(TimeDelta::minutes(minute)))
        .find_map(|local| at(local).earliest())
        .unwrap_or_else(|| midnight.and_utc())
}

fn sum(slices: &[Slice<'_>], span: Option<Span>) -> Figures {
    let mut figures = Figures::default();
    for slice in slices {
        if span.is_none_or(|span| span.holds(slice.day)) {
            figures.add(slice);
        }
    }
    figures
}

fn tiles<Tz: TimeZone>(
    slices: &[Slice<'_>],
    spans: &Spans,
    per_day: f64,
    counting: &Counting,
    tz: &Tz,
) -> Tiles {
    let tile = |span: Option<Span>| {
        let figures = sum(slices, span);
        Tile {
            share_usd: figures.share_usd,
            api_usd: figures.api_usd,
            dispatch_usd: figures.dispatch_usd,
            subscriptions_usd: span.map(|span| per_day * f64::from(span.days)),
            partly_counted: counting.partly(span.map(|span| midnight_utc(span.first, tz))),
        }
    };
    Tiles {
        today: tile(Some(spans.today)),
        week: tile(Some(spans.week)),
        month: tile(Some(spans.month)),
        all: tile(None),
    }
}

/// A local day's figures and the conversations that spent in it.
#[derive(Default)]
struct DayTotal<'a> {
    figures: Figures,
    conversations: BTreeSet<&'a str>,
}

fn per_day_totals<'a>(slices: &[Slice<'a>]) -> BTreeMap<NaiveDate, DayTotal<'a>> {
    let mut days: BTreeMap<NaiveDate, DayTotal<'a>> = BTreeMap::new();
    for slice in slices {
        let total = days.entry(slice.day).or_default();
        total.figures.add(slice);
        total.conversations.extend(slice.conversation);
    }
    days
}

/// The 30 local days ending `today`, newest first.
fn month_days(today: NaiveDate) -> impl Iterator<Item = NaiveDate> {
    (0..u64::from(MONTH_DAYS)).filter_map(move |back| today.checked_sub_days(Days::new(back)))
}

fn bars(days: &BTreeMap<NaiveDate, DayTotal<'_>>, today: NaiveDate) -> Vec<Bar> {
    let mut bars: Vec<Bar> = month_days(today)
        .map(|day| {
            let figures = days
                .get(&day)
                .map(|total| total.figures)
                .unwrap_or_default();
            Bar {
                day,
                share_usd: figures.share_usd,
                api_usd: figures.api_usd,
                dispatch_usd: figures.dispatch_usd,
            }
        })
        .collect();
    bars.reverse();
    bars
}

fn by_day(days: &BTreeMap<NaiveDate, DayTotal<'_>>, today: NaiveDate) -> Vec<DayRow> {
    month_days(today)
        .map(|day| {
            let total = days.get(&day);
            let figures = total.map(|total| total.figures).unwrap_or_default();
            DayRow {
                day,
                share_usd: figures.share_usd,
                api_usd: figures.api_usd,
                dispatch_usd: figures.dispatch_usd,
                sessions: total.map_or(0, |total| total.conversations.len()),
            }
        })
        .collect()
}

fn by_repository(slices: &[Slice<'_>], spans: &Spans) -> Vec<RepoRow> {
    let mut rows: BTreeMap<&RepoName, RepoRow> = BTreeMap::new();
    for slice in slices.iter().filter(|slice| spans.month.holds(slice.day)) {
        let row = rows.entry(&slice.repo).or_insert_with(|| RepoRow {
            repo: slice.repo.clone(),
            label: slice.repo.label().to_owned(),
            today: Figures::default(),
            week: Figures::default(),
            month: Figures::default(),
        });
        row.month.add(slice);
        if spans.week.holds(slice.day) {
            row.week.add(slice);
        }
        if spans.today.holds(slice.day) {
            row.today.add(slice);
        }
    }
    let mut rows: Vec<RepoRow> = rows.into_values().collect();
    rows.sort_by(repo_order);
    rows
}

/// By 30-day share, highest first, then name, with [`RepoName::Unmatched`] last.
fn repo_order(a: &RepoRow, b: &RepoRow) -> Ordering {
    let unmatched = |row: &RepoRow| row.repo == RepoName::Unmatched;
    unmatched(a)
        .cmp(&unmatched(b))
        .then_with(|| b.month.share_usd.total_cmp(&a.month.share_usd))
        .then_with(|| a.label.cmp(&b.label))
}

/// A row per conversation `sessions` names, by share, highest first, then
/// label; everything else but dispatched runs folded into one
/// [`OTHER_SESSIONS`] row, last.
fn by_session(
    slices: &[Slice<'_>],
    span: Span,
    sessions: &HashMap<String, SessionLabel>,
) -> Vec<SessionRow> {
    let mut known: BTreeMap<&str, SessionRow> = BTreeMap::new();
    let mut other: Option<Figures> = None;
    let hours = slices.iter().filter(|slice| slice.dispatch <= 0.0);
    for slice in hours.filter(|slice| span.holds(slice.day)) {
        let named = slice
            .conversation
            .and_then(|conversation| Some((conversation, sessions.get(conversation)?)));
        let Some((conversation, session)) = named else {
            other.get_or_insert_default().add(slice);
            continue;
        };
        let row = known.entry(conversation).or_insert_with(|| SessionRow {
            label: session.label.clone(),
            repo: session.repo.clone(),
            share_usd: 0.0,
            api_usd: 0.0,
        });
        row.share_usd += slice.share;
        row.api_usd += slice.api;
    }
    let mut rows: Vec<SessionRow> = known.into_values().collect();
    rows.sort_by(|a, b| {
        b.share_usd
            .total_cmp(&a.share_usd)
            .then_with(|| a.label.cmp(&b.label))
    });
    rows.extend(other.map(|figures| SessionRow {
        label: OTHER_SESSIONS.to_owned(),
        repo: None,
        share_usd: figures.share_usd,
        api_usd: figures.api_usd,
    }));
    rows
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    /// The local day the tests run on.
    const TODAY: &str = "2026-11-20";

    /// Pacific standard time: local midnight is 08:00 UTC.
    fn tz() -> FixedOffset {
        FixedOffset::west_opt(8 * 3600).expect("the offset is valid")
    }

    fn day(text: &str) -> NaiveDate {
        text.parse().expect("the test's date parses")
    }

    fn today() -> NaiveDate {
        day(TODAY)
    }

    /// `back` days before today.
    fn before(back: u64) -> NaiveDate {
        today()
            .checked_sub_days(Days::new(back))
            .expect("the date is in range")
    }

    /// The UTC hour key of local noon on `day` (20:00 UTC).
    fn noon(day: NaiveDate) -> String {
        format!("{day}T20:00:00Z")
    }

    /// Input whose folders `C:/a` and `C:/b` are the repos `alpha` and
    /// `beta`, and whose conversations `c1` and `c2` are the sessions
    /// `one` (alpha) and `two` (beta).
    fn input() -> ReportInput {
        let mut input = ReportInput::default();
        for (cwd, repo) in [("C:/a", "alpha"), ("C:/b", "beta"), ("C:/g", "gamma")] {
            input
                .repos
                .insert(cwd.to_owned(), RepoName::Matched(repo.to_owned()));
        }
        for (conversation, label, repo) in [("c1", "one", "alpha"), ("c2", "two", "beta")] {
            input.sessions.insert(
                conversation.to_owned(),
                SessionLabel {
                    label: label.to_owned(),
                    repo: Some(repo.to_owned()),
                },
            );
        }
        input
    }

    fn share(input: &mut ReportInput, hour: &str, usd: f64) {
        *input.ledger.hours.entry(hour.to_owned()).or_default() += usd;
    }

    fn weight(input: &mut ReportInput, hour: &str, cwd: &str, conversation: &str, usd: f64) {
        input
            .weights
            .hours
            .entry(hour.to_owned())
            .or_default()
            .push(UsageWeight {
                cwd: cwd.to_owned(),
                conversation: conversation.to_owned(),
                usd,
            });
    }

    fn price(input: &mut ReportInput, key: &str, price_usd: f64) {
        price_as(input, key, price_usd, "");
    }

    fn price_as(input: &mut ReportInput, key: &str, price_usd: f64, identity: &str) {
        input.ledger.accounts.push(AccountPrice {
            key: key.to_owned(),
            price_usd,
            identity: identity.to_owned(),
        });
    }

    /// `identity`'s part of `hour`'s share.
    fn part(input: &mut ReportInput, hour: &str, identity: &str, usd: f64) {
        input
            .ledger
            .identity_hours
            .entry(hour.to_owned())
            .or_default()
            .insert(identity.to_owned(), usd);
    }

    /// Leaves `identity`'s part of every hour inside one of `spans` out, and
    /// its subscription too when `subscription` is set.
    fn skip(input: &mut ReportInput, identity: &str, subscription: bool, spans: &[(&str, &str)]) {
        let skip = input.skip.entry(identity.to_owned()).or_default();
        skip.subscription |= subscription;
        skip.spans.extend(
            spans
                .iter()
                .map(|(first, last)| ((*first).to_owned(), (*last).to_owned())),
        );
    }

    type CountedEntry<'a> = (&'a str, bool, &'a [(&'a str, &'a str)]);

    fn counted(entries: &[CountedEntry<'_>]) -> BTreeMap<String, Counted> {
        entries
            .iter()
            .map(|(identity, subscription, spans)| {
                let spans = spans
                    .iter()
                    .map(|(first, last)| ((*first).to_owned(), (*last).to_owned()))
                    .collect();
                let counted = Counted {
                    subscription: *subscription,
                    spans,
                };
                ((*identity).to_owned(), counted)
            })
            .collect()
    }

    /// The UTC hour key `offset` hours after 08:00 UTC today, the start of
    /// today's local day at -08:00.
    fn hour_at(offset: u32) -> String {
        format!("{}T{:02}:00:00Z", today(), 8 + offset)
    }

    fn run(input: &mut ReportInput, repo: &str, at: &str, usd: f64) {
        input.dispatch.label = Some("Provider".to_owned());
        input.dispatch.runs.push(SpendRun {
            repo: repo.to_owned(),
            at: at.parse().expect("the test's time parses"),
            usd,
        });
    }

    fn report(input: &ReportInput) -> CostsReport {
        build(input, today(), &tz())
    }

    #[track_caller]
    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn labels(rows: &[RepoRow]) -> Vec<&str> {
        rows.iter().map(|row| row.label.as_str()).collect()
    }

    fn session_labels(rows: &[SessionRow]) -> Vec<&str> {
        rows.iter().map(|row| row.label.as_str()).collect()
    }

    #[test]
    fn an_hours_share_splits_by_weight() {
        let mut input = input();
        let hour = noon(today());
        share(&mut input, &hour, 10.0);
        weight(&mut input, &hour, "C:/a", "c1", 3.0);
        weight(&mut input, &hour, "C:/b", "c2", 1.0);

        let report = report(&input);

        assert_eq!(labels(&report.by_repository), ["alpha", "beta"]);
        close(report.by_repository[0].today.share_usd, 7.5);
        close(report.by_repository[1].today.share_usd, 2.5);
        let sessions = &report.by_session.today;
        assert_eq!(session_labels(sessions), ["one", "two"]);
        close(sessions[0].share_usd, 7.5);
        close(sessions[1].share_usd, 2.5);
        assert_eq!(sessions[0].repo.as_deref(), Some("alpha"));
    }

    #[test]
    fn an_hour_inside_a_skip_span_loses_that_identitys_part() {
        let mut input = input();
        let (h0, h3, h10) = (hour_at(0), hour_at(3), hour_at(10));
        share(&mut input, &h3, 3.0);
        part(&mut input, &h3, "a", 2.0);
        part(&mut input, &h3, "b", 1.0);
        skip(&mut input, "a", false, &[(&h0, &h10)]);

        let report = report(&input);

        close(report.tiles.today.share_usd, 1.0);
        close(report.by_day[0].share_usd, 1.0);
    }

    #[test]
    fn an_hour_outside_every_span_keeps_its_part() {
        let mut input = input();
        let (h0, h10, h12) = (hour_at(0), hour_at(10), hour_at(12));
        share(&mut input, &h12, 1.5);
        part(&mut input, &h12, "a", 1.5);
        skip(&mut input, "a", false, &[(&h0, &h10)]);

        let report = report(&input);

        close(report.tiles.today.share_usd, 1.5);
        close(report.by_day[0].share_usd, 1.5);
    }

    #[test]
    fn a_skip_larger_than_the_hour_leaves_nothing_not_less() {
        let mut input = input();
        let hour = noon(today());
        share(&mut input, &hour, 1.0);
        part(&mut input, &hour, "a", 1.25);
        skip(&mut input, "a", false, &[(&hour, &hour)]);

        let report = report(&input);

        assert_eq!(report.tiles.today.share_usd, 0.0);
        assert_eq!(report.by_day[0].share_usd, 0.0);
    }

    #[test]
    fn an_hour_without_identities_is_never_skipped() {
        let mut input = input();
        let hour = noon(today());
        share(&mut input, &hour, 2.0);
        skip(&mut input, "a", false, &[(&hour, &hour)]);

        let report = report(&input);

        close(report.tiles.today.share_usd, 2.0);
    }

    /// The keys of the accounts `report` kept.
    fn account_keys(report: &CostsReport) -> Vec<&str> {
        report
            .accounts
            .iter()
            .map(|account| account.key.as_str())
            .collect()
    }

    #[test]
    fn a_listed_identity_without_the_subscription_flag_keeps_its_subscription() {
        let mut input = input();
        let hour = noon(today());
        price_as(&mut input, "1", 200.0, "u-x");
        skip(&mut input, "u-x", false, &[(&hour, &hour)]);

        let report = report(&input);

        // Local midnight of 20 November at -08:00 is in November UTC: 30 days.
        close(report.subscriptions_per_day_usd, 200.0 / 30.0);
        assert_eq!(account_keys(&report), ["1"]);
    }

    #[test]
    fn a_skip_with_the_subscription_flag_drops_it() {
        let mut input = input();
        price_as(&mut input, "1", 200.0, "u-x");
        skip(&mut input, "u-x", true, &[]);

        let report = report(&input);

        assert_eq!(report.subscriptions_per_day_usd, 0.0);
        assert!(report.accounts.is_empty(), "{:?}", report.accounts);
    }

    /// Accounts `a` ($200), `c` ($20, no hours) and one with no identity
    /// ($20); `a` holds part of the hours h1, h2 and h5, `x` (no longer
    /// saved) of h2. Each hour's total is the sum of its parts.
    fn identities_input() -> ReportInput {
        let mut input = input();
        price_as(&mut input, "1", 200.0, "a");
        price_as(&mut input, "2", 20.0, "c");
        price_as(&mut input, "3", 20.0, "");
        for (offset, identity, usd) in [(1, "a", 1.0), (2, "a", 0.5), (2, "x", 0.3), (5, "a", 0.2)]
        {
            share(&mut input, &hour_at(offset), usd);
            part(&mut input, &hour_at(offset), identity, usd);
        }
        input
    }

    #[test]
    fn counted_flags_saved_identities_and_spans_their_hours() {
        let input = identities_input();
        let (h1, h2, h5) = (hour_at(1), hour_at(2), hour_at(5));

        let report = report(&input);

        assert_eq!(
            report.counted,
            counted(&[
                ("a", true, &[(&h1, &h5)]),
                ("c", true, &[]),
                ("x", false, &[(&h2, &h2)])
            ])
        );
        close(report.tiles.today.share_usd, 2.0);
    }

    #[test]
    fn counted_spans_break_around_a_skipped_span() {
        let mut input = identities_input();
        let (h1, h2, h3, h5) = (hour_at(1), hour_at(2), hour_at(3), hour_at(5));
        skip(&mut input, "a", false, &[(&h2, &h3)]);

        let report = report(&input);

        assert_eq!(
            report.counted,
            counted(&[
                ("a", true, &[(&h1, &h1), (&h5, &h5)]),
                ("c", true, &[]),
                ("x", false, &[(&h2, &h2)]),
            ])
        );
        // a's 0.5 at h2 is skipped; h1's 1.0, h2's 0.3 for x and h5's 0.2 stay.
        close(report.tiles.today.share_usd, 1.5);
        close(report.subscriptions_per_day_usd, 240.0 / 30.0);
    }

    #[test]
    fn a_span_with_an_unparsable_edge_covers_nothing() {
        let mut input = input();
        let (h0, h3, h10) = (hour_at(0), hour_at(3), hour_at(10));
        share(&mut input, &h3, 2.0);
        part(&mut input, &h3, "a", 2.0);
        skip(
            &mut input,
            "a",
            false,
            &[("not an hour", &h10), (&h0, "not an hour")],
        );

        let report = report(&input);

        close(report.tiles.today.share_usd, 2.0);
        assert_eq!(report.counted, counted(&[("a", false, &[(&h3, &h3)])]));
    }

    #[test]
    fn an_hour_without_weights_goes_to_not_matched_and_other_sessions() {
        let mut input = input();
        share(&mut input, &noon(today()), 4.0);

        let report = report(&input);

        assert_eq!(labels(&report.by_repository), [NOT_MATCHED]);
        assert_eq!(report.by_repository[0].repo, RepoName::Unmatched);
        close(report.by_repository[0].today.share_usd, 4.0);
        let sessions = &report.by_session.today;
        assert_eq!(session_labels(sessions), [OTHER_SESSIONS]);
        assert_eq!(sessions[0].repo, None);
        close(sessions[0].share_usd, 4.0);
    }

    #[test]
    fn api_is_the_weight_sum_even_without_share() {
        let mut input = input();
        let hour = noon(today());
        weight(&mut input, &hour, "C:/a", "c1", 2.0);
        weight(&mut input, &hour, "C:/b", "c2", 3.0);

        let report = report(&input);

        close(report.tiles.today.api_usd, 5.0);
        close(report.tiles.today.share_usd, 0.0);
        close(
            report.by_repository[0].today.api_usd + report.by_repository[1].today.api_usd,
            5.0,
        );
        let alpha = report
            .by_repository
            .iter()
            .find(|row| row.label == "alpha")
            .expect("alpha has a row");
        close(alpha.today.api_usd, 2.0);
    }

    #[test]
    fn an_hour_counts_in_the_local_day_of_its_start() {
        let mut input = input();
        // 23:00 on the 19th local, and 00:00 on the 20th local.
        share(&mut input, "2026-11-20T07:00:00Z", 1.0);
        share(&mut input, "2026-11-20T08:00:00Z", 2.0);

        let report = report(&input);

        assert_eq!(report.by_day[0].day, today());
        close(report.by_day[0].share_usd, 2.0);
        assert_eq!(report.by_day[1].day, before(1));
        close(report.by_day[1].share_usd, 1.0);
        close(report.tiles.today.share_usd, 2.0);
    }

    #[test]
    fn tiles_cover_today_7_and_30_days_and_all() {
        let mut input = input();
        for (back, usd) in [(0, 1.0), (6, 2.0), (7, 4.0), (29, 8.0), (30, 16.0)] {
            share(&mut input, &noon(before(back)), usd);
        }

        let tiles = report(&input).tiles;

        close(tiles.today.share_usd, 1.0);
        close(tiles.week.share_usd, 3.0);
        close(tiles.month.share_usd, 15.0);
        close(tiles.all.share_usd, 31.0);
    }

    #[test]
    fn subscriptions_per_day_divides_by_the_utc_month() {
        let mut input = input();
        price(&mut input, "1", 200.0);
        price(&mut input, "2", 100.0);
        // At +14:00, local midnight of 1 December is 10:00 on 30 November UTC:
        // November's 30 days, not December's 31.
        let east = FixedOffset::east_opt(14 * 3600).expect("the offset is valid");

        let report = build(&input, day("2026-12-01"), &east);

        close(report.subscriptions_per_day_usd, 10.0);
        assert_eq!(report.tiles.today.subscriptions_usd, Some(10.0));
        assert_eq!(report.tiles.week.subscriptions_usd, Some(70.0));
        assert_eq!(report.tiles.month.subscriptions_usd, Some(300.0));
    }

    #[test]
    fn the_all_tile_has_no_subscriptions_figure() {
        let mut input = input();
        price(&mut input, "1", 200.0);
        share(&mut input, &noon(today()), 1.0);

        let tiles = report(&input).tiles;

        assert_eq!(tiles.all.subscriptions_usd, None);
        assert!(tiles.today.subscriptions_usd.is_some());
    }

    #[test]
    fn bars_are_30_days_oldest_first_ending_today() {
        let mut input = input();
        share(&mut input, &noon(today()), 1.0);
        share(&mut input, &noon(before(29)), 2.0);
        weight(&mut input, &noon(before(29)), "C:/a", "c1", 5.0);

        let bars = report(&input).bars;

        assert_eq!(bars.len(), 30);
        assert_eq!(bars[0].day, before(29));
        close(bars[0].share_usd, 2.0);
        close(bars[0].api_usd, 5.0);
        assert_eq!(bars[29].day, today());
        close(bars[29].share_usd, 1.0);
        assert!(bars.windows(2).all(|pair| pair[0].day < pair[1].day));
    }

    #[test]
    fn by_repository_sorts_by_month_share_with_not_matched_last() {
        let mut input = input();
        share(&mut input, &noon(before(1)), 100.0);
        let hour = noon(before(2));
        share(&mut input, &hour, 19.0);
        weight(&mut input, &hour, "C:/a", "c1", 5.0);
        weight(&mut input, &hour, "C:/b", "c2", 9.0);
        weight(&mut input, &hour, "C:/g", "c3", 5.0);

        let rows = report(&input).by_repository;

        assert_eq!(labels(&rows), ["beta", "alpha", "gamma", NOT_MATCHED]);
        close(rows[0].month.share_usd, 9.0);
        close(rows[3].month.share_usd, 100.0);
    }

    #[test]
    fn by_day_counts_distinct_conversations() {
        let mut input = input();
        weight(&mut input, &noon(today()), "C:/a", "c1", 1.0);
        weight(&mut input, &noon(today()), "C:/b", "c2", 1.0);
        weight(&mut input, "2026-11-20T21:00:00Z", "C:/a", "c1", 1.0);
        share(&mut input, "2026-11-20T22:00:00Z", 3.0);
        weight(&mut input, &noon(before(3)), "C:/a", "c1", 1.0);

        let days = report(&input).by_day;

        assert_eq!(days.len(), 30);
        assert_eq!(days[0].day, today());
        assert_eq!(days[0].sessions, 2);
        assert_eq!(days[3].sessions, 1);
        assert_eq!(days[1].sessions, 0);
        assert_eq!(days[29].day, before(29));
    }

    #[test]
    fn unknown_conversations_fold_into_other_sessions() {
        let mut input = input();
        let hour = noon(today());
        share(&mut input, &hour, 8.0);
        weight(&mut input, &hour, "C:/a", "c1", 1.0);
        weight(&mut input, &hour, "C:/a", "c9", 3.0);
        share(&mut input, &noon(before(1)), 5.0);

        let month = report(&input).by_session.month;

        assert_eq!(session_labels(&month), ["one", OTHER_SESSIONS]);
        let other = &month[1];
        assert_eq!(other.repo, None);
        close(other.share_usd, 6.0 + 5.0);
        close(other.api_usd, 3.0);
        close(month[0].share_usd, 2.0);
    }

    #[test]
    fn partly_counted_when_a_range_starts_before_counting() {
        let mut input = input();
        share(&mut input, &noon(before(10)), 1.0);
        weight(&mut input, &noon(before(2)), "C:/a", "c1", 1.0);

        let report = report(&input);

        assert_eq!(
            report.since.map(|since| since.to_rfc3339()),
            Some("2026-11-18T20:00:00+00:00".to_owned())
        );
        assert!(!report.tiles.today.partly_counted);
        assert!(report.tiles.week.partly_counted);
        assert!(report.tiles.month.partly_counted);
        assert!(report.tiles.all.partly_counted);

        let mut share_only = self::input();
        share(&mut share_only, &noon(today()), 1.0);
        let report = super::build(&share_only, today(), &tz());
        assert_eq!(report.since, None);
        assert!(
            report.tiles.today.partly_counted,
            "no weights yet: nothing is fully counted"
        );
    }

    #[test]
    fn empty_inputs_give_zero_tiles_and_no_rows() {
        let report = report(&ReportInput::default());

        assert_eq!(
            report.tiles,
            Tiles {
                today: Tile {
                    subscriptions_usd: Some(0.0),
                    ..Tile::default()
                },
                week: Tile {
                    subscriptions_usd: Some(0.0),
                    ..Tile::default()
                },
                month: Tile {
                    subscriptions_usd: Some(0.0),
                    ..Tile::default()
                },
                all: Tile::default(),
            }
        );
        assert_eq!(report.by_repository, Vec::<RepoRow>::new());
        assert_eq!(report.by_session, SessionLists::default());
        assert_eq!(report.accounts, Vec::<AccountPrice>::new());
        assert_eq!(report.since, None);
        assert_eq!(report.bars.len(), 30);
        assert!(
            report
                .bars
                .iter()
                .all(|bar| bar.share_usd == 0.0 && bar.api_usd == 0.0)
        );
        assert_eq!(report.by_day.len(), 30);
        assert!(report.by_day.iter().all(|row| row.sessions == 0));
    }

    #[test]
    fn a_day_whose_midnight_is_skipped_starts_at_its_first_valid_time() {
        // A -03:00 zone whose clocks jump from 00:00 to 01:00 on TODAY. A
        // fixed offset cannot skip a time, so the helper is given the zone's
        // answers directly.
        let skipped = |local: chrono::NaiveDateTime| {
            if local.time() < NaiveTime::from_hms_opt(1, 0, 0).expect("the time is valid") {
                chrono::LocalResult::None
            } else {
                chrono::LocalResult::Single((local + chrono::TimeDelta::hours(3)).and_utc())
            }
        };

        let start = first_valid(today(), skipped);

        assert_eq!(start.to_rfc3339(), "2026-11-20T04:00:00+00:00");
    }

    #[test]
    fn report_figures_add_up() {
        let mut input = input();
        for back in [0, 3, 9, 29, 31] {
            let hour = noon(before(back));
            share(&mut input, &hour, 7.0);
            weight(&mut input, &hour, "C:/a", "c1", 2.0);
            weight(&mut input, &hour, "C:/z", "c9", 1.0);
        }
        share(&mut input, "2026-11-19T03:00:00Z", 4.0);

        let report = report(&input);

        let month = report.tiles.month;
        let by_repo: f64 = report
            .by_repository
            .iter()
            .map(|row| row.month.share_usd)
            .sum();
        close(by_repo, month.share_usd);
        let bars_share: f64 = report.bars.iter().map(|bar| bar.share_usd).sum();
        let bars_api: f64 = report.bars.iter().map(|bar| bar.api_usd).sum();
        close(bars_share, month.share_usd);
        close(bars_api, month.api_usd);
        let sessions: f64 = report
            .by_session
            .month
            .iter()
            .map(|row| row.share_usd)
            .sum();
        close(sessions, month.share_usd);
    }

    #[test]
    fn dispatch_spend_counts_by_local_day_and_repo() {
        let mut input = input();
        run(&mut input, "alpha", "2026-11-20T20:00:00Z", 0.5);
        // 23:30 on the 19th local.
        run(&mut input, "alpha", "2026-11-20T07:30:00Z", 0.25);
        run(&mut input, "beta", "2026-11-20T09:00:00Z", 1.0);

        let report = report(&input);

        assert_eq!(report.dispatch_label.as_deref(), Some("Provider"));
        close(report.tiles.today.dispatch_usd, 1.5);
        close(report.tiles.week.dispatch_usd, 1.75);
        close(report.tiles.today.share_usd, 0.0);
        assert_eq!(report.by_day[0].day, today());
        close(report.by_day[0].dispatch_usd, 1.5);
        close(report.by_day[1].dispatch_usd, 0.25);
        assert_eq!(report.by_day[0].sessions, 0, "a run is no conversation");
        close(report.bars[29].dispatch_usd, 1.5);
        close(report.bars[28].dispatch_usd, 0.25);
        let row = |label: &str| {
            report
                .by_repository
                .iter()
                .find(|row| row.label == label)
                .expect("the repo has a row")
                .clone()
        };
        assert_eq!(row("alpha").repo, RepoName::Matched("alpha".to_owned()));
        close(row("alpha").today.dispatch_usd, 0.5);
        close(row("alpha").week.dispatch_usd, 0.75);
        close(row("beta").today.dispatch_usd, 1.0);
        assert_eq!(report.by_session, SessionLists::default());
    }

    #[test]
    fn a_dispatch_repo_not_in_the_weights_gets_its_own_row() {
        let mut input = input();
        let hour = noon(today());
        share(&mut input, &hour, 10.0);
        weight(&mut input, &hour, "C:/a", "c1", 3.0);
        weight(&mut input, &hour, "C:/b", "c2", 1.0);
        share(&mut input, &noon(before(1)), 4.0);
        run(&mut input, "aardvark", &hour, 5.0);
        run(&mut input, "alpha", &hour, 2.0);

        let rows = report(&input).by_repository;

        assert_eq!(labels(&rows), ["alpha", "beta", "aardvark", NOT_MATCHED]);
        close(rows[0].month.share_usd, 7.5);
        close(rows[0].month.dispatch_usd, 2.0);
        close(rows[2].month.share_usd, 0.0);
        close(rows[2].month.dispatch_usd, 5.0);
        close(rows[3].month.dispatch_usd, 0.0);
    }

    #[test]
    fn subscriptions_percent_stays_share_only() {
        let mut input = input();
        price(&mut input, "1", 300.0);
        let hour = noon(today());
        share(&mut input, &hour, 5.0);
        weight(&mut input, &hour, "C:/a", "c1", 2.0);
        run(&mut input, "alpha", &hour, 40.0);

        let today = report(&input).tiles.today;

        close(today.share_usd, 5.0);
        close(today.api_usd, 2.0);
        close(today.dispatch_usd, 40.0);
        assert_eq!(today.subscriptions_usd, Some(10.0));
    }

    #[test]
    fn dispatch_figures_add_up() {
        let mut input = input();
        for (back, repo) in [
            (0, "alpha"),
            (3, "beta"),
            (9, "zeta"),
            (29, "alpha"),
            (31, "beta"),
        ] {
            let hour = noon(before(back));
            share(&mut input, &hour, 7.0);
            weight(&mut input, &hour, "C:/a", "c1", 2.0);
            run(&mut input, repo, &hour, 1.25);
            run(&mut input, "", &format!("{}T21:00:00Z", before(back)), 0.5);
        }

        let report = report(&input);

        let month = report.tiles.month.dispatch_usd;
        close(month, 4.0 * 1.75);
        close(report.tiles.all.dispatch_usd, 5.0 * 1.75);
        let by_repo: f64 = report
            .by_repository
            .iter()
            .map(|row| row.month.dispatch_usd)
            .sum();
        close(by_repo, month);
        let bars: f64 = report.bars.iter().map(|bar| bar.dispatch_usd).sum();
        close(bars, month);
        let days: f64 = report.by_day.iter().map(|row| row.dispatch_usd).sum();
        close(days, month);
        close(report.tiles.month.share_usd, 4.0 * 7.0);
    }
}
