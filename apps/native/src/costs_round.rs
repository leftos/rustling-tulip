//! The Costs tab's All hosts round, plain Rust with no GPUI: which host is
//! asked next and what it leaves out, which replies count, who is named as
//! not counted, and the sum of the reports that answered.
//!
//! A round asks This PC first, then each other connected host that lists
//! `costs` by host rank, one after another; each request after the first
//! carries the union of the earlier replies' `counted`, so no login's hours
//! are counted twice. [`crate::costs_view`] sends what a [`Step`] asks
//! and forwards the replies, closes, resets and refresh ticks.

use std::collections::{BTreeMap, VecDeque};

use chrono::NaiveDate;
use protocol::{
    CostsBar, CostsCounted, CostsDayRow, CostsFigures, CostsRepoRow, CostsReport,
    CostsSessionLists, CostsSessionRow, CostsTile, CostsTiles,
};

use crate::costs::OTHER_SESSIONS;
use crate::target::HostKey;

/// The refresh ticks a host has to answer its step before it is named as
/// not answering.
const STALL_TICKS: u8 = 2;

/// Why a host's costs are not in the sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// Connected, but its daemon does not list `costs`.
    NoCosts,
    /// It answered with no report.
    KeepsNone,
    /// It answered the request with an `Error`.
    Refused,
    /// It did not answer by the second refresh tick of its step.
    DidNotAnswer,
    /// Its connection closed while it was queued or waited on.
    WentOffline,
}

impl Reason {
    /// The reason as the not-counted line writes it.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Reason::NoCosts => "no costs",
            Reason::KeepsNone => "keeps no costs",
            Reason::Refused => "refused",
            Reason::DidNotAnswer => "did not answer",
            Reason::WentOffline => "went offline",
        }
    }
}

/// A finished round: the sum of the reports that answered (`None` when
/// none did) and each host not counted, with why, in the order they were
/// named.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Summed {
    pub report: Option<CostsReport>,
    pub not_counted: Vec<(HostKey, Reason)>,
}

/// What the view does next.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    /// Nothing: the event was not the round's, or the round still waits.
    Ignored,
    /// Ask `host` for its costs, leaving out `skip`; then tell the round
    /// the request's id with [`Round::asked`].
    Ask {
        host: HostKey,
        skip: Vec<CostsCounted>,
    },
    /// The round finished.
    Done(Box<Summed>),
}

/// The host a round waits on: its request's id once sent, and the refresh
/// ticks since it was asked.
#[derive(Debug)]
struct Waiting {
    host: HostKey,
    id: Option<String>,
    ticks: u8,
}

/// One round over the hosts fixed when it started.
#[derive(Debug)]
pub(crate) struct Round {
    /// Every host the round asks, in order.
    members: Vec<HostKey>,
    /// The hosts not asked yet, in order.
    queue: VecDeque<HostKey>,
    waiting: Option<Waiting>,
    /// The reports that answered, in round order.
    answered: Vec<CostsReport>,
    /// The union of the answered reports' `counted`.
    skip: Vec<CostsCounted>,
    not_counted: Vec<(HostKey, Reason)>,
}

impl Round {
    /// Starts a round asking `order` one after another, naming each of
    /// `no_feature` as keeping no costs feature; returns the round and its
    /// first step.
    pub(crate) fn start(order: Vec<HostKey>, no_feature: Vec<HostKey>) -> (Self, Step) {
        let mut round = Self {
            members: order.clone(),
            queue: order.into(),
            waiting: None,
            answered: Vec::new(),
            skip: Vec::new(),
            not_counted: no_feature
                .into_iter()
                .map(|host| (host, Reason::NoCosts))
                .collect(),
        };
        let step = round.next();
        (round, step)
    }

    /// The request to `host` that the last [`Step::Ask`] named went out
    /// as `id`.
    pub(crate) fn asked(&mut self, host: &HostKey, id: String) {
        if let Some(waiting) = self.waiting.as_mut()
            && waiting.host == *host
        {
            waiting.id = Some(id);
        }
    }

    /// `host` answered `id` with `report`: counted and added to the skip
    /// when it carries one, named when it does not.
    pub(crate) fn on_reply(
        &mut self,
        host: &HostKey,
        id: &str,
        report: Option<CostsReport>,
    ) -> Step {
        if !self.waits_on(host, id) {
            return Step::Ignored;
        }
        match report {
            Some(report) => {
                self.skip = union(&self.skip, &report.counted);
                self.answered.push(report);
                self.next()
            }
            None => self.give_up(Reason::KeepsNone),
        }
    }

