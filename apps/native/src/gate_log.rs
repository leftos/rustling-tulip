//! The gate logs read as an outline and numbered lines: one view per host and
//! gate run, shared by the tabs that read it. A view holds the run's outline,
//! the lines sent so far under their numbers and the ranges asked for, and
//! each tab's place in it: whether it follows the end, and the stage and the
//! failure it was last sent to. It also holds the search of its log
//! ([`find`]). Nothing here draws or sends; the callers do, with the messages
//! it returns.

mod find;
mod paths;
mod text;

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use chrono::{DateTime, Utc};
use protocol::{
    ClientMessage, GateLogFailure, GateLogLine, GateLogLineKind, GateLogProgram, GateLogStage,
    GateLogStageKind,
};

use crate::gates::RunKey;
use crate::target::HostKey;

pub(crate) use find::{Find, FindPage};
pub(crate) use paths::{copy_folders, copy_name, copy_reads, folders, opened_path};
pub(crate) use text::{
    WordTone, clock_text, cpu_text, drawn, program_name, short_title, stage_name, stage_took,
    status_word, took_text,
};

/// How many rows on each side of the ones in view are held too.
const MARGIN: u64 = 200;
/// The most lines one request asks for.
const MAX_ASK: u64 = 1000;
/// The most lines a view holds.
const MAX_HELD: usize = 20_000;
/// How many rows above one its time is compared with.
const TIME_ROWS: u64 = 200;

/// Why the daemon refused a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) code: Option<String>,
    pub(crate) message: String,
}

/// A run's stages, failures and busiest programs, as the daemon last sent
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outline {
    /// The time every other one counts from; none while no line has one.
    pub(crate) begun_at: Option<DateTime<Utc>>,
    pub(crate) stages: Vec<GateLogStage>,
    /// In the log's order.
    pub(crate) failures: Vec<GateLogFailure>,
    pub(crate) more_failures: bool,
    pub(crate) programs: Vec<GateLogProgram>,
}

/// Lines in a row as a `GateLogLines` carries them.
#[derive(Debug)]
pub(crate) struct LinesPart {
    pub(crate) first: u64,
    pub(crate) lines: Vec<GateLogLine>,
    pub(crate) total: u64,
    pub(crate) reset: bool,
    pub(crate) request_id: Option<String>,
}

/// How the run ended, as its newest Verdict line says.
#[derive(Debug, Clone, Copy)]
struct Verdict {
    line: u64,
    passed: bool,
}

/// Where one tab reads a view.
#[derive(Debug)]
struct Place {
    following: bool,
    /// Whether its opening place was chosen since the last reset that asks
    /// for one.
    placed: bool,
    /// The line of the failure it was last sent to.
    failure: Option<u64>,
    /// The line it was last sent to: a stage's, a failure's, its opening place
    /// or a find step's, until it is scrolled by hand, follows the end again
    /// or the log is reset.
    sent: Option<u64>,
    /// The rows it last drew; none before its first draw.
    rows: Option<Range<u64>>,
}

impl Place {
    fn new() -> Self {
        Self {
            following: true,
            placed: false,
            failure: None,
            sent: None,
            rows: None,
        }
    }
}

/// The line a click sends a tab to, and what stands there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SentTo {
    Stage(u64),
    Failure(u64),
}

/// Where a tab opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// At the end, following it.
    End,
    Failure(u64),
    Line(u64),
}

