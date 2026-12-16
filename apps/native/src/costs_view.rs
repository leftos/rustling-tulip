//! The Costs tab on the root view: the `GetCosts` requests to This PC
//! while the Costs or the Dashboard tab shows, their answers kept per host,
//! the All hosts round over every connected host that lists costs (its
//! logic in [`crate::costs_round`]), and the tab's body. Every text and figure comes from [`crate::costs`];
//! this module only renders it and forwards the clicks.

use std::collections::HashMap;
use std::time::Duration;

use chrono::NaiveDateTime;
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, FontWeight, PathBuilder, Pixels, Rgba, Task,
    Window, canvas, div, point, prelude::*, px, relative,
};
use protocol::{ClientMessage, CostsCounted, CostsReport, DaemonMessage};

use crate::costs::{self, Body, Chart, DayRow, Days, RepoRow, SessionRange, SessionRow, Tile};
use crate::costs_round::{self, Round, Step, Summed};
use crate::driver_id::DriverId as _;
use crate::fonts::{ui_px, ui_weight};
use crate::sidebar::{Container, ContainerKind};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, UI_TEXT_SIZE, new_request_id};

/// How often the client asks for the costs while the Costs or the
/// Dashboard tab shows.
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
/// The chart's bars' height, in px.
const CHART_HEIGHT: f32 = 150.0;
/// A past day's bar's opacity; today's is whole.
const BAR_OPACITY: f32 = 0.72;
/// The subscriptions line's opacity.
const LINE_OPACITY: f32 = 0.7;
/// The subscriptions line's dash and gap, in px.
const DASH: f32 = 4.0;
/// A figure column's width, in px.
const FIGURE_WIDTH: f32 = 72.0;
/// The By repository dispatched runs' column's width, in px: its heading
/// names the provider.
const DISPATCH_WIDTH: f32 = 104.0;
/// The By session Repository column's width, in px.
const REPO_WIDTH: f32 = 150.0;
/// A caps heading's text, in px.
const CAPS_TEXT: f32 = 10.5;
/// The tables' text, in px.
const TABLE_TEXT: f32 = 12.0;
/// The tab body when an All hosts round ended with no report.
const NO_HOST_TEXT: &str = "No host answered with costs.";
/// The scope switch's segments: the scope, its label and its selector.
const SCOPES: [(Scope, &str, &str); 2] = [
    (Scope::ThisPc, "This PC", "costs-scope-this-pc"),
    (Scope::All, "All hosts", "costs-scope-all"),
];

/// The Costs tab's own state: each host's pending request and last answer,
/// the refresh timer and the tables' switches.
#[derive(Default)]
pub(crate) struct CostsUi {
    hosts: HashMap<HostKey, HostCosts>,
    /// Asks again every minute while the Costs or the Dashboard tab shows.
    timer: Option<Task<()>>,
    /// Whether By day shows all 30 days; in memory only.
    all_days: bool,
    /// The By session switch's range; in memory only.
    range: SessionRange,
    /// Which hosts the tab shows; in memory only.
    scope: Scope,
    /// The All hosts round under way.
    round: Option<Round>,
    /// The last finished round's sum, kept until the next one finishes.
    summed: Option<Shown>,
    /// A host that lists costs joined mid-round: another round starts once
    /// this one finishes.
    rerun: bool,
    /// A round was not wanted at the last arm: once one is again, it starts
    /// at once rather than at the next refresh.
    resume: bool,
}

/// Which hosts the Costs tab shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    /// This PC's report.
    #[default]
    ThisPc,
    /// The sum over every connected host that lists costs.
    All,
}

/// A finished round as the tab shows it: the sum, `None` when no host
/// answered with a report, the local time the round finished and the
/// not-counted line.
struct Shown {
    report: Option<CostsReport>,
    at: NaiveDateTime,
    not_counted: Option<String>,
}

/// One host's costs: the pending `GetCosts` and the last answer.
#[derive(Default)]
struct HostCosts {
    pending: Option<String>,
    held: Option<Held>,
}

/// An answer as the tab keeps it: the report, `None` when the host keeps
/// none, and the local time it arrived.
struct Held {
    report: Option<CostsReport>,
    at: NaiveDateTime,
}

impl CostsUi {
    /// Keeps `host`'s answer to `request_id` when it answers the pending
    /// request; returns whether it did.
    fn answered(
        &mut self,
        host: &HostKey,
        request_id: &str,
        report: Option<&CostsReport>,
        at: NaiveDateTime,
    ) -> bool {
        let Some(costs) = self.hosts.get_mut(host) else {
            return false;
        };
        if costs.pending.as_deref() != Some(request_id) {
            return false;
        }
        costs.pending = None;
        costs.held = Some(Held {
            report: report.cloned(),
            at,
        });
        true
    }

    /// Ends `host`'s pending request a refusal echoing `request_id`
    /// answers, keeping the last answer; returns whether it did.
    fn refused(&mut self, host: &HostKey, request_id: &str) -> bool {
        let Some(costs) = self.hosts.get_mut(host) else {
            return false;
        };
        if costs.pending.as_deref() != Some(request_id) {
            return false;
        }
        costs.pending = None;
        true
    }

    /// Forgets `host`'s request and answer.
    pub(crate) fn forget(&mut self, host: &HostKey) {
        self.hosts.remove(host);
    }

