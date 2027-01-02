//! Find in a gate log: the lines the daemon found to hold the query, how far
//! it has searched the log, and the match the bar is on. The search runs a page
//! at a time, goes on as the log grows, and is asked for once at a time.

use std::ops::Range;

use protocol::ClientMessage;

use super::{GateLogView, GateLogs};
use crate::gates::RunKey;
use crate::target::HostKey;
use crate::viewer_find::find_matches;

/// The most matches a search holds; at that many it stops.
const MAX_MATCHES: usize = 10_000;

/// The one request under way.
#[derive(Debug)]
struct Asked {
    id: String,
    /// The first line it searches.
    from: u64,
}

/// What the daemon found, as a `GateLogMatches` carries it.
#[derive(Debug)]
pub(crate) struct FindPage {
    /// The numbers of the matching lines, in order.
    pub(crate) lines: Vec<u64>,
    /// The first line not searched.
    pub(crate) searched: u64,
    /// Whether it stopped with lines left to search.
    pub(crate) more: bool,
}

/// Where the bar goes once its search found a match to go to.
#[derive(Debug, Clone, Copy)]
struct Landing {
    /// The line whose match, or the next one after it, it goes to; none until
    /// a tab with no rows drawn has some.
    from: Option<u64>,
    /// Whether the log is scrolled there.
    scrolls: bool,
}

/// One view's search.
#[derive(Debug, Default)]
pub(crate) struct Find {
    /// The tab whose bar is open; none while none is.
    tab: Option<String>,
    query: String,
    /// The numbers of the matching lines found so far, in order.
    matches: Vec<u64>,
    /// The first line not searched yet.
    searched: u64,
    /// The index in `matches` of the match the bar is on.
    on: Option<usize>,
    /// Owed from a new query, or from the match the bar was on going, until the
    /// search finds a match from its line on or ends. With none the bar takes
    /// its match as one that lands from the top row and does not scroll.
    landing: Option<Landing>,
    asked: Option<Asked>,
    /// The ids of requests given up since the last answer, whose own answers
    /// and refusals are dropped.
    replaced: Vec<String>,
    /// Whether an answer came since the search last began.
    answered: bool,
    /// Whether the last answer got no further or was a refusal: nothing is
    /// asked until the view hears something unasked.
    paused: bool,
}

impl Find {
    /// The number of the line the bar is on.
    pub(crate) fn line(&self) -> Option<u64> {
        self.matches.get(self.on?).copied()
    }

    /// Every place `text`, a line as drawn, holds the query.
    pub(crate) fn places(&self, text: &str) -> Vec<Range<usize>> {
        let found = find_matches([text], &self.query, false);
        found.into_iter().map(|place| place.range).collect()
    }

    /// The bar's count, "n of m": blank for an empty query and until its
    /// first answer.
    pub(crate) fn label(&self) -> String {
        if self.query.is_empty() || !self.answered {
            return String::new();
        }
        let at = self.on.map_or(0, |on| on + 1);
        let more = if self.full() { "+" } else { "" };
        let count = self.matches.len();
        format!("{} of {}{more}", thousands(at), thousands(count))
    }

    fn full(&self) -> bool {
        self.matches.len() >= MAX_MATCHES
    }

    /// Looks for `query` from the log's start, with row `top` the tab's first in
    /// view, if it drew any.
    fn begin(&mut self, query: &str, top: Option<u64>) {
        query.clone_into(&mut self.query);
        self.restart();
        let from = self.landing.and_then(|landing| landing.from).or(top);
        self.landing = (!query.is_empty()).then_some(Landing {
            from,
            scrolls: true,
        });
    }

    /// Drops what was found, to search from the log's start again and land from
    /// the line the bar was on.
    fn restart(&mut self) {
        self.land_from_line();
        self.matches.clear();
        self.on = None;
        self.searched = 0;
        self.answered = false;
        self.paused = false;
        self.replace_request();
    }

    /// The match the bar is on, if any, is about to go: it lands from there.
    fn land_from_line(&mut self) {
        if let Some(line) = self.line() {
            self.landing = Some(Landing {
                from: Some(line),
                scrolls: false,
            });
        }
    }

    /// Gives up the request under way.
    fn replace_request(&mut self) {
        self.replaced
            .extend(self.asked.take().map(|asked| asked.id));
    }