/// One gate log, held once for every tab that reads it.
#[derive(Debug)]
pub(crate) struct GateLogView {
    request_id: String,
    /// Unasked messages are dropped until the view's first reset.
    waiting: bool,
    /// Whether any reset has come, so there is something to draw.
    heard: bool,
    /// It ran on a connection since replaced.
    stale: bool,
    outline: Option<Outline>,
    total: u64,
    lines: BTreeMap<u64, GateLogLine>,
    /// The latest time of any line held since the last reset, in milliseconds
    /// since the run's start.
    last_at_ms: u64,
    /// The cells of the longest line held since the last reset, which
    /// dropping that line does not lower.
    longest: usize,
    verdict: Option<Verdict>,
    /// The ranges asked for and not answered yet, by request id.
    asked: HashMap<String, Range<u64>>,
    /// The ranges answered with nothing or refused, not asked for again until
    /// the view hears something unasked.
    given_up: Vec<Range<u64>>,
    refusal: Option<Refusal>,
    find: Find,
    tabs: BTreeMap<String, Place>,
}

impl GateLogView {
    fn new() -> Self {
        Self {
            request_id: String::new(),
            waiting: true,
            heard: false,
            stale: false,
            outline: None,
            total: 0,
            lines: BTreeMap::new(),
            last_at_ms: 0,
            longest: 0,
            verdict: None,
            asked: HashMap::new(),
            given_up: Vec::new(),
            refusal: None,
            find: Find::default(),
            tabs: BTreeMap::new(),
        }
    }

    /// The daemon's refusal, while it shows one.
    pub(crate) fn refusal(&self) -> Option<&Refusal> {
        self.refusal.as_ref()
    }

    /// Whether a first reset has come, so the log is drawn.
    pub(crate) fn heard(&self) -> bool {
        self.heard
    }

    pub(crate) fn outline(&self) -> Option<&Outline> {
        self.outline.as_ref()
    }

    /// How many lines the log has.
    pub(crate) fn total(&self) -> u64 {
        self.total
    }

    /// The line numbered `number`, while it is held.
    pub(crate) fn line(&self, number: u64) -> Option<&GateLogLine> {
        self.lines.get(&number)
    }

    /// Whether the log says its run ended otherwise than passed.
    pub(crate) fn failed(&self) -> bool {
        self.verdict.is_some_and(|verdict| !verdict.passed)
    }

    /// The line of the failure tab `tab_id` was last sent to.
    pub(crate) fn sent_to(&self, tab_id: &str) -> Option<u64> {
        self.tabs.get(tab_id)?.failure
    }

    /// The line tab `tab_id` was last sent to, while it is still there.
    pub(crate) fn sent_line(&self, tab_id: &str) -> Option<u64> {
        self.tabs.get(tab_id)?.sent
    }

    /// The latest time of any line held since the last reset, in milliseconds
    /// since the run's start.
    pub(crate) fn last_at_ms(&self) -> u64 {
        self.last_at_ms
    }

    /// The cells of the longest line held since the last reset.
    pub(crate) fn longest(&self) -> usize {
        self.longest
    }

    /// The rows tab `tab_id` last drew.
    pub(crate) fn rows(&self, tab_id: &str) -> Range<u64> {
        let rows = self.tabs.get(tab_id).and_then(|place| place.rows.clone());
        rows.unwrap_or_default()
    }

    /// The time row `number` shows: its second's, when that is later than
    /// that of every held line in the [`TIME_ROWS`] rows above it.
    pub(crate) fn margin_time(&self, number: u64) -> Option<String> {
        let at = self.line(number)?.at_ms;
        let latest_above = self
            .lines
            .range(number.saturating_sub(TIME_ROWS)..number)
            .map(|(_, line)| line.at_ms / 1000)
            .max();
        latest_above
            .is_none_or(|above| at / 1000 > above)
            .then(|| clock_text(at))
    }

    /// Whether row `number` lies in a failure's block.
    pub(crate) fn in_failure(&self, number: u64) -> bool {
        let Some(outline) = &self.outline else {
            return false;
        };
        let after = outline.failures.partition_point(|at| at.line <= number);
        after
            .checked_sub(1)
            .and_then(|index| outline.failures.get(index))
            .is_some_and(|at| number - at.line < u64::from(at.lines))
    }

    /// Whether the daemon runs the view now.
    fn viewed(&self) -> bool {
        !self.stale && self.refusal.is_none()
    }