    /// A host that lists costs joined: mid-round it only marks a rerun and
    /// returns false; with no round under way returns true, as a round may
    /// start now.
    fn joined(&mut self) -> bool {
        if self.round.is_some() {
            self.rerun = true;
            return false;
        }
        true
    }

    /// Drops the round under way, keeping the last sum.
    fn abandon_round(&mut self) {
        self.round = None;
        self.rerun = false;
    }

    fn held(&self, host: &HostKey) -> Option<&Held> {
        self.hosts.get(host)?.held.as_ref()
    }
}

impl RootView {
    /// Whether `host`'s daemon listed the costs feature.
    pub(crate) fn costs_supported(&self, host: &HostKey) -> bool {
        self.conn_of(host)
            .is_some_and(|conn| conn.supports(protocol::FEATURE_COSTS))
    }

    /// Whether the costs are wanted: This PC reports them and the Costs or
    /// the Dashboard tab shows.
    fn costs_wanted(&self) -> bool {
        self.costs_supported(&HostKey::Local) && (self.costs_active() || self.dashboard_active())
    }

    /// Asks for the costs when the Costs or the Dashboard tab shows (This
    /// PC, or under All hosts a round) and starts asking every minute; a
    /// running timer is left alone, and the timer and any round stop once
    /// neither shows.
    pub(crate) fn arm_costs(&mut self, cx: &mut Context<Self>) {
        if !self.costs_wanted() {
            self.costs_ui.timer = None;
            self.costs_ui.abandon_round();
            return;
        }
        if !self.round_wanted() {
            self.costs_ui.abandon_round();
            self.costs_ui.resume = true;
        } else if self.costs_ui.timer.is_some() && std::mem::take(&mut self.costs_ui.resume) {
            // Back on the Costs tab with All hosts kept: a round starts now.
            if self.costs_ui.round.is_none() {
                self.start_round();
                cx.notify();
            }
        }
        if self.costs_ui.timer.is_some() {
            return;
        }
        self.costs_ui.resume = false;
        self.refresh_costs();
        self.schedule_costs(cx);
    }

