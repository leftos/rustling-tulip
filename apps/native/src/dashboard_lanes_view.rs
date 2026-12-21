//! The Dashboard's By repo view: the Need you column, the lanes' heading with the
//! track legend and `Show all lanes`, then a lane per repo or workspace from
//! `dashboard_lanes` (its head with the swatch, name and counts beside the
//! chart of one bar per session and dispatch run over the last two hours and
//! its caption, then a repo's plan strip, then its session rows, each Working
//! row's agent tree nested under it), and last the No live agent table. A lane row click opens By
//! status with the drawer under that session's row.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px,
};
use protocol::AgentNode;

use crate::RootView;
use crate::activity_track::{BarRun, HoldTick, LegendEntry, LegendMark, TrackWindow, legend};
use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::dashboard::{self, DashboardRow, GroupKind};
use crate::dashboard_lanes::{
    ANSWER_IN_NEED_YOU, LANE_HOURS, Lane, LaneBar, LanePlan, LaneSession, LaneSource, Lanes,
    NO_LIVE_HEADING, NextIssue, NoLiveRow, OPEN_PLAN, SHOW_ALL_LANES, lanes,
};
use crate::dashboard_rows::{Columns, DASH, RowCells, row_cells};
use crate::dashboard_view::{
    CONTEXT_W, COST_W, DIMMED, GLYPH_W, LINEAR_W, NOW_SHARE, ROW_MIN_H, RUN_W, SESSION_W,
    SMALL_TEXT, context_cell, fixed, flexible, flexible_weighted, grid_line, hold_tick, line_text,
    nested_row, now_cell, numbers, row_columns, session_cell, track_bar, track_run,
};
use crate::driver_id::DriverId as _;
use crate::fonts::DEFAULT_FAMILY;
use crate::sidebar::{Container, ContainerKind, sort_containers};
use crate::status_glyph::{GlyphSize, glyph_view};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};

/// A chart bar's label column.
const BAR_LABEL_W: f32 = 150.0;
/// The lane head's column of swatch, name, counts and caption.
const LANE_HEAD_W: f32 = 240.0;
/// A chart bar's height.
const LANE_BAR_H: f32 = 8.0;
/// The lane's swatch.
const SWATCH: f32 = 10.0;
/// The lanes' margin from the view's sides.
const LANE_MARGIN: f32 = 14.0;
/// The gap between two parts of a lane's plan strip.
const STRIP_GAP: f32 = 12.0;
/// A priority bar's width, the first one's height and each next one's rise.
const PRIORITY_BAR_W: f32 = 3.0;
const PRIORITY_BAR_H: f32 = 4.0;
const PRIORITY_BAR_RISE: f32 = 2.5;

impl RootView {
    /// A lane row's click: By status, saved like a toggle press, with the
    /// drawer under `session_id`'s row open and the row scrolled to the top
    /// of the body, its drawer under it.
    fn open_lane_row_drawer(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !self.dashboard_drawer_open(session_id) {
            self.toggle_dashboard_drawer(session_id, cx);
        }
        self.scroll_by_status_to(session_id, cx);
    }

    /// The By repo lanes and the No live agent table, as the view draws them.
    #[must_use]
    pub fn dashboard_lanes(&self) -> Lanes {
        let model = dashboard::model(&self.sidebar, &self.dashboard_facts.facts());
        let mut listed: HashMap<&str, (GroupKind, &DashboardRow)> = HashMap::new();
        for kind in GroupKind::ALL {
            for row in model.rows(kind) {
                listed.insert(row.session_id.as_str(), (kind, row));
            }
        }
        let now = Utc::now();
        let accents = self.sidebar.session_accents();
        let ordered = sort_containers(
            self.sidebar.containers(),
            self.sidebar.repo_sort(),
            &self.sidebar.active_keys(),
        );
        let sources = ordered
            .into_iter()
            .map(|container| {
                let swatch = self.sidebar.container_accent(&container).or_else(|| {
                    container
                        .leaves
                        .iter()
                        .find_map(|leaf| accents.get(leaf.id.as_str()).copied())
                });
                let sessions = container
                    .leaves
                    .iter()
                    .filter_map(|leaf| listed.get(leaf.id.as_str()))
                    .filter_map(|&(kind, row)| self.lane_session(row, kind, now))
                    .collect();
                let plan = self.lane_plan(&container);
                LaneSource {
                    key: container.key,
                    name: container.name,
                    kind: container.kind,
                    swatch,
                    plan,
                    sessions,
                }
            })
            .collect();
        lanes(
            sources,
            self.dashboard_lanes_all,
            TrackWindow::new(now, LANE_HOURS),
        )
    }