    /// Asks for the log, whose run is `run`, under `request_id`: what is held
    /// stays until the new view's reset.
    fn ask(&mut self, (pid, started): RunKey, request_id: String) -> ClientMessage {
        self.stale = false;
        self.waiting = true;
        self.refusal = None;
        self.asked.clear();
        self.find.drop_requests();
        self.given_up.clear();
        self.request_id.clone_from(&request_id);
        ClientMessage::ViewGateLog {
            pid,
            started,
            request_id: Some(request_id),
        }
    }

    /// Takes the answer to the request `part` names; returns whether that
    /// request was this view's. An answer never shrinks the log or takes its
    /// verdict back: one read while the file is missing says it has no lines.
    fn take_answer(&mut self, request_id: &str, mut part: LinesPart) -> bool {
        let Some(range) = self.asked.remove(request_id) else {
            return false;
        };
        let end = part.first + part.lines.len() as u64;
        if part.first.max(range.start) >= end.min(range.end) {
            self.given_up.push(range);
        }
        part.total = part.total.max(self.total);
        let verdict = self.verdict;
        self.hold(part);
        self.verdict = self.verdict.or(verdict);
        true
    }

    /// Takes lines nobody asked for; returns whether they are this view's and
    /// not an older one's.
    fn take_news(&mut self, part: LinesPart) -> bool {
        if !self.viewed() || (self.waiting && !part.reset) {
            return false;
        }
        if part.reset {
            self.waiting = false;
            self.heard = true;
            self.outline = None;
            self.lines.clear();
            self.last_at_ms = 0;
            self.longest = 0;
            self.verdict = None;
            self.find.on_reset();
            for place in self.tabs.values_mut() {
                place.failure = None;
                place.sent = None;
                place.placed = place.placed && !place.following;
            }
        }
        self.given_up.clear();
        self.find.on_news();
        self.find.on_replaced(part.first.min(part.total));
        self.hold(part);
        true
    }

    fn take_outline(&mut self, outline: Outline) -> bool {
        if !self.viewed() || self.waiting {
            return false;
        }
        self.given_up.clear();
        self.find.on_news();
        self.outline = Some(outline);
        true
    }

    /// Holds the lines of `part` under their numbers, in place of the ones
    /// there, and its count of the log's lines.
    fn hold(&mut self, part: LinesPart) {
        self.total = part.total;
        for (number, mut line) in (part.first..part.total).zip(part.lines) {
            if line.kind == GateLogLineKind::Verdict {
                if self.verdict.is_none_or(|newest| newest.line <= number) {
                    self.verdict = Some(Verdict {
                        line: number,
                        passed: line.text.starts_with("gate: passed"),
                    });
                }
            } else if self.verdict.is_some_and(|newest| newest.line == number) {
                self.verdict = None;
            }
            self.last_at_ms = self.last_at_ms.max(line.at_ms);
            let (text, cells) = drawn(&line.text);
            line.text = text;
            self.longest = self.longest.max(cells);
            self.lines.insert(number, line);
        }
        drop(self.lines.split_off(&self.total));
        if self.verdict.is_some_and(|newest| newest.line >= self.total) {
            self.verdict = None;
        }
        self.evict();
    }

    /// Drops the lines farthest from the rows the tabs draw, past the most a
    /// view holds.
    fn evict(&mut self) {
        let excess = self.lines.len().saturating_sub(MAX_HELD);
        if excess == 0 {
            return;
        }
        let end = self.total..self.total;
        let seen: Vec<Range<u64>> = self
            .tabs
            .values()
            .map(|place| place.rows.clone().unwrap_or_else(|| end.clone()))
            .collect();
        let far = |number: u64| {
            seen.iter()
                .map(|rows| distance(rows, number))
                .min()
                .unwrap_or(0)
        };
        let mut farthest: Vec<(u64, u64)> = self
            .lines
            .keys()
            .map(|number| (far(*number), *number))
            .collect();
        farthest.sort_unstable_by_key(|(far, number)| (std::cmp::Reverse(*far), *number));
        for (_, number) in farthest.into_iter().take(excess) {
            self.lines.remove(&number);
        }
    }