    fn schedule_costs(&mut self, cx: &mut Context<Self>) {
        self.costs_ui.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFRESH_INTERVAL).await;
            // Fails only when the view is gone, and the tab with it.
            this.update(cx, Self::tick_costs).ok();
        }));
    }

    /// The refresh timer fired: ask again and go on while the costs are
    /// still wanted.
    fn tick_costs(&mut self, cx: &mut Context<Self>) {
        if !self.costs_wanted() {
            self.costs_ui.timer = None;
            self.costs_ui.abandon_round();
            return;
        }
        if self.refresh_costs() {
            cx.notify();
        }
        self.schedule_costs(cx);
    }

    /// One refresh: This PC is asked as on its own, or under All hosts the
    /// round under way is checked for a stall, else a round starts. Returns
    /// whether a round started or moved.
    fn refresh_costs(&mut self) -> bool {
        if !self.round_wanted() {
            self.costs_ui.abandon_round();
            self.request_costs();
            return false;
        }
        if self.costs_ui.round.is_none() {
            self.start_round();
            return true;
        }
        self.feed_round(Round::tick)
    }

    /// Sends a `GetCosts` to This PC, unless one is unanswered.
    fn request_costs(&mut self) {
        self.local_request();
    }

    /// The id of This PC's pending `GetCosts`, sent now when none is.
    fn local_request(&mut self) -> String {
        let costs = self.costs_ui.hosts.entry(HostKey::Local).or_default();
        if let Some(id) = &costs.pending {
            return id.clone();
        }
        let request_id = new_request_id();
        costs.pending = Some(request_id.clone());
        self.send_to(
            &HostKey::Local,
            ClientMessage::GetCosts {
                request_id: Some(request_id.clone()),
                skip: Vec::new(),
            },
        );
        request_id
    }

    /// Folds a host's costs messages in. This PC's `Costs` answering its
    /// pending request is kept, a refusal of it ends it, and its `Welcome`
    /// forgets its costs and asks again when they are wanted. Then each
    /// `Costs` and refusal is fed to the All hosts round, and another
    /// host's `Welcome` listing costs starts or marks a round.
    pub(crate) fn on_costs_message(
        &mut self,
        host: &HostKey,
        msg: &DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        match msg {
            DaemonMessage::Costs {
                request_id: Some(id),
                report,
            } => self.on_costs_reply(host, id, report.as_ref(), cx),
            DaemonMessage::Error {
                message,
                request_id: Some(id),
                ..
            } => self.on_costs_refused(host, id, message, cx),
            DaemonMessage::Welcome { .. } => self.on_costs_welcome(host, cx),
            _ => {}
        }
    }

    fn on_costs_reply(
        &mut self,
        host: &HostKey,
        id: &str,
        report: Option<&CostsReport>,
        cx: &mut Context<Self>,
    ) {
        if *host == HostKey::Local {
            let at = self.local_now();
            if self.costs_ui.answered(host, id, report, at) {
                cx.notify();
            }
        }
        if self.feed_round(|round| round.on_reply(host, id, report.cloned())) {
            cx.notify();
        }
    }

    fn on_costs_refused(
        &mut self,
        host: &HostKey,
        id: &str,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        if *host == HostKey::Local && self.costs_ui.refused(host, id) {
            tracing::warn!("the daemon refused the costs: {message}");
        }
        if self.feed_round(|round| round.on_refused(host, id)) {
            tracing::warn!(?host, "a host refused the costs: {message}");
            cx.notify();
        }
    }

    fn on_costs_welcome(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        if *host != HostKey::Local {
            if self.costs_supported(host) && self.costs_ui.joined() && self.round_wanted() {
                self.start_round();
                cx.notify();
            }
            return;
        }
        self.costs_ui.forget(host);
        self.costs_opens.reset();
        self.plan_opens.reset();
        self.costs_ui.timer = None;
        self.costs_ui.abandon_round();
        self.arm_costs(cx);
        cx.notify();
    }

    /// Whether the scope switch shows: This PC lists costs and at least
    /// one other connected host does.
    fn costs_scope_shown(&self) -> bool {
        self.costs_supported(&HostKey::Local)
            && self
                .connected_hosts()
                .iter()
                .any(|host| *host != HostKey::Local && self.costs_supported(host))
    }

    /// Whether the tab shows the All hosts sum.
    fn all_hosts_shown(&self) -> bool {
        self.costs_ui.scope == Scope::All && self.costs_scope_shown()
    }

    /// Whether an All hosts round is wanted: All hosts is chosen, the
    /// switch shows and the Costs tab is the active tab. The Dashboard tab
    /// alone asks only This PC.
    fn round_wanted(&self) -> bool {
        self.costs_active() && self.all_hosts_shown()
    }

    /// Flips the scope switch: This PC drops the round under way, All
    /// hosts starts one when none is under way.
    fn set_costs_scope(&mut self, scope: Scope) {
        if self.costs_ui.scope == scope {
            return;
        }
        self.costs_ui.scope = scope;
        if scope == Scope::ThisPc {
            self.costs_ui.abandon_round();
            return;
        }
        if self.round_wanted() && self.costs_ui.round.is_none() {
            self.start_round();
        }
    }

    /// Starts a round over the connected hosts that list costs, This PC
    /// first, then by host rank; the others are named as having no costs.
    fn start_round(&mut self) {
        let (mut order, no_feature): (Vec<HostKey>, Vec<HostKey>) = self
            .connected_hosts()
            .into_iter()
            .partition(|host| self.costs_supported(host));
        order.sort_by_cached_key(|host| self.rank(host));
        let (round, step) = Round::start(order, no_feature);
        self.costs_ui.round = Some(round);
        self.costs_ui.rerun = false;
        self.drive_round(step);
    }

    /// Hands `event` to the round under way and acts on its step; returns
    /// whether the round moved.
    fn feed_round(&mut self, event: impl FnOnce(&mut Round) -> Step) -> bool {
        let Some(round) = self.costs_ui.round.as_mut() else {
            return false;
        };
        let step = event(round);
        let moved = !matches!(step, Step::Ignored);
        self.drive_round(step);
        moved
    }

    /// Acts on `step` and on each step it leads to.
    fn drive_round(&mut self, mut step: Step) {
        loop {
            step = match step {
                Step::Ignored => return,
                Step::Done(summed) => {
                    self.finish_round(*summed);
                    return;
                }
                Step::Ask { host, skip } => self.ask_round(&host, skip),
            };
        }
    }

    /// Asks `host` for the round: This PC through its own request slot,
    /// another host leaving out `skip`. A host no longer listing costs is
    /// never sent to: it went offline.
    fn ask_round(&mut self, host: &HostKey, skip: Vec<CostsCounted>) -> Step {
        if !self.costs_supported(host) {
            return self
                .costs_ui
                .round
                .as_mut()
                .map_or(Step::Ignored, |round| round.host_closed(host));
        }
        let id = if *host == HostKey::Local {
            self.local_request()
        } else {
            let id = new_request_id();
            self.send_to(
                host,
                ClientMessage::GetCosts {
                    request_id: Some(id.clone()),
                    skip,
                },
            );
            id
        };
        if let Some(round) = self.costs_ui.round.as_mut() {
            round.asked(host, id);
        }
        Step::Ignored
    }

    /// Keeps a finished round's sum with its not-counted line, then starts
    /// the round a joining host marked.
    fn finish_round(&mut self, summed: Summed) {
        let named: Vec<(String, costs_round::Reason)> = summed
            .not_counted
            .iter()
            .map(|(host, reason)| (self.host_name(host), *reason))
            .collect();
        self.costs_ui.summed = Some(Shown {
            report: summed.report,
            at: self.local_now(),
            not_counted: costs_round::not_counted_line(&named),
        });
        self.costs_ui.round = None;
        if std::mem::take(&mut self.costs_ui.rerun) && self.round_wanted() {
            self.start_round();
        }
    }

    /// `host`'s connection closed: the round under way hears it.
    pub(crate) fn costs_host_closed(&mut self, host: &HostKey) {
        self.feed_round(|round| round.host_closed(host));
    }

    /// `host` was reset: a round asking it starts again, keeping the last
    /// sum.
    pub(crate) fn costs_host_reset(&mut self, host: &HostKey) {
        if !self
            .costs_ui
            .round
            .as_ref()
            .is_some_and(|round| round.host_reset(host))
        {
            return;
        }
        self.costs_ui.abandon_round();
        if self.round_wanted() {
            self.start_round();
        }
    }

    /// The local time now.
    fn local_now(&self) -> NaiveDateTime {
        self.wall_now().with_timezone(&chrono::Local).naive_local()
    }

    /// The local day today and when `report`'s counting began, locally.
    fn costs_days(&self, report: &CostsReport) -> Days {
        Days {
            today: self.local_now().date(),
            since: report
                .since
                .map(|since| since.with_timezone(&chrono::Local).naive_local()),
        }
    }

    /// This PC's last report, when it has one.
    fn local_report(&self) -> Option<&CostsReport> {
        self.costs_ui.held(&HostKey::Local)?.report.as_ref()
    }

    /// What the tab body shows for This PC.
    fn costs_body(&self) -> Body<'_> {
        let held = self.costs_ui.held(&HostKey::Local);
        costs::body(
            self.costs_supported(&HostKey::Local),
            held.is_some(),
            held.and_then(|held| held.report.as_ref()),
        )
    }

    /// What the tab body shows: This PC's, or under All hosts the last sum.
    fn shown_body(&self) -> Body<'_> {
        if !self.all_hosts_shown() {
            return self.costs_body();
        }
        let summed = self.costs_ui.summed.as_ref();
        costs::body(
            true,
            summed.is_some(),
            summed.and_then(|shown| shown.report.as_ref()),
        )
    }

    /// The shown body's one line of text, for every state but a report.
    fn shown_text(&self) -> Option<&'static str> {
        let body = self.shown_body();
        if matches!(body, Body::NotKept) && self.all_hosts_shown() {
            return Some(NO_HOST_TEXT);
        }
        body.text()
    }

    /// The report the tab shows, when it has one.
    fn shown_report(&self) -> Option<&CostsReport> {
        if self.all_hosts_shown() {
            return self.costs_ui.summed.as_ref()?.report.as_ref();
        }
        self.local_report()
    }

    /// When the shown report arrived, or its round finished.
    fn shown_at(&self) -> Option<NaiveDateTime> {
        if self.all_hosts_shown() {
            return self.costs_ui.summed.as_ref().map(|shown| shown.at);
        }
        self.costs_ui.held(&HostKey::Local).map(|held| held.at)
    }

    /// The Dashboard header's Today share and API figures, once This PC
    /// reports costs and a report arrived.
    #[must_use]
    pub fn dashboard_costs_figure(&self) -> Option<(String, String)> {
        if !self.costs_supported(&HostKey::Local) {
            return None;
        }
        self.local_report().map(costs::header_today)
    }

    /// The not-counted line under the tiles while All hosts shows.
    #[must_use]
    pub fn costs_not_counted_text(&self) -> Option<String> {
        if !self.all_hosts_shown() {
            return None;
        }
        self.costs_ui.summed.as_ref()?.not_counted.clone()
    }

    /// Whether a report from This PC is held.
    #[must_use]
    pub fn costs_report_known(&self) -> bool {
        self.local_report().is_some()
    }

    /// The tab body's one line of text, for every state but a report.
    #[must_use]
    pub fn costs_body_text(&self) -> Option<&'static str> {
        self.shown_text()
    }

    /// Each tile's texts: label, figure, share, the dispatched runs' spend
    /// when shown, API and foot, joined by ` | `.
    #[must_use]
    pub fn costs_tile_texts(&self) -> Vec<String> {
        let Some(report) = self.shown_report() else {
            return Vec::new();
        };
        costs::tiles(report, &self.costs_days(report))
            .into_iter()
            .map(|tile| {
                let foot = tile.foot.map(|foot| foot.text).unwrap_or_default();
                let label = tile.kind.label();
                let dispatch = tile
                    .dispatch
                    .map(|dispatch| format!("{dispatch} | "))
                    .unwrap_or_default();
                format!(
                    "{label} | {} | {} | {dispatch}{} | {foot}",
                    tile.value, tile.share, tile.api
                )
            })
            .collect()
    }

    /// The By repository figure columns' headings.
    #[must_use]
    pub fn costs_repo_heads(&self) -> Vec<String> {
        self.shown_report()
            .map(costs::repo_heads)
            .unwrap_or_default()
    }

    /// The By day figure columns' headings.
    #[must_use]
    pub fn costs_day_heads(&self) -> Vec<String> {
        self.shown_report()
            .map(costs::day_heads)
            .unwrap_or_default()
    }

    /// The Partly counted banner's sentence, while it shows.
    #[must_use]
    pub fn costs_banner_text(&self) -> Option<String> {
        let report = self.shown_report()?;
        costs::banner(report, &self.costs_days(report))
    }

    /// The By day rows' labels, as many as shown.
    #[must_use]
    pub fn costs_day_labels(&self) -> Vec<String> {
        let Some(report) = self.shown_report() else {
            return Vec::new();
        };
        let today = self.costs_days(report).today;
        costs::day_rows(report, today, self.costs_ui.all_days)
            .into_iter()
            .map(|row| row.label)
            .collect()
    }

    /// The By session rows' labels for the switch's range.
    #[must_use]
    pub fn costs_session_labels(&self) -> Vec<String> {
        let Some(report) = self.shown_report() else {
            return Vec::new();
        };
        costs::session_rows(report, self.costs_ui.range)
            .into_iter()
            .map(|row| row.label)
            .collect()
    }

    /// The accent of This PC's repo named `label` among `containers`,
    /// when the sidebar lists one.
    fn repo_accent(&self, containers: &[Container], label: &str) -> Option<u32> {
        let container = containers.iter().find(|container| {
            matches!(container.kind, ContainerKind::Repo)
                && container.host == HostKey::Local
                && container.name == label
        })?;
        self.sidebar.container_accent(container)
    }

    /// The Costs tab's body.
    pub(crate) fn costs_tab_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let frame = div()
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_w(px(0.0))
            .bg(gpui::rgb(t.ground))
            .text_size(ui_px(cx, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text))
            .driver_id(|| "costs-view".to_owned());
        let switch = self.scope_switch(&t, cx);
        let (Body::Report(report), Some(at)) = (self.shown_body(), self.shown_at()) else {
            let text = self.shown_text().unwrap_or_default();
            let not_counted = self.not_counted_view(&t, cx).map(|line| line.px(px(18.0)));
            return frame
                .child(header_bar(None, None, switch, &t, cx))
                .child(
                    div()
                        .p(px(18.0))
                        .text_color(gpui::rgb(t.text_2))
                        .driver_id(|| "costs-empty".to_owned())
                        .child(text),
                )
                .children(not_counted)
                .into_any_element();
        };
        let days = self.costs_days(report);
        let header = header_bar(
            Some(costs::meta(report, &days)),
            Some(costs::updated(at)),
            switch,
            &t,
            cx,
        );
        frame
            .child(header)
            .child(
                div()
                    .id("costs-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(self.costs_content(report, &days, cx)),
            )
            .into_any_element()
    }

    /// The report's blocks, top to bottom.
    fn costs_content(&self, report: &CostsReport, days: &Days, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let tiles: Vec<Div> = costs::tiles(report, days)
            .into_iter()
            .map(|tile| tile_view(tile, &t, cx))
            .collect();
        let banner = costs::banner(report, days).map(|text| banner_view(text, &t, cx));
        let not_counted = self.not_counted_view(&t, cx);
        let chart = chart_box(costs::chart(report), &t, cx);
        let repos = self.repo_box(report, &t, cx);
        let by_day = self.day_box(report, days, &t, cx);
        let sessions = self.session_box(report, &t, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(18.0))
            .children(banner)
            .child(div().flex().gap(px(10.0)).children(tiles))
            .children(not_counted)
            .child(chart)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .child(repos)
                    .child(by_day),
            )
            .child(sessions)
    }

    fn repo_box(&self, report: &CostsReport, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let rows = costs::repo_rows(report);
        let size = ui_px(cx, TABLE_TEXT);
        let frame = boxed(t)
            .flex_1()
            .min_w(px(0.0))
            .driver_id(|| "costs-by-repo".to_owned())
            .child(caps("By repository", t, cx));
        if rows.is_empty() {
            return frame.child(note(costs::NO_REPOS_TEXT, t));
        }
        let containers = self.sidebar.containers();
        let lines: Vec<Div> = rows
            .into_iter()
            .map(|row| {
                let accent = if row.matched {
                    self.repo_accent(&containers, &row.label)
                } else {
                    None
                };
                repo_line(row, accent, t)
            })
            .collect();
        let total = repo_line(costs::repo_total(report), None, t)
            .pt(px(5.0))
            .border_t_1()
            .border_color(gpui::rgb(t.line_strong))
            .font_weight(ui_weight(cx, FontWeight::SEMIBOLD));
        frame
            .text_size(size)
            .child(head_row("Repository", costs::repo_heads(report), 3, t))
            .children(lines)
            .child(total)
    }

    fn day_box(
        &self,
        report: &CostsReport,
        days: &Days,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let all = self.costs_ui.all_days;
        let rows = costs::day_rows(report, days.today, all);
        let more = report.by_day.len() > rows.len() || all;
        let toggle = div()
            .id("costs-by-day-more")
            .driver_id(|| "costs-by-day-more".to_owned())
            .cursor_pointer()
            .text_size(ui_px(cx, 11.5))
            .text_color(gpui::rgb(t.periwinkle))
            .child(costs::day_toggle(all))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.costs_ui.all_days = !this.costs_ui.all_days;
                cx.notify();
            }));
        let heading = div()
            .flex()
            .items_center()
            .child(caps("By day", t, cx))
            .child(div().flex_1())
            .when(more, |heading| heading.child(toggle));
        let frame = boxed(t)
            .flex_1()
            .min_w(px(0.0))
            .driver_id(|| "costs-by-day".to_owned())
            .child(heading);
        if rows.is_empty() {
            return frame.child(note(costs::NO_DAYS_TEXT, t));
        }
        let bold = ui_weight(cx, FontWeight::SEMIBOLD);
        frame
            .text_size(ui_px(cx, TABLE_TEXT))
            .child(head_row("Day", costs::day_heads(report), usize::MAX, t))
            .children(rows.into_iter().map(|row| day_line(row, bold, t)))
    }

    fn session_box(&self, report: &CostsReport, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let range = self.costs_ui.range;
        let rows = costs::session_rows(report, range);
        let heading = div()
            .flex()
            .items_center()
            .child(caps(costs::session_title(range), t, cx))
            .child(div().flex_1())
            .child(self.range_switch(t, cx));
        let frame = boxed(t)
            .driver_id(|| "costs-by-session".to_owned())
            .child(heading);
        if rows.is_empty() {
            return frame.child(note(costs::NO_SESSIONS_TEXT, t));
        }
        frame
            .text_size(ui_px(cx, TABLE_TEXT))
            .child(session_head(t))
            .children(rows.into_iter().map(|row| session_line(row, t)))
    }

    /// The By session `Today | 7 d | 30 d` switch, in the look of the
    /// Dashboard's view toggle; mouse only.
    fn range_switch(&self, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        segmented(
            &costs::SESSION_RANGES,
            self.costs_ui.range,
            |this, range| this.costs_ui.range = range,
            t,
            cx,
        )
    }

    /// The `This PC | All hosts` switch, drawn as the By session switch is,
    /// while two or more connected hosts list costs.
    fn scope_switch(&self, t: &UiTheme, cx: &mut Context<Self>) -> Option<Div> {
        if !self.costs_scope_shown() {
            return None;
        }
        Some(segmented(
            &SCOPES,
            self.costs_ui.scope,
            Self::set_costs_scope,
            t,
            cx,
        ))
    }

    /// The not-counted line under the tiles while All hosts shows, in the
    /// tiles' foot text.
    fn not_counted_view(&self, t: &UiTheme, cx: &mut Context<Self>) -> Option<Div> {
        let line = self.costs_not_counted_text()?;
        Some(
            div()
                .text_size(ui_px(cx, 11.5))
                .text_color(gpui::rgb(t.text_2))
                .driver_id(|| "costs-not-counted".to_owned())
                .child(line),
        )
    }
}