    /// `host` refused `id`: it is named and the round moves on.
    pub(crate) fn on_refused(&mut self, host: &HostKey, id: &str) -> Step {
        if !self.waits_on(host, id) {
            return Step::Ignored;
        }
        self.give_up(Reason::Refused)
    }

    /// `host`'s connection closed: waited on or queued, it went offline;
    /// answered, its reply stays.
    pub(crate) fn host_closed(&mut self, host: &HostKey) -> Step {
        if self
            .waiting
            .as_ref()
            .is_some_and(|waiting| waiting.host == *host)
        {
            return self.give_up(Reason::WentOffline);
        }
        if let Some(at) = self.queue.iter().position(|queued| queued == host) {
            self.queue.remove(at);
            self.not_counted.push((host.clone(), Reason::WentOffline));
        }
        Step::Ignored
    }

    /// Whether `host`'s reset touches this round: it is one of the hosts
    /// the round asks, so the round must start again.
    pub(crate) fn host_reset(&self, host: &HostKey) -> bool {
        self.members.contains(host)
    }

    /// A refresh tick: the host waited on is named as not answering on the
    /// second tick of its step.
    pub(crate) fn tick(&mut self) -> Step {
        let Some(waiting) = self.waiting.as_mut() else {
            return Step::Ignored;
        };
        waiting.ticks = waiting.ticks.saturating_add(1);
        if waiting.ticks < STALL_TICKS {
            return Step::Ignored;
        }
        self.give_up(Reason::DidNotAnswer)
    }

    fn waits_on(&self, host: &HostKey, id: &str) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(|waiting| waiting.host == *host && waiting.id.as_deref() == Some(id))
    }

    /// Names the host waited on for `reason` and moves on.
    fn give_up(&mut self, reason: Reason) -> Step {
        if let Some(waiting) = self.waiting.take() {
            self.not_counted.push((waiting.host, reason));
        }
        self.next()
    }

    /// Asks the next queued host, This PC with an empty skip; with none
    /// left, the round is done.
    fn next(&mut self) -> Step {
        self.waiting = None;
        let Some(host) = self.queue.pop_front() else {
            return Step::Done(Box::new(Summed {
                report: (!self.answered.is_empty()).then(|| merge(&self.answered)),
                not_counted: self.not_counted.clone(),
            }));
        };
        self.waiting = Some(Waiting {
            host: host.clone(),
            id: None,
            ticks: 0,
        });
        let skip = if host == HostKey::Local {
            Vec::new()
        } else {
            self.skip.clone()
        };
        Step::Ask { host, skip }
    }
}

/// The not-counted line: `Not counted: <host> (<reason>), …`; `None` when
/// every host was counted.
pub(crate) fn not_counted_line(named: &[(String, Reason)]) -> Option<String> {
    if named.is_empty() {
        return None;
    }
    let parts: Vec<String> = named
        .iter()
        .map(|(name, reason)| format!("{name} ({})", reason.text()))
        .collect();
    Some(format!("Not counted: {}", parts.join(", ")))
}

/// `skip` with `counted` added, keyed by identity: a repeated identity's
/// subscription flags are or-ed and its spans joined; an identity with no
/// spans stays. Sorted by identity.
pub(crate) fn union(skip: &[CostsCounted], counted: &[CostsCounted]) -> Vec<CostsCounted> {
    let mut by_identity: BTreeMap<String, CostsCounted> = BTreeMap::new();
    for entry in skip.iter().chain(counted) {
        by_identity
            .entry(entry.identity.clone())
            .and_modify(|held| {
                held.subscription |= entry.subscription;
                held.spans.extend(entry.spans.iter().cloned());
            })
            .or_insert_with(|| entry.clone());
    }
    by_identity.into_values().collect()
}