    /// The ranges to ask for with `rows` in view: those rows and the margin
    /// on each side, less what is held, asked for or given up.
    fn wanted(&self, rows: &Range<u64>) -> Vec<Range<u64>> {
        let mut runs: Vec<Range<u64>> = Vec::new();
        if !self.viewed() || rows.is_empty() {
            return runs;
        }
        let asked = |number: u64| {
            self.asked
                .values()
                .chain(&self.given_up)
                .any(|range| range.contains(&number))
        };
        let end = rows.end.saturating_add(MARGIN).min(self.total);
        for number in rows.start.saturating_sub(MARGIN)..end {
            if self.lines.contains_key(&number) || asked(number) {
                continue;
            }
            match runs.last_mut() {
                Some(run) if run.end == number && run.end - run.start < MAX_ASK => run.end += 1,
                _ => runs.push(number..number + 1),
            }
        }
        runs
    }

    /// Where a tab opens, by the newest lines and the outline.
    fn opening(&self, outline: &Outline) -> Opening {
        if !self.failed() {
            return Opening::End;
        }
        if let Some(failure) = outline.failures.first() {
            return Opening::Failure(failure.line);
        }
        let back = outline
            .stages
            .iter()
            .find(|stage| stage.kind == GateLogStageKind::BroughtBack)
            .map_or(self.total, |stage| stage.line.min(self.total));
        Opening::Line(back.saturating_sub(1))
    }

    /// Chooses the place of each tab that has none since a reset, once the
    /// view has both lines and an outline: the tabs to scroll, each to a line.
    fn place_tabs(&mut self) -> Vec<(String, u64)> {
        let Some(outline) = self.outline.as_ref().filter(|_| !self.lines.is_empty()) else {
            return Vec::new();
        };
        let opening = self.opening(outline);
        let mut jumps = Vec::new();
        for (tab_id, place) in self.tabs.iter_mut().filter(|(_, place)| !place.placed) {
            place.placed = true;
            let (Opening::Failure(line) | Opening::Line(line)) = opening else {
                place.following = true;
                continue;
            };
            place.following = false;
            place.failure = (opening == Opening::Failure(line)).then_some(line);
            place.sent = Some(line);
            jumps.push((tab_id.clone(), line));
        }
        jumps
    }
}

/// How far line `number` is from `rows`; 0 inside them.
fn distance(rows: &Range<u64>, number: u64) -> u64 {
    if number < rows.start {
        rows.start - number
    } else {
        (number + 1).saturating_sub(rows.end)
    }
}

/// What a draw of a tab's rows asks for.
#[derive(Debug, Default)]
pub(crate) struct Drawn {
    /// The requests to send to the run's host.
    pub(crate) asks: Vec<(HostKey, ClientMessage)>,
    /// Whether the rows in view are not the ones drawn before.
    pub(crate) moved: bool,
}

/// Every gate log some tab reads, by host and run.
#[derive(Debug, Default)]
pub(crate) struct GateLogs {
    views: HashMap<(HostKey, RunKey), GateLogView>,
}

impl GateLogs {
    /// The view tab `tab_id` reads, while it reads one.
    pub(crate) fn tab(&self, tab_id: &str) -> Option<&GateLogView> {
        self.views
            .values()
            .find(|view| view.tabs.contains_key(tab_id))
    }

    fn place_mut(&mut self, tab_id: &str) -> Option<&mut Place> {
        self.views
            .values_mut()
            .find_map(|view| view.tabs.get_mut(tab_id))
    }