    /// The bar closed: nothing is kept but the ids of requests given up.
    fn close(&mut self) {
        self.replace_request();
        *self = Self {
            replaced: std::mem::take(&mut self.replaced),
            ..Self::default()
        };
    }

    /// Forgets every request, none of which will be answered.
    pub(super) fn drop_requests(&mut self) {
        self.asked = None;
        self.replaced.clear();
    }

    /// The view starts over from a reset.
    pub(super) fn on_reset(&mut self) {
        if let Some(landing) = &mut self.landing {
            landing.scrolls &= !self.answered;
        }
        self.restart();
    }

    /// The tab was sent elsewhere: no answer scrolls it any more.
    fn settle(&mut self) {
        self.landing = None;
    }

    /// The view heard something unasked.
    pub(super) fn on_news(&mut self) {
        self.paused = false;
    }

    /// The lines from `first` on were sent anew: the ones searched already
    /// are searched again. The bar leaves a line dropped for the last one kept.
    pub(super) fn on_replaced(&mut self, first: u64) {
        if first >= self.searched {
            return;
        }
        let kept = self.matches.partition_point(|at| *at < first);
        if self.on.is_some_and(|on| on >= kept) {
            if kept == 0 {
                self.land_from_line();
            }
            self.on = kept.checked_sub(1);
        }
        self.matches.truncate(kept);
        self.searched = first;
    }

    /// The line to search from, of a log of `total`, when a search is owed.
    fn owed(&self, total: u64) -> Option<u64> {
        let idle = self.tab.is_some() && self.asked.is_none() && !self.paused;
        let left = !self.answered || self.searched < total;
        (idle && left && !self.query.is_empty() && !self.full()).then_some(self.searched)
    }

    /// Takes the answer to request `request_id`, with row `top` the tab's
    /// first in view: the line to scroll to, if any. An id that is not the one
    /// under way changes nothing.
    fn take(&mut self, request_id: &str, page: FindPage, top: u64) -> Option<u64> {
        if self.replaced.iter().any(|id| id == request_id) {
            self.replaced.retain(|id| id != request_id);
            return None;
        }
        let asked = self.asked.take_if(|asked| asked.id == request_id)?;
        // The daemon answers in order, so none of these is still to come.
        self.replaced.clear();
        if asked.from > self.searched {
            // Lines before the ones it searched were replaced meanwhile.
            return None;
        }
        self.answered = true;
        self.paused = page.searched <= asked.from;
        self.searched = page.searched.max(asked.from);
        let found = page.lines.into_iter().filter(|at| *at >= asked.from);
        self.matches.extend(found);
        if self.matches.len() > MAX_MATCHES {
            self.matches.truncate(MAX_MATCHES);
            self.searched = self.matches.last().map_or(0, |last| last + 1);
        }
        // One that got no further past the start found the log missing.
        let ended = self.full() || (!page.more && (!self.paused || asked.from == 0));
        self.land(top, ended)
    }

    /// Goes to the first match at or after the line the bar lands from, by
    /// default row `top`, and once the search `ended` else to the first of all:
    /// the line to scroll to, if any.
    fn land(&mut self, top: u64, ended: bool) -> Option<u64> {
        if self.on.is_some() {
            return None;
        }
        let scrolls = self.landing.is_some_and(|landing| landing.scrolls);
        let next = self.next_from(top);
        if next.is_none() && !ended {
            return None;
        }
        self.landing = None;
        self.on = next.or((!self.matches.is_empty()).then_some(0));
        self.line().filter(|_| scrolls)
    }

    /// The index of the first match at or after the line the bar lands from, by
    /// default row `top`, which a landing with no line yet keeps.
    fn next_from(&mut self, top: u64) -> Option<usize> {
        let landing = self.landing.as_mut();
        let from = landing.map_or(top, |landing| *landing.from.get_or_insert(top));
        let next = self.matches.partition_point(|at| *at < from);
        (next < self.matches.len()).then_some(next)
    }

    /// Takes the refusal of request `request_id`; returns whether it was this
    /// search's.
    pub(super) fn refused(&mut self, request_id: &str) -> bool {
        if self.replaced.iter().any(|id| id == request_id) {
            self.replaced.retain(|id| id != request_id);
            return true;
        }
        if self.asked.take_if(|asked| asked.id == request_id).is_none() {
            return false;
        }
        self.replaced.clear();
        self.answered = true;
        self.paused = true;
        true
    }