    /// What `container`'s lane says of its plan: a git repo of This PC's,
    /// while its daemon serves the board.
    fn lane_plan(&self, container: &Container) -> Option<LanePlan> {
        let planned = container.kind == ContainerKind::Repo
            && !container.plain
            && container.host == HostKey::Local
            && self.plan_supported();
        planned
            .then(|| LanePlan::of(&self.plan_ui.store, &container.id))
            .flatten()
    }

    /// One listed session's lane row and bars: its own bar, then one per
    /// dispatch run in its facts' agent tree, whatever its group and whether
    /// or not its nested rows are drawn. A waiting row's now line points at
    /// the Need you column, which answers it.
    fn lane_session(
        &self,
        row: &DashboardRow,
        kind: GroupKind,
        now: DateTime<Utc>,
    ) -> Option<LaneSession<RowCells>> {
        let input = self.dashboard_row_input(row)?;
        let track = self
            .dashboard_tracks
            .track_for(&row.session_id, now, input.unseen);
        let mut cells = RowCells {
            track,
            ..row_cells(&input, kind, now)
        };
        if cells.asking {
            ANSWER_IN_NEED_YOU.clone_into(&mut cells.now);
        }
        let label = if cells.issue == DASH {
            cells.label.clone()
        } else {
            cells.issue.clone()
        };
        let mut bars = vec![LaneBar {
            key: format!("session-{}", cells.session_id),
            label,
            dispatch: false,
            track: cells.track.clone(),
        }];
        let mut runs = Vec::new();
        dispatch_nodes(
            input.facts.map_or(&[], |facts| facts.agents.as_slice()),
            &mut runs,
        );
        bars.extend(runs.into_iter().filter_map(|node| {
            let run = node.key.strip_prefix("dispatch:")?;
            Some(LaneBar {
                key: node.key.clone(),
                label: node.name.clone(),
                dispatch: true,
                track: self.dashboard_tracks.dispatch_track_for(run, now),
            })
        }));
        Some(LaneSession {
            row: cells,
            kind,
            bars,
        })
    }

    /// Flips `Show all lanes`.
    pub(crate) fn toggle_dashboard_lanes_all(&mut self, cx: &mut Context<Self>) {
        self.dashboard_lanes_all = !self.dashboard_lanes_all;
        cx.notify();
    }

    /// The By repo view, scrolled as one: the Need you column, the heading,
    /// the lanes, then the No live agent table while it has a row.
    pub(crate) fn dashboard_lanes_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let lanes = self.dashboard_lanes();
        let columns = row_columns(self.dashboard_width).map(|all| Columns {
            linear: all.linear,
            summary: false,
            activity: false,
            agents: false,
            track: false,
            context: all.context,
            cost: all.cost,
        });
        let need_you = self.dashboard_need_you(cx);
        let heading = lanes_heading(&lanes, self.dashboard_lanes_all, cx);
        let drawn: Vec<AnyElement> = match columns {
            Some(columns) => lanes
                .lanes
                .iter()
                .map(|lane| self.lane_element(lane, columns, cx))
                .collect(),
            None => Vec::new(),
        };
        div()
            .id("dashboard-lanes")
            .driver_id(|| "dashboard-lanes".to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .pb(px(20.0))
            .overflow_y_scroll()
            .child(need_you)
            .child(heading)
            .children(drawn)
            .when(!lanes.no_live.is_empty(), |view| {
                view.child(no_live_table(&lanes.no_live, cx))
            })
            .into_any_element()
    }