/// A switch of `options` (each a value, its label and its selector) with
/// `current` lit, in the look of the Dashboard's view toggle; a click hands
/// the segment's value to `pick`. Mouse only.
fn segmented<T: Copy + PartialEq + 'static>(
    options: &[(T, &'static str, &'static str)],
    current: T,
    pick: fn(&mut RootView, T),
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    let t = *t;
    let segments: Vec<_> = options
        .iter()
        .map(|&(value, label, selector)| {
            let active = value == current;
            div()
                .id(selector)
                .driver_id(move || selector.to_owned())
                .flex()
                .items_center()
                .h(ui_px(cx, 22.0))
                .px(px(9.0))
                .rounded(px(4.0))
                .text_size(ui_px(cx, 11.5))
                .cursor_pointer()
                .when(active, |segment| {
                    segment
                        .bg(gpui::rgb(t.hover))
                        .font_weight(ui_weight(cx, FontWeight::MEDIUM))
                        .text_color(gpui::rgb(t.text))
                })
                .when(!active, |segment| {
                    segment
                        .text_color(gpui::rgb(t.text_2))
                        .hover(move |style| style.text_color(gpui::rgb(t.text)))
                })
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    pick(this, value);
                    cx.notify();
                }))
        })
        .collect();
    div()
        .flex()
        .flex_none()
        .p(px(2.0))
        .rounded(px(6.0))
        .bg(gpui::rgb(t.raised))
        .children(segments)
}