    /// The ids of every tab reading a view, sorted.
    pub(crate) fn tab_ids(&self) -> Vec<String> {
        let tabs = self.views.values().flat_map(|view| view.tabs.keys());
        let mut ids: Vec<String> = tabs.cloned().collect();
        ids.sort();
        ids
    }

    /// Whether tab `tab_id` follows the end; none while it reads no view.
    pub(crate) fn tab_following(&self, tab_id: &str) -> Option<bool> {
        Some(self.tab(tab_id)?.tabs.get(tab_id)?.following)
    }

    /// Tab `tab_id` reads the log of `run` on `host`: the `ViewGateLog` to
    /// send under `request_id` when it is the view's first reader or the view
    /// was refused; else the tab reads the view as it stands. Also returns
    /// the line the tab opens at, when one is known already.
    pub(crate) fn open_tab(
        &mut self,
        host: &HostKey,
        run: RunKey,
        tab_id: &str,
        request_id: String,
    ) -> (Option<ClientMessage>, Option<u64>) {
        let view = self
            .views
            .entry((host.clone(), run))
            .or_insert_with(GateLogView::new);
        let asks = view.tabs.is_empty() || view.refusal.is_some();
        view.tabs.insert(tab_id.to_owned(), Place::new());
        let ask = asks.then(|| view.ask(run, request_id));
        let jump = view.place_tabs().pop().map(|(_, line)| line);
        (ask, jump)
    }

    /// Tab `tab_id` stops reading its view: the `UnviewGateLog` to send, with
    /// its host, when it was the last reader and the daemon runs the view.
    pub(crate) fn close_tab(&mut self, tab_id: &str) -> Option<(HostKey, ClientMessage)> {
        self.close_find(tab_id);
        let (key, view) = self
            .views
            .iter_mut()
            .find(|(_, view)| view.tabs.contains_key(tab_id))?;
        view.tabs.remove(tab_id);
        if !view.tabs.is_empty() {
            return None;
        }
        let key = key.clone();
        let view = self.views.remove(&key)?;
        let (host, (pid, started)) = key;
        view.viewed()
            .then_some((host, ClientMessage::UnviewGateLog { pid, started }))
    }

    /// Lines from `host` of `run`'s log: none when no view took them, else the
    /// tabs to scroll, each to a line.
    pub(crate) fn on_lines(
        &mut self,
        host: &HostKey,
        run: RunKey,
        mut part: LinesPart,
    ) -> Option<Vec<(String, u64)>> {
        let view = self.views.get_mut(&(host.clone(), run))?;
        let taken = match part.request_id.take() {
            Some(id) => view.take_answer(&id, part),
            None => view.take_news(part),
        };
        taken.then(|| view.place_tabs())
    }

    /// The outline of `run`'s log from `host`, answered as
    /// [`Self::on_lines`].
    pub(crate) fn on_outline(
        &mut self,
        host: &HostKey,
        run: RunKey,
        outline: Outline,
    ) -> Option<Vec<(String, u64)>> {
        let view = self.views.get_mut(&(host.clone(), run))?;
        view.take_outline(outline).then(|| view.place_tabs())
    }

    /// A refusal from `host` answering `request_id`: of a view, which then
    /// shows it until it is asked for again, of a range, which is given up, or
    /// of a search. Returns whether it answered one.
    pub(crate) fn on_refused(
        &mut self,
        host: &HostKey,
        request_id: &str,
        message: &str,
        code: Option<&str>,
    ) -> bool {
        let views = self.views.iter_mut();
        for (_, view) in views.filter(|((view_host, _), _)| view_host == host) {
            if view.viewed() && view.request_id == request_id {
                view.refusal = Some(Refusal {
                    code: code.map(str::to_owned),
                    message: message.to_owned(),
                });
                view.asked.clear();
                view.find.drop_requests();
                return true;
            }
            if view.find.refused(request_id) {
                return true;
            }
            if let Some(range) = view.asked.remove(request_id) {
                view.given_up.push(range);
                return true;
            }
        }
        false
    }