    /// One lane, tagged `dashboard-lane=<key>`: its head, its plan strip, then
    /// each session's row and the rows its agent tree nests under it; faded for a container
    /// with no listed session.
    fn lane_element(&self, lane: &Lane, columns: Columns, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let accents = self.sidebar.session_accents();
        let title_chips = self.title_chips();
        let mut body: Vec<AnyElement> = vec![lane_head(lane, cx)];
        if let Some(plan) = &lane.plan {
            let width = self.dashboard_width.unwrap_or_default();
            body.push(plan_strip(plan, width, cx).into_any_element());
        }
        for cells in &lane.rows {
            let accent = accents
                .get(cells.session_id.as_str())
                .copied()
                .unwrap_or(t.text_2);
            body.push(self.lane_row(cells, columns, accent, cx));
            let host = self.host_of_session(&cells.session_id);
            body.extend(cells.nested.iter().map(|nested| {
                let issue = title_chips.chip(&host, &nested.name);
                nested_row(&cells.session_id, nested, columns, issue.as_ref(), cx)
            }));
        }
        let selector = format!("dashboard-lane={}", lane.key);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .mx(px(LANE_MARGIN))
            .mt(px(10.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(gpui::rgb(t.card_edge))
            .overflow_hidden()
            .when(lane.faded, |view| view.opacity(DIMMED))
            .driver_id(move || selector)
            .children(body)
            .into_any_element()
    }

    /// A lane's session row, tagged `dashboard-lane-row-<id>`: glyph, label
    /// and branch, the Linear issue, the state over the now line, context,
    /// run and last activity, cost.
    fn lane_row(
        &self,
        cells: &RowCells,
        columns: Columns,
        accent: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let (offset, shift) = (
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
        );
        let id = cells.session_id.clone();
        let name = format!("dashboard-lane-row-{id}");
        let selector = name.clone();
        let mark = self.row_glyph(&id, &t);
        let host = self.host_of_session(&id);
        let issue = self.title_chips().chip(&host, &cells.label);
        let session = session_cell(cells, accent, &name, issue.as_ref(), cx);
        grid_line(div().id(SharedString::from(name.clone())))
            .driver_id(move || selector)
            .flex_none()
            .min_h(px(ROW_MIN_H))
            .py(px(5.0))
            .border_t_1()
            .border_color(gpui::rgb(t.line))
            .cursor_pointer()
            .when(cells.asking, |row| row.bg(gpui::rgba(t.ask_wash)))
            .hover(|style| style.bg(gpui::rgb(t.surface)))
            .child(fixed(GLYPH_W).child(glyph_view(
                mark,
                GlyphSize::Leaf,
                &format!("{name}-glyph"),
                &t,
            )))
            .child(fixed(SESSION_W).child(session))
            .when(columns.linear, |row| {
                row.child(
                    fixed(LINEAR_W).child(
                        line_text(&format!("{name}-issue"), &cells.issue)
                            .font_family(DEFAULT_FAMILY)
                            .font_weight(FontWeight::BOLD),
                    ),
                )
            })
            .child(
                flexible_weighted(NOW_SHARE)
                    .child(now_cell(offset, shift, cells, mark.shape, &name, &t)),
            )
            .when(columns.context, |row| {
                row.child(fixed(CONTEXT_W).child(context_cell(offset, cells, &t)))
            })
            .child(fixed(RUN_W).child(numbers(offset, &cells.run, &cells.last, &t)))
            .when(columns.cost, |row| {
                row.child(fixed(COST_W).child(numbers(offset, &cells.cost, &cells.tokens, &t)))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.open_lane_row_drawer(&id, cx);
            }))
            .into_any_element()
    }
}

/// The dispatch runs of an agent tree, depth first.
fn dispatch_nodes<'a>(nodes: &'a [AgentNode], found: &mut Vec<&'a AgentNode>) {
    for node in nodes {
        if node.key.starts_with("dispatch:") {
            found.push(node);
        }
        dispatch_nodes(&node.children, found);
    }
}

/// The lanes' heading, tagged `dashboard-lanes-heading`, the track legend
/// and `Show all lanes` (`dashboard-lanes-show-all`), drawn pressed while on.
fn lanes_heading(lanes: &Lanes, show_all: bool, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let entries: Vec<Div> = legend()
        .into_iter()
        .map(|entry| legend_item(entry, &t))
        .collect();
    let button = outlined_button(
        offset,
        shift,
        "dashboard-lanes-show-all",
        ButtonSize::Compact,
        true,
        Layer::Base,
        &t,
    )
    .text_color(gpui::rgb(t.text_2))
    .when(show_all, |button| {
        button.bg(gpui::rgb(t.chip)).text_color(gpui::rgb(t.text))
    })
    .child(SHOW_ALL_LANES)
    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
        this.toggle_dashboard_lanes_all(cx);
    }));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(14.0))
        .px(px(LANE_MARGIN))
        .pt(px(12.0))
        .child(
            div()
                .flex_none()
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .driver_id(|| "dashboard-lanes-heading".to_owned())
                .child(lanes.heading()),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .min_w(px(0.0))
                .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
                .text_color(gpui::rgb(t.subtle))
                .children(entries),
        )
        .child(button)
}