/// The header: the title, the meta line, the scope switch when it shows
/// and when the report arrived.
fn header_bar(
    meta: Option<String>,
    updated: Option<String>,
    switch: Option<Div>,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(14.0))
        .px(px(18.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(gpui::rgb(t.line))
        .bg(gpui::rgb(t.surface))
        .driver_id(|| "costs-header".to_owned())
        .child(
            div()
                .flex_none()
                .text_size(ui_px(cx, 15.0))
                .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                .child("Costs"),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(ui_px(cx, 12.0))
                .text_color(gpui::rgb(t.text_2))
                .children(meta),
        )
        .children(switch)
        .children(updated.map(|updated| {
            div()
                .flex_none()
                .text_size(ui_px(cx, 12.0))
                .text_color(gpui::rgb(t.text_2))
                .child(updated)
        }))
}

/// A box: the surface, a 1 px line border, rounded 7.
fn boxed(t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(12.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(gpui::rgb(t.line))
        .bg(gpui::rgb(t.surface))
}

/// A box's caps heading.
fn caps(text: impl Into<gpui::SharedString>, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    div()
        .text_size(ui_px(cx, CAPS_TEXT))
        .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
        .text_color(gpui::rgb(t.text_2))
        .child(text.into().to_uppercase())
}

/// A box's muted line in place of its rows.
fn note(text: &'static str, t: &UiTheme) -> Div {
    div()
        .py(px(4.0))
        .text_color(gpui::rgb(t.text_2))
        .child(text)
}

fn banner_view(text: String, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(7.0))
        .border_1()
        .border_color(gpui::rgba(t.ask_border))
        .bg(gpui::rgba(t.ask_wash))
        .text_size(ui_px(cx, 12.0))
        .driver_id(|| "costs-partly".to_owned())
        .child(
            div()
                .flex_none()
                .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(t.asking))
                .child(costs::PARTLY_LABEL),
        )
        .child(div().text_color(gpui::rgb(t.text_2)).child(text))
}