/// One report summing `reports`, in round order.
pub(crate) fn merge(reports: &[CostsReport]) -> CostsReport {
    CostsReport {
        tiles: merge_tiles(reports),
        subscriptions_per_day_usd: reports
            .iter()
            .map(|report| report.subscriptions_per_day_usd)
            .sum(),
        bars: merge_bars(reports),
        by_repository: merge_repos(reports),
        by_day: merge_days(reports),
        by_session: CostsSessionLists {
            today: merge_sessions(
                reports
                    .iter()
                    .map(|report| report.by_session.today.as_slice()),
            ),
            week: merge_sessions(
                reports
                    .iter()
                    .map(|report| report.by_session.week.as_slice()),
            ),
            month: merge_sessions(
                reports
                    .iter()
                    .map(|report| report.by_session.month.as_slice()),
            ),
        },
        accounts: reports
            .iter()
            .flat_map(|report| report.accounts.iter().cloned())
            .collect(),
        counted: reports
            .iter()
            .fold(Vec::new(), |skip, report| union(&skip, &report.counted)),
        since: reports.iter().filter_map(|report| report.since).max(),
        dispatch_label: reports
            .iter()
            .find_map(|report| report.dispatch_label.clone()),
    }
}

fn zero_tile() -> CostsTile {
    CostsTile {
        share_usd: 0.0,
        api_usd: 0.0,
        dispatch_usd: 0.0,
        subscriptions_usd: None,
        partly_counted: false,
    }
}

fn merge_tiles(reports: &[CostsReport]) -> CostsTiles {
    let mut sum = CostsTiles {
        today: zero_tile(),
        week: zero_tile(),
        month: zero_tile(),
        all: zero_tile(),
    };
    for tiles in reports.iter().map(|report| &report.tiles) {
        add_tile(&mut sum.today, &tiles.today);
        add_tile(&mut sum.week, &tiles.week);
        add_tile(&mut sum.month, &tiles.month);
        add_tile(&mut sum.all, &tiles.all);
    }
    sum
}

/// Adds `tile` to `sum`; the subscriptions stay `None` only while both are.
fn add_tile(sum: &mut CostsTile, tile: &CostsTile) {
    sum.share_usd += tile.share_usd;
    sum.api_usd += tile.api_usd;
    sum.dispatch_usd += tile.dispatch_usd;
    sum.subscriptions_usd = match (sum.subscriptions_usd, tile.subscriptions_usd) {
        (None, None) => None,
        (held, added) => Some(held.unwrap_or_default() + added.unwrap_or_default()),
    };
    sum.partly_counted |= tile.partly_counted;
}

fn add_figures(sum: &mut CostsFigures, figures: &CostsFigures) {
    sum.share_usd += figures.share_usd;
    sum.api_usd += figures.api_usd;
    sum.dispatch_usd += figures.dispatch_usd;
}

/// The bars added per day, oldest first.
fn merge_bars(reports: &[CostsReport]) -> Vec<CostsBar> {
    let mut days: BTreeMap<NaiveDate, CostsBar> = BTreeMap::new();
    for bar in reports.iter().flat_map(|report| &report.bars) {
        days.entry(bar.day)
            .and_modify(|sum| {
                sum.share_usd += bar.share_usd;
                sum.api_usd += bar.api_usd;
                sum.dispatch_usd += bar.dispatch_usd;
            })
            .or_insert_with(|| bar.clone());
    }
    days.into_values().collect()
}

/// The By day rows added per day, newest first.
fn merge_days(reports: &[CostsReport]) -> Vec<CostsDayRow> {
    let mut days: BTreeMap<NaiveDate, CostsDayRow> = BTreeMap::new();
    for row in reports.iter().flat_map(|report| &report.by_day) {
        days.entry(row.day)
            .and_modify(|sum| {
                sum.share_usd += row.share_usd;
                sum.api_usd += row.api_usd;
                sum.dispatch_usd += row.dispatch_usd;
                sum.sessions += row.sessions;
            })
            .or_insert_with(|| row.clone());
    }
    days.into_values().rev().collect()
}

/// The By repository rows joined by label, sorted as the daemon sorts
/// them: by 30-day share, highest first, then label, the rows no
/// repository matched last.
fn merge_repos(reports: &[CostsReport]) -> Vec<CostsRepoRow> {
    let mut rows: Vec<CostsRepoRow> = Vec::new();
    for row in reports.iter().flat_map(|report| &report.by_repository) {
        match rows.iter_mut().find(|sum| sum.label == row.label) {
            Some(sum) => {
                add_figures(&mut sum.today, &row.today);
                add_figures(&mut sum.week, &row.week);
                add_figures(&mut sum.month, &row.month);
                sum.matched |= row.matched;
            }
            None => rows.push(row.clone()),
        }
    }
    rows.sort_by(|a, b| {
        b.matched
            .cmp(&a.matched)
            .then_with(|| b.month.share_usd.total_cmp(&a.month.share_usd))
            .then_with(|| a.label.cmp(&b.label))
    });
    rows
}