    /// Goes to the next match, or the previous one when not `forward`, round
    /// at the ends: its line. From no match it goes to the one it would land on,
    /// else to the last found, with row `top` the tab's first in view.
    fn step(&mut self, forward: bool, top: u64) -> Option<u64> {
        let last = self.matches.len().checked_sub(1)?;
        self.on = Some(match self.on {
            None => self.next_from(top).unwrap_or(last),
            Some(on) if forward => (on + 1) % (last + 1),
            Some(on) => on.checked_sub(1).unwrap_or(last),
        });
        self.settle();
        self.line()
    }
}

/// `count`, at most [`MAX_MATCHES`], with a comma after its thousands.
fn thousands(count: usize) -> String {
    if count < 1000 {
        return count.to_string();
    }
    format!("{},{:03}", count / 1000, count % 1000)
}

impl GateLogView {
    /// The first row tab `tab_id` has in view; none before it drew any.
    fn top_row(&self, tab_id: &str) -> Option<u64> {
        let rows = self.tabs.get(tab_id)?.rows.as_ref()?;
        Some(rows.start)
    }
}

impl GateLogs {
    fn view_of_tab(&mut self, tab_id: &str) -> Option<&mut GateLogView> {
        self.views
            .values_mut()
            .find(|view| view.tabs.contains_key(tab_id))
    }

    /// The search of the log tab `tab_id` reads, while the tab's bar is open
    /// and the log is not refused.
    pub(crate) fn find(&self, tab_id: &str) -> Option<&Find> {
        let view = self.tab(tab_id)?;
        let open = view.refusal.is_none() && view.find.tab.as_deref() == Some(tab_id);
        open.then_some(&view.find)
    }

    /// Opens tab `tab_id`'s bar with `query` in its field, or leaves an open
    /// one as it is. Another tab's bar over the same log closes.
    pub(crate) fn open_find(&mut self, tab_id: &str, query: &str) {
        let Some(view) = self.view_of_tab(tab_id) else {
            return;
        };
        if view.find.tab.as_deref() != Some(tab_id) {
            let top = view.top_row(tab_id);
            view.find.close();
            view.find.tab = Some(tab_id.to_owned());
            view.find.begin(query, top);
        }
    }

    /// Closes tab `tab_id`'s bar; returns whether it was open.
    pub(crate) fn close_find(&mut self, tab_id: &str) -> bool {
        let find = self.view_of_tab(tab_id).map(|view| &mut view.find);
        let Some(find) = find.filter(|find| find.tab.as_deref() == Some(tab_id)) else {
            return false;
        };
        find.close();
        true
    }

    /// The query in tab `tab_id`'s open bar became `query`.
    pub(crate) fn set_find_query(&mut self, tab_id: &str, query: &str) {
        if let Some(view) = self.view_of_tab(tab_id)
            && view.find.tab.as_deref() == Some(tab_id)
            && view.find.query != query
        {
            let top = view.top_row(tab_id);
            view.find.begin(query, top);
        }
    }

    /// Tab `tab_id` was scrolled by hand or sent elsewhere: what its search
    /// finds from now on does not scroll it.
    pub(super) fn settle_find(&mut self, tab_id: &str) {
        let find = self.view_of_tab(tab_id).map(|view| &mut view.find);
        if let Some(find) = find.filter(|find| find.tab.as_deref() == Some(tab_id)) {
            find.settle();
        }
    }

    /// Tab `tab_id`'s open bar goes to the next match, or the previous one when
    /// not `forward`: its line.
    pub(crate) fn step_find(&mut self, tab_id: &str, forward: bool) -> Option<u64> {
        self.find(tab_id)?;
        let view = self.view_of_tab(tab_id)?;
        let top = view.top_row(tab_id).unwrap_or(0);
        view.find.step(forward, top)
    }

    /// What `host` found in `run`'s log for request `request_id`: the tab to
    /// scroll and its line, if any.
    pub(crate) fn on_matches(
        &mut self,
        host: &HostKey,
        run: RunKey,
        request_id: &str,
        page: FindPage,
    ) -> Option<(String, u64)> {
        let view = self.views.get_mut(&(host.clone(), run))?;
        let tab = view.find.tab.clone();
        let top = tab
            .as_deref()
            .and_then(|tab| view.top_row(tab))
            .unwrap_or(0);
        let line = view.find.take(request_id, page, top)?;
        tab.map(|tab| (tab, line))
    }