fn tile_view(tile: Tile, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let selector = tile.kind.selector();
    let foot = tile.foot.map(|foot| {
        let colour = if foot.asking { t.asking } else { t.text_2 };
        div().text_color(gpui::rgb(colour)).child(foot.text)
    });
    boxed(t)
        .flex_1()
        .min_w(px(0.0))
        .driver_id(move || selector.to_owned())
        .child(caps(tile.kind.label(), t, cx))
        .child(
            div()
                .text_size(ui_px(cx, 24.0))
                .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                .child(tile.value),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(8.0))
                .text_size(ui_px(cx, 11.5))
                .child(div().text_color(gpui::rgb(t.text_2)).child(tile.share))
                .children(
                    tile.dispatch
                        .map(|dispatch| div().text_color(gpui::rgb(t.ochre)).child(dispatch)),
                )
                .child(div().text_color(gpui::rgb(t.faint)).child(tile.api)),
        )
        .child(div().text_size(ui_px(cx, 11.5)).children(foot))
}

fn chart_box(chart: Option<Chart>, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let legend = chart.as_ref().and_then(|chart| chart.legend.clone());
    let provider = chart
        .as_ref()
        .and_then(|chart| chart.dispatch_legend.clone());
    let heading = div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .child(caps(costs::CHART_TITLE, t, cx))
        .child(div().flex_1())
        .children(provider.map(|provider| swatch_legend(provider, t, cx)))
        .children(legend.map(|legend| legend_view(legend, t, cx)));
    let body = match chart {
        None => note(costs::NO_SPEND_TEXT, t),
        Some(chart) => plot(&chart, t, cx),
    };
    boxed(t)
        .driver_id(|| "costs-chart".to_owned())
        .child(heading)
        .child(body)
}