/// One range's By session rows from every host, not merged, sorted as the
/// daemon sorts them: by share, highest first, then label, the rows no
/// session names last.
fn merge_sessions<'a>(lists: impl Iterator<Item = &'a [CostsSessionRow]>) -> Vec<CostsSessionRow> {
    let mut rows: Vec<CostsSessionRow> = lists.flat_map(|list| list.iter().cloned()).collect();
    let other = |row: &CostsSessionRow| row.label == OTHER_SESSIONS;
    rows.sort_by(|a, b| {
        other(a)
            .cmp(&other(b))
            .then_with(|| b.share_usd.total_cmp(&a.share_usd))
            .then_with(|| a.label.cmp(&b.label))
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use protocol::CostsHourSpan;

    fn local() -> HostKey {
        HostKey::Local
    }

    fn remote(name: &str) -> HostKey {
        HostKey::Remote(name.to_owned())
    }

    fn counted(identity: &str, subscription: bool, spans: &[(&str, &str)]) -> CostsCounted {
        CostsCounted {
            identity: identity.to_owned(),
            subscription,
            spans: spans
                .iter()
                .map(|(first, last)| CostsHourSpan {
                    first: (*first).to_owned(),
                    last: (*last).to_owned(),
                })
                .collect(),
        }
    }

    fn tile(share_usd: f64, subscriptions_usd: Option<f64>) -> CostsTile {
        CostsTile {
            share_usd,
            api_usd: share_usd * 2.0,
            dispatch_usd: share_usd / 2.0,
            subscriptions_usd,
            partly_counted: false,
        }
    }

    fn figures(share_usd: f64) -> CostsFigures {
        CostsFigures {
            share_usd,
            api_usd: share_usd * 2.0,
            dispatch_usd: 0.0,
        }
    }

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap_or_default()
    }

    fn bar(on: &str, share_usd: f64) -> CostsBar {
        CostsBar {
            day: day(on),
            share_usd,
            api_usd: share_usd * 2.0,
            dispatch_usd: 0.0,
        }
    }

    fn day_row(on: &str, share_usd: f64, sessions: u32) -> CostsDayRow {
        CostsDayRow {
            day: day(on),
            share_usd,
            api_usd: share_usd * 2.0,
            dispatch_usd: 0.0,
            sessions,
        }
    }

    fn repo(label: &str, matched: bool, month: f64) -> CostsRepoRow {
        CostsRepoRow {
            label: label.to_owned(),
            matched,
            today: figures(month / 10.0),
            week: figures(month / 2.0),
            month: figures(month),
        }
    }

    fn session(label: &str, share_usd: f64) -> CostsSessionRow {
        CostsSessionRow {
            label: label.to_owned(),
            repo: None,
            share_usd,
            api_usd: share_usd * 2.0,
        }
    }

    /// A report with `share_usd` in every tile and `counted`.
    fn report(share_usd: f64, counted: Vec<CostsCounted>) -> CostsReport {
        CostsReport {
            tiles: CostsTiles {
                today: tile(share_usd, Some(10.0)),
                week: tile(share_usd, Some(70.0)),
                month: tile(share_usd, Some(300.0)),
                all: tile(share_usd, None),
            },
            subscriptions_per_day_usd: 10.0,
            bars: Vec::new(),
            by_repository: Vec::new(),
            by_day: Vec::new(),
            by_session: CostsSessionLists {
                today: Vec::new(),
                week: Vec::new(),
                month: Vec::new(),
            },
            accounts: Vec::new(),
            counted,
            since: None,
            dispatch_label: None,
        }
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }

    fn ask(host: HostKey, skip: Vec<CostsCounted>) -> Step {
        Step::Ask { host, skip }
    }

    /// A round over This PC and `others`, This PC asked as `l1` and
    /// answered with `first`; returns the round and the step after it.
    fn after_this_pc(others: &[&str], first: CostsReport) -> (Round, Step) {
        let mut order = vec![local()];
        order.extend(others.iter().map(|name| remote(name)));
        let (mut round, step) = Round::start(order, Vec::new());
        assert_eq!(
            step,
            ask(local(), Vec::new()),
            "This PC first, skipping nothing"
        );
        round.asked(&local(), "l1".to_owned());
        let step = round.on_reply(&local(), "l1", Some(first));
        (round, step)
    }

    #[test]
    fn second_host_skips_what_this_pc_counted() {
        let a = counted("a", true, &[("h1", "h3")]);
        let (_, step) = after_this_pc(&["b"], report(1.0, vec![a.clone()]));
        assert_eq!(step, ask(remote("b"), vec![a]));
    }

    #[test]
    fn third_host_skips_the_union_of_both() {
        let (mut round, step) = after_this_pc(
            &["b", "c"],
            report(1.0, vec![counted("a", false, &[("h1", "h1")])]),
        );
        assert_eq!(
            step,
            ask(remote("b"), vec![counted("a", false, &[("h1", "h1")])])
        );
        round.asked(&remote("b"), "b1".to_owned());
        let second = vec![counted("a", true, &[("h5", "h6")]), counted("z", true, &[])];
        let step = round.on_reply(&remote("b"), "b1", Some(report(2.0, second)));
        assert_eq!(
            step,
            ask(
                remote("c"),
                vec![
                    counted("a", true, &[("h1", "h1"), ("h5", "h6")]),
                    counted("z", true, &[])
                ]
            )
        );
    }

    #[test]
    fn an_identity_with_no_spans_stays_in_the_skip_and_its_flag_ors() {
        let skip = vec![
            counted("a", false, &[]),
            counted("b", true, &[("h1", "h2")]),
        ];
        let added = vec![
            counted("a", true, &[]),
            counted("b", false, &[("h4", "h4")]),
        ];
        assert_eq!(
            union(&skip, &added),
            [
                counted("a", true, &[]),
                counted("b", true, &[("h1", "h2"), ("h4", "h4")])
            ]
        );
        assert_eq!(
            union(&[], &[counted("c", false, &[])]),
            [counted("c", false, &[])]
        );
    }

    #[test]
    fn a_reply_with_another_id_is_ignored() {
        let (mut round, _) = Round::start(vec![local(), remote("b")], Vec::new());
        round.asked(&local(), "l1".to_owned());
        assert_eq!(
            round.on_reply(&local(), "other", Some(report(1.0, Vec::new()))),
            Step::Ignored
        );
        assert_eq!(
            round.on_reply(&remote("b"), "l1", Some(report(1.0, Vec::new()))),
            Step::Ignored
        );
        assert_eq!(round.on_refused(&local(), "other"), Step::Ignored);
        assert_eq!(
            round.on_reply(&local(), "l1", Some(report(1.0, Vec::new()))),
            ask(remote("b"), Vec::new()),
            "the awaited reply still counts"
        );
    }

    #[test]
    fn a_reply_after_the_round_is_abandoned_is_ignored() {
        let (mut old, _) = Round::start(vec![local(), remote("b")], Vec::new());
        old.asked(&local(), "l1".to_owned());
        let _ = old.on_reply(&local(), "l1", Some(report(1.0, Vec::new())));
        old.asked(&remote("b"), "b1".to_owned());
        drop(old);
        let (mut round, _) = Round::start(vec![local(), remote("b")], Vec::new());
        round.asked(&local(), "l2".to_owned());
        assert_eq!(
            round.on_reply(&remote("b"), "b1", Some(report(1.0, Vec::new()))),
            Step::Ignored
        );
        assert_eq!(
            round.on_reply(&local(), "l1", Some(report(1.0, Vec::new()))),
            Step::Ignored
        );
    }

    #[test]
    fn no_report_and_refused_are_named_and_leave_the_skip() {
        let first = report(1.0, vec![counted("a", true, &[("h1", "h2")])]);
        let (mut round, step) = after_this_pc(&["b", "c"], first.clone());
        assert_eq!(step, ask(remote("b"), first.counted.clone()));
        round.asked(&remote("b"), "b1".to_owned());
        let step = round.on_reply(&remote("b"), "b1", None);
        assert_eq!(
            step,
            ask(remote("c"), first.counted.clone()),
            "the skip is unchanged"
        );
        round.asked(&remote("c"), "c1".to_owned());
        assert_eq!(
            round.on_refused(&remote("c"), "c1"),
            Step::Done(Box::new(Summed {
                report: Some(merge(&[first])),
                not_counted: vec![
                    (remote("b"), Reason::KeepsNone),
                    (remote("c"), Reason::Refused)
                ],
            }))
        );
    }

    #[test]
    fn a_waited_host_that_closes_is_named_and_the_round_moves_on() {
        let first = report(1.0, Vec::new());
        let (mut round, _) = after_this_pc(&["b", "c"], first.clone());
        round.asked(&remote("b"), "b1".to_owned());
        assert_eq!(
            round.host_closed(&remote("b")),
            ask(remote("c"), Vec::new())
        );
        round.asked(&remote("c"), "c1".to_owned());
        let third = report(2.0, Vec::new());
        assert_eq!(
            round.on_reply(&remote("c"), "c1", Some(third.clone())),
            Step::Done(Box::new(Summed {
                report: Some(merge(&[first, third])),
                not_counted: vec![(remote("b"), Reason::WentOffline)],
            }))
        );
    }

    #[test]
    fn a_queued_host_that_closes_is_named_offline() {
        let (mut round, _) = Round::start(vec![local(), remote("b")], Vec::new());
        round.asked(&local(), "l1".to_owned());
        assert_eq!(
            round.host_closed(&remote("b")),
            Step::Ignored,
            "This PC is still waited on"
        );
        let first = report(1.0, Vec::new());
        assert_eq!(
            round.on_reply(&local(), "l1", Some(first.clone())),
            Step::Done(Box::new(Summed {
                report: Some(merge(&[first])),
                not_counted: vec![(remote("b"), Reason::WentOffline)],
            })),
            "the closed host is never asked"
        );
    }

    #[test]
    fn an_answered_host_that_closes_keeps_its_reply() {
        let first = report(1.0, Vec::new());
        let (mut round, _) = after_this_pc(&["b"], first.clone());
        round.asked(&remote("b"), "b1".to_owned());
        assert_eq!(round.host_closed(&local()), Step::Ignored);
        let second = report(2.0, Vec::new());
        assert_eq!(
            round.on_reply(&remote("b"), "b1", Some(second.clone())),
            Step::Done(Box::new(Summed {
                report: Some(merge(&[first, second])),
                not_counted: Vec::new(),
            }))
        );
    }

    #[test]
    fn a_member_reset_asks_for_a_restart() {
        let (round, _) = Round::start(vec![local(), remote("b")], vec![remote("c")]);
        assert!(round.host_reset(&remote("b")), "a queued member");
        assert!(round.host_reset(&local()), "the member waited on");
        assert!(
            !round.host_reset(&remote("c")),
            "a host without the feature"
        );
        assert!(!round.host_reset(&remote("d")), "a host outside the round");
    }

    #[test]
    fn the_stall_bound_gives_up_on_the_second_tick_not_the_first() {
        let (mut round, _) = Round::start(vec![local(), remote("b")], vec![remote("c")]);
        round.asked(&local(), "l1".to_owned());
        let first = report(1.0, Vec::new());
        let _ = round.on_reply(&local(), "l1", Some(first.clone()));
        round.asked(&remote("b"), "b1".to_owned());
        assert_eq!(round.tick(), Step::Ignored, "the first tick waits on");
        assert_eq!(
            round.tick(),
            Step::Done(Box::new(Summed {
                report: Some(merge(&[first])),
                not_counted: vec![
                    (remote("c"), Reason::NoCosts),
                    (remote("b"), Reason::DidNotAnswer)
                ],
            }))
        );
        assert_eq!(
            round.on_reply(&remote("b"), "b1", None),
            Step::Ignored,
            "too late"
        );
    }

    #[test]
    fn merge_adds_tiles_bars_and_days() {
        let mut one = report(1.0, Vec::new());
        one.bars = vec![bar("2026-11-29", 1.0), bar("2026-11-30", 2.0)];
        one.by_day = vec![day_row("2026-11-30", 2.0, 1), day_row("2026-11-29", 1.0, 2)];
        let mut two = report(2.5, Vec::new());
        two.bars = vec![bar("2026-11-30", 4.0), bar("2026-12-01", 3.0)];
        two.by_day = vec![day_row("2026-12-01", 3.0, 4), day_row("2026-11-30", 4.0, 5)];
        let sum = merge(&[one, two]);
        close(sum.tiles.today.share_usd, 3.5);
        close(sum.tiles.week.api_usd, 7.0);
        close(sum.tiles.month.dispatch_usd, 1.75);
        close(sum.tiles.all.share_usd, 3.5);
        close(sum.subscriptions_per_day_usd, 20.0);
        let bars: Vec<(NaiveDate, f64)> = sum
            .bars
            .iter()
            .map(|bar| (bar.day, bar.share_usd))
            .collect();
        assert_eq!(
            bars,
            [
                (day("2026-11-29"), 1.0),
                (day("2026-11-30"), 6.0),
                (day("2026-12-01"), 3.0)
            ],
            "oldest first, added per day"
        );
        let days: Vec<(NaiveDate, f64, u32)> = sum
            .by_day
            .iter()
            .map(|row| (row.day, row.share_usd, row.sessions))
            .collect();
        assert_eq!(
            days,
            [
                (day("2026-12-01"), 3.0, 4),
                (day("2026-11-30"), 6.0, 6),
                (day("2026-11-29"), 1.0, 2)
            ],
            "newest first, added per day"
        );
    }

    #[test]
    fn merge_joins_repositories_by_label() {
        let mut one = report(1.0, Vec::new());
        one.by_repository = vec![repo("alpha", false, 10.0), repo("Other", false, 1.0)];
        let mut two = report(1.0, Vec::new());
        two.by_repository = vec![
            repo("beta", true, 20.0),
            repo("alpha", true, 5.0),
            repo("Other", false, 2.0),
        ];
        let sum = merge(&[one, two]);
        let rows: Vec<(&str, bool, f64)> = sum
            .by_repository
            .iter()
            .map(|row| (row.label.as_str(), row.matched, row.month.share_usd))
            .collect();
        assert_eq!(
            rows,
            [
                ("beta", true, 20.0),
                ("alpha", true, 15.0),
                ("Other", false, 3.0)
            ]
        );
        close(sum.by_repository[1].week.share_usd, 7.5);
        close(sum.by_repository[1].today.api_usd, 3.0);
    }

    #[test]
    fn merge_keeps_session_rows_apart() {
        let mut one = report(1.0, Vec::new());
        one.by_session.week = vec![session("one", 5.0), session(OTHER_SESSIONS, 1.0)];
        let mut two = report(1.0, Vec::new());
        two.by_session.week = vec![
            session("two", 4.0),
            session("one", 3.0),
            session(OTHER_SESSIONS, 2.0),
        ];
        two.by_session.today = vec![session("two", 1.0)];
        let sum = merge(&[one, two]);
        let week: Vec<(&str, f64)> = sum
            .by_session
            .week
            .iter()
            .map(|row| (row.label.as_str(), row.share_usd))
            .collect();
        assert_eq!(
            week,
            [
                ("one", 5.0),
                ("two", 4.0),
                ("one", 3.0),
                (OTHER_SESSIONS, 2.0),
                (OTHER_SESSIONS, 1.0)
            ]
        );
        assert_eq!(sum.by_session.today.len(), 1);
        assert_eq!(sum.by_session.month, []);
    }

    #[test]
    fn merge_partly_counted_and_latest_since() {
        let early = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).single();
        let late = Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0).single();
        let mut one = report(1.0, Vec::new());
        one.tiles.week.partly_counted = true;
        one.since = late;
        one.dispatch_label = None;
        let mut two = report(1.0, Vec::new());
        two.since = early;
        two.dispatch_label = Some("Provider".to_owned());
        let three = report(1.0, Vec::new());
        let sum = merge(&[one, two, three]);
        assert!(sum.tiles.week.partly_counted);
        assert!(!sum.tiles.today.partly_counted);
        assert_eq!(sum.since, late, "the latest host's");
        assert_eq!(
            sum.dispatch_label.as_deref(),
            Some("Provider"),
            "the first one named"
        );
    }

    #[test]
    fn merge_subscriptions_none_only_when_all_none() {
        let mut one = report(1.0, Vec::new());
        one.tiles.today.subscriptions_usd = None;
        one.tiles.week.subscriptions_usd = Some(1.0);
        let mut two = report(1.0, Vec::new());
        two.tiles.today.subscriptions_usd = Some(4.0);
        two.tiles.week.subscriptions_usd = Some(2.0);
        let sum = merge(&[one, two]);
        assert_eq!(sum.tiles.today.subscriptions_usd, Some(4.0));
        assert_eq!(sum.tiles.week.subscriptions_usd, Some(3.0));
        assert_eq!(sum.tiles.all.subscriptions_usd, None, "no host prices All");
    }
}