    /// The searches now owed, each under an id from `new_id`: at most one a
    /// view, and none before its first reset.
    pub(crate) fn find_asks(
        &mut self,
        mut new_id: impl FnMut() -> String,
    ) -> Vec<(HostKey, ClientMessage)> {
        let mut asks = Vec::new();
        for ((host, (pid, started)), view) in &mut self.views {
            if !view.viewed() || view.waiting {
                continue;
            }
            let Some(from) = view.find.owed(view.total) else {
                continue;
            };
            let id = new_id();
            let ask = ClientMessage::FindInGateLog {
                pid: *pid,
                started: *started,
                query: view.find.query.clone(),
                from,
                request_id: id.clone(),
            };
            view.find.asked = Some(Asked { id, from });
            asks.push((host.clone(), ask));
        }
        asks
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use chrono::DateTime;
    use protocol::{GateLogLine, GateLogLineKind};

    use super::super::{LinesPart, Outline};
    use super::*;

    const HOST: HostKey = HostKey::Local;

    fn run() -> RunKey {
        let started = DateTime::from_timestamp(1_700_000_000, 0).expect("a time");
        (42, started)
    }

    /// The lines numbered `numbers` of a log that ends with them, unasked.
    fn part(numbers: Range<u64>, reset: bool) -> LinesPart {
        LinesPart {
            first: numbers.start,
            total: numbers.end,
            lines: numbers
                .map(|n| GateLogLine {
                    at_ms: n,
                    kind: GateLogLineKind::Command,
                    text: format!("bed {n}"),
                })
                .collect(),
            reset,
            request_id: None,
        }
    }

    fn lands(logs: &mut GateLogs, part: LinesPart) {
        assert!(logs.on_lines(&HOST, run(), part).is_some(), "taken");
    }

    /// Tab `a` reading a log of `total` lines, its bar open over no query.
    fn open(total: u64) -> GateLogs {
        let mut logs = GateLogs::default();
        logs.open_tab(&HOST, run(), "a", "v1".to_owned());
        lands(&mut logs, part(0..total, true));
        logs.open_find("a", "");
        logs
    }

    /// Takes the searches owed, under id `id`: the query and first line of
    /// each.
    fn asks(logs: &mut GateLogs, id: &str) -> Vec<(String, u64)> {
        let asks = logs.find_asks(|| id.to_owned());
        let asked = |(_, msg)| match msg {
            ClientMessage::FindInGateLog { query, from, .. } => Some((query, from)),
            _ => None,
        };
        let asks: Option<Vec<_>> = asks.into_iter().map(asked).collect();
        asks.expect("a search asks for matches only")
    }

    fn bed(from: u64) -> [(String, u64); 1] {
        [("bed".to_owned(), from)]
    }

    /// Answers request `id`, searched to the log's end: the line to go to.
    fn answer(
        logs: &mut GateLogs,
        id: &str,
        lines: impl IntoIterator<Item = u64>,
        searched: u64,
    ) -> Option<u64> {
        takes(logs, id, lines, (searched, false))
    }

    /// Answers request `id` with lines left to search: the line to go to.
    fn page(
        logs: &mut GateLogs,
        id: &str,
        lines: impl IntoIterator<Item = u64>,
        searched: u64,
    ) -> Option<u64> {
        takes(logs, id, lines, (searched, true))
    }

    fn takes(
        logs: &mut GateLogs,
        id: &str,
        lines: impl IntoIterator<Item = u64>,
        (searched, more): (u64, bool),
    ) -> Option<u64> {
        let found = FindPage {
            lines: lines.into_iter().collect(),
            searched,
            more,
        };
        let (tab, line) = logs.on_matches(&HOST, run(), id, found)?;
        assert_eq!(tab, "a");
        Some(line)
    }

    /// Tab `a` with row 4,000 of 5,000 on top, whose search for "bed" found the
    /// first 1,000 lines so far and goes on.
    fn owing() -> GateLogs {
        let mut logs = open(5000);
        top_row(&mut logs, 4000);
        logs.set_find_query("a", "bed");
        assert_eq!(asks(&mut logs, "r1"), bed(0));
        assert_eq!(page(&mut logs, "r1", 0..1000, 1000), None);
        assert_eq!((label(&logs).as_str(), line(&logs)), ("0 of 1,000", None));
        assert_eq!(asks(&mut logs, "r2"), bed(1000));
        logs
    }

    fn top_row(logs: &mut GateLogs, row: u64) {
        logs.drawn("a", row..row + 30, || "d".to_owned());
    }

    /// A log of `total` lines searched for "bed", found on `lines`.
    fn found(total: u64, lines: &[u64]) -> GateLogs {
        let mut logs = open(total);
        logs.set_find_query("a", "bed");
        assert_eq!(asks(&mut logs, "r1"), bed(0));
        answer(&mut logs, "r1", lines.iter().copied(), total);
        logs
    }

    fn label(logs: &GateLogs) -> String {
        logs.find("a").expect("the bar is open").label()
    }

    fn line(logs: &GateLogs) -> Option<u64> {
        logs.find("a").expect("the bar is open").line()
    }

    #[test]
    fn a_query_is_asked_for_once_from_the_start_as_typed() {
        let mut logs = open(50);
        assert_eq!(asks(&mut logs, "r0"), [], "an empty query asks nothing");
        assert_eq!(label(&logs), "");
        logs.set_find_query("a", " Bed ");
        assert_eq!(asks(&mut logs, "r1"), [(" Bed ".to_owned(), 0)]);
        assert_eq!(asks(&mut logs, "r2"), [], "one is under way");
        assert_eq!(label(&logs), "", "blank until the answer");
        logs.set_find_query("a", " Bed ");
        assert_eq!(asks(&mut logs, "r3"), [], "the query did not change");
        answer(&mut logs, "r1", [], 50);
        assert_eq!(label(&logs), "0 of 0");
        assert_eq!(asks(&mut logs, "r4"), [], "searched to the end");
        logs.set_find_query("a", "");
        assert_eq!(label(&logs), "");
        assert_eq!(asks(&mut logs, "r5"), []);
    }

    #[test]
    fn only_the_newest_request_is_taken() {
        let mut logs = open(50);
        logs.set_find_query("a", "b");
        asks(&mut logs, "r1");
        logs.set_find_query("a", "be");
        asks(&mut logs, "r2");
        logs.set_find_query("a", "bed");
        assert_eq!(asks(&mut logs, "r3"), bed(0), "never waiting for r1");
        assert_eq!(answer(&mut logs, "r1", [1, 2], 50), None);
        assert!(logs.on_refused(&HOST, "r2", "unreadable", None), "its own");
        assert_eq!((label(&logs).as_str(), line(&logs)), ("", None));
        assert_eq!(answer(&mut logs, "r3", [7], 50), Some(7));
        assert_eq!(answer(&mut logs, "r3", [8], 50), None, "answered already");
        assert!(!logs.on_refused(&HOST, "other", "no", None));
        assert_eq!(label(&logs), "1 of 1");
    }

    #[test]
    fn a_closed_bar_asks_nothing_and_drops_a_late_answer() {
        let mut logs = open(50);
        logs.set_find_query("a", "bed");
        asks(&mut logs, "r1");
        assert!(logs.close_find("a"));
        assert!(!logs.close_find("a"), "closed already");
        assert_eq!(answer(&mut logs, "r1", [3], 50), None);
        assert!(logs.find("a").is_none());
        lands(&mut logs, part(50..51, false));
        assert_eq!(asks(&mut logs, "r2"), []);
        logs.open_find("a", "bed");
        assert_eq!(asks(&mut logs, "r3"), bed(0), "searched again");
        assert_eq!(answer(&mut logs, "r3", [3], 51), Some(3));
        logs.open_find("a", "bed");
        assert_eq!(label(&logs), "1 of 1", "an open one stays as it is");
    }

    #[test]
    fn a_page_with_more_has_the_next_asked_for_until_the_limit() {
        let mut logs = open(30_000);
        logs.set_find_query("a", "bed");
        for number in 0..10 {
            let from = number * 1000;
            assert_eq!(asks(&mut logs, "r"), bed(from));
            let went = page(&mut logs, "r", from..from + 1000, from + 1000);
            assert_eq!(went, (number == 0).then_some(0), "later pages stay");
        }
        assert_eq!(label(&logs), "1 of 10,000+");
        assert_eq!(asks(&mut logs, "r"), [], "it stops there");
        lands(&mut logs, part(30_000..30_001, false));
        assert_eq!(asks(&mut logs, "r"), [], "for good");
        logs.step_find("a", false);
        assert_eq!(label(&logs), "10,000 of 10,000+");
    }

    #[test]
    fn the_limit_reached_in_one_page_cuts_it_there() {
        let mut logs = open(30_000);
        logs.set_find_query("a", "bed");
        asks(&mut logs, "r");
        page(&mut logs, "r", 0..10_500, 10_500);
        assert_eq!(label(&logs), "1 of 10,000+");
        assert_eq!(asks(&mut logs, "r"), []);
        lands(&mut logs, part(10_200..30_000, false));
        assert_eq!(asks(&mut logs, "r"), [], "the lines cut were not searched");
        lands(&mut logs, part(9000..30_000, false));
        assert_eq!(label(&logs), "1 of 9,000");
        assert_eq!(asks(&mut logs, "r"), bed(9000), "under the limit again");
    }

    #[test]
    fn a_growing_log_is_searched_on_once_an_answer() {
        let mut logs = open(50);
        logs.set_find_query("a", "bed");
        asks(&mut logs, "r1");
        lands(&mut logs, part(50..60, false));
        lands(&mut logs, part(60..70, false));
        assert_eq!(asks(&mut logs, "r2"), [], "one is under way");
        answer(&mut logs, "r1", [4], 60);
        assert_eq!(asks(&mut logs, "r2"), bed(60), "once, after the answer");
        answer(&mut logs, "r2", [], 70);
        assert_eq!(asks(&mut logs, "r3"), []);
        lands(&mut logs, part(70..80, false));
        assert_eq!(asks(&mut logs, "r3"), bed(70), "with none under way");
        assert_eq!(answer(&mut logs, "r3", [75], 80), None, "it stays");
        assert_eq!((label(&logs).as_str(), line(&logs)), ("1 of 2", Some(4)));
    }

    #[test]
    fn a_first_match_a_growing_log_brings_is_not_scrolled_to() {
        let mut logs = found(50, &[]);
        lands(&mut logs, part(50..60, false));
        asks(&mut logs, "r2");
        assert_eq!(answer(&mut logs, "r2", [55], 60), None);
        assert_eq!(label(&logs), "1 of 1");
    }

    #[test]
    fn a_replaced_line_drops_the_matches_from_it_on() {
        // The match the bar is on, then where it is once line 49 is replaced.
        for (steps, before, after) in [(1, 9, 9), (2, 49, 9)] {
            let mut logs = found(50, &[3, 9, 49]);
            for _ in 0..steps {
                logs.step_find("a", true);
            }
            assert_eq!(line(&logs), Some(before));
            lands(&mut logs, part(49..50, false));
            assert_eq!(line(&logs), Some(after));
            assert_eq!(label(&logs), "2 of 2");
            assert_eq!(asks(&mut logs, "r2"), bed(49));
            assert_eq!(answer(&mut logs, "r2", [49], 50), None);
            assert_eq!(label(&logs), "2 of 3");
        }
    }

    #[test]
    fn a_line_replaced_under_a_request_has_the_lines_from_it_on_asked_for() {
        let mut logs = found(50, &[3, 9]);
        lands(&mut logs, part(50..60, false));
        assert_eq!(asks(&mut logs, "r2"), bed(50));
        lands(&mut logs, part(40..60, false));
        assert_eq!(asks(&mut logs, "r3"), [], "one is under way");
        assert_eq!(answer(&mut logs, "r2", [55], 60), None);
        assert_eq!(asks(&mut logs, "r3"), bed(40), "40 to 50 are not skipped");
        answer(&mut logs, "r3", [45, 55], 60);
        assert_eq!(label(&logs), "1 of 4");
    }

    #[test]
    fn a_reset_searches_from_the_start_and_stays_near_the_match() {
        let mut logs = found(50, &[3, 9, 20]);
        logs.step_find("a", true);
        lands(&mut logs, part(50..60, false));
        asks(&mut logs, "r2");
        lands(&mut logs, part(0..30, true));
        assert_eq!((label(&logs).as_str(), line(&logs)), ("", None));
        assert_eq!(asks(&mut logs, "r3"), bed(0));
        assert_eq!(answer(&mut logs, "r2", [55], 60), None, "late");
        assert_eq!(answer(&mut logs, "r3", [3, 11], 30), None);
        assert_eq!((label(&logs).as_str(), line(&logs)), ("2 of 2", Some(11)));
    }

    #[test]
    fn a_reconnect_keeps_the_matches_until_the_new_views_reset() {
        let mut logs = found(50, &[3, 9]);
        lands(&mut logs, part(50..60, false));
        asks(&mut logs, "r2");
        logs.reset_host(&HOST);
        assert_eq!(answer(&mut logs, "r2", [55], 60), None, "the old one's");
        assert_eq!(asks(&mut logs, "r3"), []);
        logs.resend(|_, _| true, || "v2".to_owned());
        assert_eq!(asks(&mut logs, "r3"), [], "not before the reset");
        assert_eq!(label(&logs), "1 of 2");
        lands(&mut logs, part(0..60, true));
        assert_eq!(asks(&mut logs, "r3"), bed(0));
    }

    #[test]
    fn a_refused_search_is_asked_again_at_the_next_news() {
        let mut logs = open(50);
        logs.set_find_query("a", "bed");
        asks(&mut logs, "r1");
        assert!(logs.on_refused(&HOST, "r1", "unreadable", None));
        assert!(logs.find("a").is_some(), "the view itself goes on");
        assert_eq!(label(&logs), "0 of 0");
        assert_eq!(asks(&mut logs, "r2"), []);
        let outline = Outline {
            begun_at: None,
            stages: Vec::new(),
            failures: Vec::new(),
            more_failures: false,
            programs: Vec::new(),
        };
        logs.on_outline(&HOST, run(), outline);
        assert_eq!(asks(&mut logs, "r2"), bed(0));
    }

    #[test]
    fn an_answer_that_searched_nothing_waits_for_news() {
        let mut logs = open(50);
        logs.set_find_query("a", "bed");
        asks(&mut logs, "r1");
        answer(&mut logs, "r1", [], 0);
        assert_eq!(asks(&mut logs, "r2"), [], "the log is missing for now");
        lands(&mut logs, part(0..50, true));
        assert_eq!(asks(&mut logs, "r2"), bed(0));
    }

    #[test]
    fn a_view_not_read_yet_or_refused_is_not_searched() {
        let mut logs = GateLogs::default();
        logs.open_tab(&HOST, run(), "a", "v1".to_owned());
        logs.open_find("a", "bed");
        assert_eq!(asks(&mut logs, "r1"), [], "no reset came");
        assert_eq!(label(&logs), "");
        lands(&mut logs, part(0..50, true));
        assert_eq!(asks(&mut logs, "r1"), bed(0));

        let mut logs = GateLogs::default();
        logs.open_tab(&HOST, run(), "a", "v1".to_owned());
        logs.open_find("a", "bed");
        logs.on_refused(&HOST, "v1", "no such run", None);
        assert!(logs.find("a").is_none(), "no bar over a refused log");
        assert_eq!(asks(&mut logs, "r1"), []);
    }

    #[test]
    fn a_new_query_lands_at_or_after_the_match_before_it_or_the_top_row() {
        let mut logs = open(50);
        logs.drawn("a", 10..20, || "d".to_owned());
        logs.set_find_query("a", "b");
        asks(&mut logs, "r1");
        assert_eq!(answer(&mut logs, "r1", [3, 12, 30, 40], 50), Some(12));
        logs.step_find("a", true);
        logs.set_find_query("a", "be");
        asks(&mut logs, "r2");
        logs.set_find_query("a", "bed");
        asks(&mut logs, "r3");
        let went = answer(&mut logs, "r3", [3, 12, 40], 50);
        assert_eq!(went, Some(40), "after line 30, not the top row");
        logs.set_find_query("a", "bed 1");
        asks(&mut logs, "r4");
        let went = answer(&mut logs, "r4", [1, 11], 50);
        assert_eq!(went, Some(1), "none after: the first of all");
    }

    #[test]
    fn a_query_lands_once_a_page_reaches_the_line_it_lands_from() {
        let mut logs = owing();
        top_row(&mut logs, 0);
        assert_eq!(page(&mut logs, "r2", 1000..2000, 2000), None);
        assert_eq!(label(&logs), "0 of 2,000");
        asks(&mut logs, "r3");
        let went = page(&mut logs, "r3", [3999, 4100, 4200], 4300);
        assert_eq!(went, Some(4100), "from the row on top when it was typed");
        assert_eq!(label(&logs), "2,002 of 2,003");
        asks(&mut logs, "r4");
        assert_eq!(answer(&mut logs, "r4", [4900], 5000), None, "settled");
    }

    #[test]
    fn a_query_found_only_above_lands_on_the_first_at_the_searchs_end() {
        let mut logs = owing();
        assert_eq!(answer(&mut logs, "r2", [1500], 5000), Some(0), "the log's");
        assert_eq!(label(&logs), "1 of 1,001");

        let mut logs = owing();
        for number in 1..10 {
            let from = number * 300 + 1000;
            let went = page(&mut logs, "r2", (0..1000).map(|_| from), from + 1);
            assert_eq!(went, (number == 9).then_some(0), "the limit's");
            asks(&mut logs, "r2");
        }
        assert_eq!(label(&logs), "1 of 10,000+");
    }

    #[test]
    fn a_letter_added_between_pages_keeps_the_line_to_land_from() {
        let mut logs = owing();
        top_row(&mut logs, 0);
        logs.set_find_query("a", "bed ");
        asks(&mut logs, "r3");
        assert_eq!(page(&mut logs, "r3", 0..1000, 1000), None);
        asks(&mut logs, "r4");
        assert_eq!(answer(&mut logs, "r4", [1500, 4100], 5000), Some(4100));
    }

    #[test]
    fn a_step_between_pages_goes_to_the_last_found_and_settles() {
        for forward in [true, false] {
            let mut logs = owing();
            assert_eq!(logs.step_find("a", forward), Some(999));
            assert_eq!(label(&logs), "1,000 of 1,000");
            assert_eq!(answer(&mut logs, "r2", [4100], 5000), None);
            assert_eq!(line(&logs), Some(999), "it stays");
        }
    }

    #[test]
    fn a_hand_scroll_between_pages_settles_with_no_jump() {
        let mut logs = owing();
        logs.scrolled("a", false);
        top_row(&mut logs, 2000);
        assert_eq!(page(&mut logs, "r2", [4100], 4200), None);
        logs.set_find_query("a", "bed ");
        asks(&mut logs, "r3");
        let went = answer(&mut logs, "r3", [10, 4100], 5000);
        assert_eq!(went, Some(4100), "from the match it is on");

        let mut logs = owing();
        logs.scrolled("a", false);
        top_row(&mut logs, 2000);
        logs.set_find_query("a", "bed ");
        asks(&mut logs, "r3");
        let went = answer(&mut logs, "r3", [10, 2100, 4100], 5000);
        assert_eq!(went, Some(2100), "from the row on top now");
    }

    #[test]
    fn a_reset_between_pages_starts_over_and_does_not_scroll() {
        let mut logs = owing();
        lands(&mut logs, part(0..5000, true));
        assert_eq!(label(&logs), "");
        assert_eq!(asks(&mut logs, "r3"), bed(0));
        assert_eq!(page(&mut logs, "r3", 0..1000, 1000), None);
        assert_eq!(line(&logs), None);
        asks(&mut logs, "r4");
        assert_eq!(answer(&mut logs, "r4", [4100], 5000), None);
        assert_eq!(line(&logs), Some(4100), "near where it was");
    }

    #[test]
    fn stepping_goes_round_at_the_ends() {
        let mut logs = found(50, &[3, 9, 20]);
        let steps = [true, true, true, false].map(|on| logs.step_find("a", on));
        assert_eq!(steps, [Some(9), Some(20), Some(3), Some(20)]);
        assert_eq!(label(&logs), "3 of 3");
        assert_eq!(found(50, &[]).step_find("a", true), None);
    }

    #[test]
    fn a_log_read_in_two_tabs_has_one_bar() {
        let mut logs = found(50, &[3]);
        logs.open_tab(&HOST, run(), "b", "v2".to_owned());
        logs.open_find("b", "bed");
        assert!(logs.find("a").is_none(), "it goes to the tab opened last");
        assert!(logs.find("b").is_some());
        logs.close_tab("b");
        assert_eq!(asks(&mut logs, "r2"), [], "and closes with it");
    }

    #[test]
    fn a_lines_places_take_no_account_of_case() {
        let logs = found(50, &[3]);
        let find = logs.find("a").expect("the bar is open");
        assert_eq!(find.places("Bed of beds"), [0..3, 7..10]);
        assert_eq!(find.places("a rose"), [] as [Range<usize>; 0]);
    }
}