fn legend_view(legend: String, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(ui_px(cx, 11.0))
        .text_color(gpui::rgb(t.text_2))
        .child(
            div()
                .w(px(16.0))
                .h(px(0.0))
                .border_t_1()
                .border_dashed()
                .border_color(line_colour(t)),
        )
        .child(legend)
}

/// The provider's legend: an ochre swatch and its name.
fn swatch_legend(label: String, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(ui_px(cx, 11.0))
        .text_color(gpui::rgb(t.text_2))
        .child(
            div()
                .flex_none()
                .size(px(8.0))
                .rounded(px(2.0))
                .bg(gpui::rgb(t.ochre)),
        )
        .child(label)
}

/// The subscriptions line's colour: the asking colour at 70%.
fn line_colour(t: &UiTheme) -> Rgba {
    Rgba {
        a: LINE_OPACITY,
        ..gpui::rgb(t.asking)
    }
}

/// A part of the scale as a layout fraction.
fn fraction(part: f64) -> f32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a part between 0 and 1 of the chart's height"
    )]
    let part = part.clamp(0.0, 1.0) as f32;
    part
}

/// The y labels, the bars with the dashed line over them, and the x labels.
fn plot(chart: &Chart, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let axis = div()
        .flex_none()
        .w(px(36.0))
        .h(px(CHART_HEIGHT))
        .flex()
        .flex_col()
        .justify_between()
        .items_end()
        .text_size(ui_px(cx, CAPS_TEXT))
        .text_color(gpui::rgb(t.faint))
        .child(chart.top.clone())
        .child("$0");
    div().flex().gap(px(6.0)).child(axis).child(
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(bars_area(chart, t))
            .child(x_labels(chart, t, cx)),
    )
}

fn bars_area(chart: &Chart, t: &UiTheme) -> Div {
    let last = chart.bars.len().saturating_sub(1);
    let bars = chart.bars.iter().enumerate().map(|(index, share)| {
        let dispatch = chart.dispatch.get(index).copied().unwrap_or_default();
        let total = share + dispatch;
        let top = if total > 0.0 { dispatch / total } else { 0.0 };
        div()
            .flex_1()
            .h(relative(fraction(total)))
            .flex()
            .flex_col()
            .rounded_t(px(2.0))
            .overflow_hidden()
            .opacity(if index == last { 1.0 } else { BAR_OPACITY })
            .child(
                div()
                    .flex_none()
                    .h(relative(fraction(top)))
                    .bg(gpui::rgb(t.ochre)),
            )
            .child(div().flex_1().bg(gpui::rgb(t.periwinkle)))
    });
    let colour = line_colour(t);
    div()
        .relative()
        .h(px(CHART_HEIGHT))
        .flex()
        .items_end()
        .gap(px(2.0))
        .children(bars)
        .children(chart.line.map(|line| {
            let line = fraction(line);
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| paint_dashes(bounds, line, colour, window),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        }))
}

/// A dashed horizontal line across `bounds` at `line` of its height from
/// the bottom.
fn paint_dashes(bounds: Bounds<Pixels>, line: f32, colour: Rgba, window: &mut Window) {
    let width = bounds.size.width / px(1.0);
    let height = bounds.size.height / px(1.0);
    let y = height * (1.0 - line);
    let mut x = 0.0;
    while x < width {
        let mut path = PathBuilder::stroke(px(1.0));
        path.move_to(bounds.origin + point(px(x), px(y)));
        path.line_to(bounds.origin + point(px((x + DASH).min(width)), px(y)));
        match path.build() {
            Ok(path) => window.paint_path(path, colour),
            Err(err) => tracing::warn!("the costs chart's line did not build: {err:?}"),
        }
        x += DASH * 2.0;
    }
}