    /// `host`'s connection was replaced: its views keep what they hold and
    /// drop what arrives until they are asked for again ([`Self::resend`]).
    pub(crate) fn reset_host(&mut self, host: &HostKey) {
        for ((view_host, _), view) in &mut self.views {
            if view_host == host {
                view.stale = true;
                view.waiting = true;
                view.asked.clear();
                view.find.drop_requests();
            }
        }
    }

    /// The `ViewGateLog`s that ask again for each view a replaced connection
    /// ran, once `ready` says its host is, each under a fresh id from
    /// `new_id`.
    pub(crate) fn resend(
        &mut self,
        ready: impl Fn(&HostKey, RunKey) -> bool,
        mut new_id: impl FnMut() -> String,
    ) -> Vec<(HostKey, ClientMessage)> {
        self.views
            .iter_mut()
            .filter(|((host, run), view)| view.stale && ready(host, *run))
            .map(|((host, run), view)| (host.clone(), view.ask(*run, new_id())))
            .collect()
    }

    /// Tab `tab_id` drew `rows` of its log: what to ask for, under ids from
    /// `new_id`.
    pub(crate) fn drawn(
        &mut self,
        tab_id: &str,
        rows: Range<u64>,
        mut new_id: impl FnMut() -> String,
    ) -> Drawn {
        let reading = self
            .views
            .iter_mut()
            .find(|(_, view)| view.tabs.contains_key(tab_id));
        let Some(((host, (pid, started)), view)) = reading else {
            return Drawn::default();
        };
        let mut drawn = Drawn::default();
        for range in view.wanted(&rows) {
            let request_id = new_id();
            drawn.asks.push((
                host.clone(),
                ClientMessage::ReadGateLogLines {
                    pid: *pid,
                    started: *started,
                    first: range.start,
                    count: u32::try_from(range.end - range.start).unwrap_or(u32::MAX),
                    request_id: request_id.clone(),
                },
            ));
            view.asked.insert(request_id, range);
        }
        if let Some(place) = view.tabs.get_mut(tab_id) {
            drawn.moved = place.rows.as_ref() != Some(&rows);
            place.rows = Some(rows);
        }
        drawn
    }

    /// Tab `tab_id` was scrolled by hand, to the end when `at_end`: it follows
    /// the end only while at it, and a tab scrolled up has chosen its place.
    pub(crate) fn scrolled(&mut self, tab_id: &str, at_end: bool) {
        self.settle_find(tab_id);
        if let Some(place) = self.place_mut(tab_id) {
            place.following = at_end;
            place.sent = None;
            place.placed |= !at_end;
        }
    }

    /// A find step sends tab `tab_id` to `line`, and it stops following.
    pub(crate) fn found(&mut self, tab_id: &str, line: u64) {
        self.scrolled(tab_id, false);
        if let Some(place) = self.place_mut(tab_id) {
            place.sent = Some(line);
        }
    }

    /// Tab `tab_id` follows the end again; returns whether it reads a view.
    pub(crate) fn resume(&mut self, tab_id: &str) -> bool {
        self.settle_find(tab_id);
        let Some(place) = self.place_mut(tab_id) else {
            return false;
        };
        place.following = true;
        place.sent = None;
        true
    }

    /// Tab `tab_id` is sent to `to`, and stops following. A failure stays the
    /// one last sent to when the tab goes to a stage.
    pub(crate) fn sent(&mut self, tab_id: &str, to: SentTo) {
        self.settle_find(tab_id);
        let Some(place) = self.place_mut(tab_id) else {
            return;
        };
        place.following = false;
        place.placed = true;
        let (SentTo::Stage(line) | SentTo::Failure(line)) = to;
        place.sent = Some(line);
        if let SentTo::Failure(line) = to {
            place.failure = Some(line);
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests;