/// One legend entry: its mark as a bar draws it, then its label.
fn legend_item(entry: LegendEntry, t: &UiTheme) -> Div {
    let mark = div()
        .relative()
        .flex_none()
        .w(px(12.0))
        .h(px(LANE_BAR_H))
        .overflow_hidden();
    let mark = match entry.mark {
        LegendMark::Run(kind) => mark.child(track_run(
            &format!("legend-{}", entry.label),
            &BarRun {
                start: 0.0,
                width: 1.0,
                kind,
            },
            t,
        )),
        LegendMark::Hold => mark.child(hold_tick(
            HoldTick {
                at: 0.4,
                open: true,
            },
            t,
        )),
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .child(mark)
        .child(entry.label)
}

/// A lane's head, tagged `dashboard-lane-head=<key>` (`dashboard-lane-faded=<key>`
/// for a faded lane): the swatch, name, counts and caption (none while no bar
/// has a record) beside the chart.
fn lane_head(lane: &Lane, cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let small = crate::fonts::ui_px_at(offset, SMALL_TEXT);
    let key = &lane.key;
    let head_id = if lane.faded {
        format!("dashboard-lane-faded={key}")
    } else {
        format!("dashboard-lane-head={key}")
    };
    let swatch_id = format!("dashboard-lane-swatch={key}");
    let counts_id = format!("dashboard-lane-counts={key}");
    let caption_id = format!("dashboard-lane-caption={key}");
    let caption = lane.caption.as_ref().map(|caption| {
        line_text(&caption_id, caption)
            .text_size(small)
            .text_color(gpui::rgb(t.subtle))
            .driver_id(move || caption_id)
    });
    let info = fixed(LANE_HEAD_W)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w(px(0.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(SWATCH))
                        .rounded(px(2.0))
                        .bg(gpui::rgb(lane.swatch.unwrap_or(t.border)))
                        .driver_id(move || swatch_id),
                )
                .child(
                    line_text(&format!("dashboard-lane-name={key}"), &lane.name)
                        .flex_1()
                        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD)),
                ),
        )
        .child(
            div()
                .text_size(small)
                .text_color(gpui::rgb(t.text_2))
                .driver_id(move || counts_id)
                .child(lane.counts()),
        )
        .children(caption);
    div()
        .flex()
        .gap(px(16.0))
        .px(px(LANE_MARGIN))
        .py(px(10.0))
        .bg(gpui::rgb(t.surface))
        .driver_id(move || head_id)
        .child(info)
        .child(lane_chart(lane, offset, &t))
        .into_any_element()
}

/// A repo lane's plan strip, tagged `lane-plan-<repo>`, in a view `width` px
/// wide: the To do count, the issues next up, how many more there are and
/// Open plan (`lane-open-plan-<repo>`). Only the issues' titles give way.
fn plan_strip(plan: &LanePlan, width: f32, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let repo = &plan.repo_id;
    let selector = format!("lane-plan-{repo}");
    let shown = plan.shown(width);
    let issues: Vec<Stateful<Div>> = shown
        .iter()
        .map(|issue| next_issue(repo, issue, cx))
        .collect();
    let more = plan
        .more_text(shown.len())
        .map(|words| strip_words(&format!("lane-plan-more-{repo}"), words));
    let target = repo.clone();
    let button = outlined_button(
        offset,
        shift,
        &format!("lane-open-plan-{repo}"),
        ButtonSize::Compact,
        true,
        Layer::Base,
        &t,
    )
    .flex_none()
    .child(OPEN_PLAN)
    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.open_plan_on_repo(&target, window, cx);
    }));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(STRIP_GAP))
        .px(px(LANE_MARGIN))
        .py(px(6.0))
        .border_t_1()
        .border_color(gpui::rgb(t.line))
        .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
        .text_color(gpui::rgb(t.text_2))
        .driver_id(move || selector)
        .child(
            strip_words(&format!("lane-plan-todo-{repo}"), plan.todo_text())
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD)),
        )
        .child(flexible().flex().gap(px(STRIP_GAP)).children(issues))
        .children(more)
        .child(button)
}

/// Words of a plan strip that never shrink, tagged `<name>=<words>`.
fn strip_words(name: &str, words: String) -> Div {
    let tag = format!("{name}={words}");
    div()
        .flex_none()
        .whitespace_nowrap()
        .driver_id(move || tag)
        .child(words)
}