fn x_labels(chart: &Chart, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let last = chart.bars.len().saturating_sub(1);
    let height = ui_px(cx, 14.0);
    let today = t.text;
    let cells = (0..chart.bars.len()).map(|index| {
        let label = chart
            .labels
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, label)| label.clone());
        div()
            .flex_1()
            .relative()
            .h(height)
            .children(label.map(|label| {
                let text = div().absolute().top_0().whitespace_nowrap().child(label);
                if index == last {
                    text.right_0().text_color(gpui::rgb(today))
                } else {
                    text.left_0()
                }
            }))
    });
    div()
        .flex()
        .gap(px(2.0))
        .text_size(ui_px(cx, CAPS_TEXT))
        .text_color(gpui::rgb(t.faint))
        .children(cells)
}

/// A figure cell, right-aligned.
fn figure_cell(text: String, colour: u32) -> Div {
    sized_figure_cell(text, colour, FIGURE_WIDTH)
}

/// A figure cell `width` px wide, right-aligned.
fn sized_figure_cell(text: String, colour: u32, width: f32) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .flex()
        .justify_end()
        .text_color(gpui::rgb(colour))
        .child(text)
}

/// A table's first cell, which takes the room the figures leave.
fn name_cell(text: String) -> Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .child(text)
}

/// A table's heading row; the figure columns from `wide_from` on are the
/// dispatched runs' wider ones.
fn head_row(first: &'static str, figures: Vec<String>, wide_from: usize, t: &UiTheme) -> Div {
    div()
        .flex()
        .gap(px(6.0))
        .text_color(gpui::rgb(t.text_2))
        .child(name_cell(first.to_owned()))
        .children(figures.into_iter().enumerate().map(|(index, label)| {
            let width = if index < wide_from {
                FIGURE_WIDTH
            } else {
                DISPATCH_WIDTH
            };
            sized_figure_cell(label, t.text_2, width)
        }))
}

fn repo_line(row: RepoRow, accent: Option<u32>, t: &UiTheme) -> Div {
    let name = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .children(accent.map(|accent| {
            div()
                .flex_none()
                .size(px(8.0))
                .rounded(px(2.0))
                .bg(gpui::rgb(accent))
        }))
        .child(name_cell(row.label));
    let base = if row.matched { t.text } else { t.text_2 };
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_color(gpui::rgb(base))
        .child(name)
        .children(row.cells.into_iter().map(|cell| {
            let colour = if cell == costs::DASH { t.faint } else { base };
            figure_cell(cell, colour)
        }))
        .children(row.dispatch.map(|cell| {
            let colour = if cell == costs::DASH {
                t.faint
            } else {
                t.ochre
            };
            sized_figure_cell(cell, colour, DISPATCH_WIDTH)
        }))
}

fn day_line(row: DayRow, bold: FontWeight, t: &UiTheme) -> Div {
    div()
        .flex()
        .gap(px(6.0))
        .child(name_cell(row.label).when(row.today, |cell| cell.font_weight(bold)))
        .child(figure_cell(row.share, t.text))
        .children(row.dispatch.into_iter().flat_map(|(dispatch, total)| {
            let colour = if dispatch == costs::DASH {
                t.faint
            } else {
                t.ochre
            };
            [figure_cell(dispatch, colour), figure_cell(total, t.text)]
        }))
        .child(figure_cell(row.api, t.faint))
        .child(figure_cell(row.sessions, t.text_2))
}

fn session_head(t: &UiTheme) -> Div {
    div()
        .flex()
        .gap(px(6.0))
        .text_color(gpui::rgb(t.text_2))
        .child(name_cell("Session".to_owned()))
        .child(div().flex_none().w(px(REPO_WIDTH)).child("Repository"))
        .child(figure_cell("Share".to_owned(), t.text_2))
        .child(figure_cell("API prices".to_owned(), t.text_2))
}

fn session_line(row: SessionRow, t: &UiTheme) -> Div {
    let base = if row.other { t.text_2 } else { t.text };
    div()
        .flex()
        .gap(px(6.0))
        .text_color(gpui::rgb(base))
        .child(name_cell(row.label))
        .child(
            div()
                .flex_none()
                .w(px(REPO_WIDTH))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(gpui::rgb(t.text_2))
                .child(row.repo),
        )
        .child(figure_cell(row.share, base))
        .child(figure_cell(row.api, t.faint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_joining_host_only_marks_a_rerun() {
        let mut ui = CostsUi::default();
        assert!(ui.joined(), "with no round under way one may start now");
        assert!(!ui.rerun);
        let (round, _) = Round::start(
            vec![HostKey::Local, HostKey::Remote("b".to_owned())],
            Vec::new(),
        );
        ui.round = Some(round);
        assert!(!ui.joined(), "mid-round no round starts");
        assert!(ui.rerun, "the next round is marked");
        assert!(
            ui.round
                .as_ref()
                .is_some_and(|round| !round.host_reset(&HostKey::Remote("c".to_owned()))),
            "the round's hosts stay as they were"
        );
    }
}