/// One issue of `repo`'s plan strip, tagged `lane-next-<repo>-<identifier>`:
/// its priority mark, identifier and title, an equal share of the strip. A
/// click opens the Plan tab on the repo, as Open plan does.
fn next_issue(repo: &str, issue: &NextIssue, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let name = format!("lane-next-{repo}-{}", issue.identifier);
    let title_id = format!("{name}-title");
    let selector = name.clone();
    let repo = repo.to_owned();
    flexible()
        .id(SharedString::from(name))
        .driver_id(move || selector)
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .children(priority_mark(issue.priority, shift, &t))
        .child(
            div()
                .flex_none()
                .font_family(DEFAULT_FAMILY)
                .text_color(gpui::rgb(t.subtle))
                .child(issue.identifier.clone()),
        )
        .child(line_text(&title_id, &issue.title).flex_1())
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.open_plan_on_repo(&repo, window, cx);
        }))
}

/// The mark of Linear's `priority`, as a Plan card draws it: `!` for Urgent,
/// one to three lit bars for Low to High, none without a priority.
fn priority_mark(priority: u8, shift: i8, t: &UiTheme) -> Option<Div> {
    let frame = div().flex().flex_none();
    match priority {
        1 => Some(
            frame
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::BOLD))
                .text_color(gpui::rgb(t.danger))
                .child("!"),
        ),
        2..=4 => {
            let lit = 5 - priority;
            let bars = [0_u8, 1, 2].map(|at| {
                div()
                    .w(px(PRIORITY_BAR_W))
                    .h(px(PRIORITY_BAR_H + PRIORITY_BAR_RISE * f32::from(at)))
                    .rounded(px(1.0))
                    .bg(gpui::rgb(if at < lit { t.text_2 } else { t.line_strong }))
            });
            Some(frame.items_end().gap(px(1.5)).children(bars))
        }
        _ => None,
    }
}

/// The lane's chart: a labelled bar per session and dispatch run over the
/// axis from two hours ago to now.
fn lane_chart(lane: &Lane, offset: i8, t: &UiTheme) -> Div {
    let small = crate::fonts::ui_px_at(offset, SMALL_TEXT);
    let bars: Vec<Div> = lane
        .bars
        .iter()
        .map(|bar| lane_bar(bar, offset, t))
        .collect();
    let axis = div()
        .flex()
        .gap(px(8.0))
        .text_size(small)
        .text_color(gpui::rgb(t.subtle))
        .child(fixed(BAR_LABEL_W))
        .child(
            flexible()
                .flex()
                .justify_between()
                .child(format!("{LANE_HOURS}h ago"))
                .child("now"),
        );
    flexible()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .children(bars)
        .child(axis)
}

/// One chart bar, tagged `dashboard-lane-bar=<key>`: its label, a dispatch
/// run's in lilac, then its runs and hold ticks, empty while no record of it
/// is held.
fn lane_bar(bar: &LaneBar, offset: i8, t: &UiTheme) -> Div {
    let selector = format!("dashboard-lane-bar={}", bar.key);
    let label = line_text(&format!("{selector}-label"), &bar.label)
        .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
        .text_color(gpui::rgb(if bar.dispatch { t.lilac } else { t.text_2 }));
    let id = format!("lane-{}", bar.key);
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .driver_id(move || selector)
        .child(fixed(BAR_LABEL_W).child(label))
        .child(
            flexible()
                .h(px(LANE_BAR_H))
                .rounded(px(2.0))
                .overflow_hidden()
                .bg(gpui::rgb(t.chip))
                .when_some(bar.track.as_ref(), |cell, track| {
                    cell.child(track_bar(&id, track, t))
                }),
        )
}

/// The No live agent table, tagged `dashboard-nolive`: a row per container
/// with no listed session (`dashboard-nolive-row=<key>`), its name.
fn no_live_table(rows: &[NoLiveRow], cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .mx(px(LANE_MARGIN))
        .mt(px(18.0))
        .driver_id(|| "dashboard-nolive".to_owned())
        .child(
            div()
                .pb(px(6.0))
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(t.text_2))
                .child(NO_LIVE_HEADING),
        )
        .children(rows.iter().map(|row| {
            let selector = format!("dashboard-nolive-row={}", row.key);
            div()
                .flex()
                .items_center()
                .px(px(10.0))
                .py(px(6.0))
                .border_t_1()
                .border_color(gpui::rgb(t.line))
                .driver_id(move || selector)
                .child(row.name.clone())
        }))
}
