//! The Dashboard tab: the header strip with its count pills, day figures and
//! view toggle, the queue strip while a session waits, then the chosen view.
//! Compact draws in `dashboard_compact_view`, By repo in
//! `dashboard_lanes_view`; By status draws here: the
//! column header, then each group's heading and its two-line rows, a Working
//! row's agent tree nested below it. Every text and number comes from
//! `dashboard_rows`; this file only lays them out. A row click toggles the
//! drawer docked under it, whose `Go to pane` shows the session's pane and
//! whose `Open diff` opens its first changed file; a queue chip click scrolls its row into view (from
//! Compact it first opens By status), and while the tab is active a timer
//! repaints the ages; the day figures shrink before the view toggle moves.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, FontWeight, Keystroke, PathBuilder, Pixels,
    SharedString, StyledText, Window, canvas, div, point, prelude::*, px, relative,
};
use protocol::{SessionMode, SessionStatus, TabContent};

use crate::activity_track::{BarRun, HoldTick, RunKind, Track};
use crate::buttons::{ButtonSize, Layer, outlined_button, primary_button};
use crate::dashboard::{self, DashboardRow, GroupKind, HeaderCounts};
use crate::dashboard_facts::HostTracks;
use crate::dashboard_rows::{
    AccountsChip, AskBlock, AskChoice, Columns, DASH, DRAWER_ENDED, DRAWER_LINEAR, DRAWER_LOADING,
    DRAWER_PROMPT, DRAWER_SUMMARY, DRAWER_WORK, DrawerCells, DrawerLinear, GO_TO_PANE,
    HeaderFigures, NO_LINEAR_ISSUE, NOTHING_YET, NestedRow, OPEN_DIFF, QUEUE_HINT, QueueChip,
    RowCells, RowInput, accounts_chip, agent_glyph, count_label, header_figures, header_pills,
    middle_ellipsis, queue_chips, row_cells, visible_columns,
};
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::DEFAULT_FAMILY;
use crate::linear_card::TitleChip;
use crate::linear_card_view::{framed_issue_chip, issue_target};
use crate::sidebar::DashboardView;
use crate::status_glyph::{Glyph, GlyphSize, Shape, glyph, glyph_view, marker_mode};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, UI_TEXT_SIZE, tooltip};

/// The grid's columns, as the mock sizes them; Now and Summary share what is
/// left. Fixed: the columns of every row must line up.
pub(crate) const GLYPH_W: f32 = 30.0;
pub(crate) const SESSION_W: f32 = 232.0;
pub(crate) const LINEAR_W: f32 = 248.0;
const AGENTS_W: f32 = 176.0;
pub(crate) const CONTEXT_W: f32 = 74.0;
const ACTIVITY_W: f32 = 70.0;
const TRACK_W: f32 = 150.0;
pub(crate) const RUN_W: f32 = 72.0;
pub(crate) const COST_W: f32 = 66.0;
const GAP: f32 = 12.0;
/// Now takes two shares of the width left over and Summary one, so Now
/// keeps room for its state word, age and stuck flags.
pub(crate) const NOW_SHARE: f32 = 2.0;
pub(crate) const SUMMARY_SHARE: f32 = 1.0;
const PAD_LEFT: f32 = 14.0;
const PAD_RIGHT: f32 = 18.0;
pub(crate) const ROW_MIN_H: f32 = 46.0;
const SUBROW_H: f32 = 23.0;
const COLUMNS_H: f32 = 26.0;
/// A header count pill's height and the pills box's, so a pill that does not
/// fit whole wraps onto a hidden second line: the line height of 12 px text
/// plus the pill's padding and border, measured at the default text size.
const PILL_H: f32 = 27.5;
/// A row's second line and the smaller figures.
pub(crate) const SMALL_TEXT: f32 = 11.5;
/// The column header's and the group headings' capitals.
const CAPS_TEXT: f32 = 10.5;
/// The context bar's size.
const BAR_W: f32 = 38.0;
const BAR_H: f32 = 5.0;
/// The two-hour bar's height.
const TRACK_BAR_H: f32 = 8.0;
/// A hold tick's width.
const TICK_W: f32 = 2.0;
/// The gap hatch's spacing along the bar and its stroke.
const HATCH_STEP: f32 = 4.0;
const HATCH_STROKE: f32 = 1.0;
/// A finished nested node draws this opaque.
pub(crate) const DIMMED: f32 = 0.55;
/// The repaint interval while some age is under a minute.
const FAST_REPAINT: Duration = Duration::from_secs(1);
/// The repaint interval once every age reads in minutes.
const SLOW_REPAINT: Duration = Duration::from_secs(30);
const FRESH_BELOW_SECONDS: i64 = 60;

impl RootView {
    /// The facts and snapshot a listed row reads.
    pub(crate) fn dashboard_row_input<'a>(&'a self, row: &'a DashboardRow) -> Option<RowInput<'a>> {
        let session = self.sidebar.session(&row.session_id)?;
        Some(RowInput {
            row,
            session,
            facts: self.dashboard_facts.facts_for(&row.session_id),
            agents: self.sidebar.session_label_agents(&row.session_id),
            unseen: self.sidebar.is_unseen(&row.session_id),
            prompt: self.chat.held_prompt(&row.session_id),
            drawer_open: self.dashboard_drawer_open(&row.session_id),
        })
    }

    /// The By status view's groups in display order, each as its heading and
    /// the cells of its rows, as the view draws them.
    #[must_use]
    pub fn dashboard_view_rows(&self) -> Vec<(&'static str, Vec<RowCells>)> {
        let model = dashboard::model(&self.sidebar, &self.dashboard_facts.facts());
        let now = Utc::now();
        GroupKind::ALL
            .into_iter()
            .map(|kind| {
                let rows = model
                    .rows(kind)
                    .iter()
                    .filter_map(|row| self.dashboard_row_input(row))
                    .map(|input| {
                        let track = self.dashboard_tracks.track_for(
                            &input.row.session_id,
                            now,
                            input.unseen,
                        );
                        let mut cells = RowCells {
                            track,
                            ..row_cells(&input, kind, now)
                        };
                        self.fill_issue(&mut cells, now);
                        dispatch_tracks(&self.dashboard_tracks, &mut cells.nested, now);
                        cells
                    })
                    .collect();
                (kind.heading(), rows)
            })
            .collect()
    }

    /// Fill `cells`' Linear state and title from its host's copy of its
    /// issue, with ages counted to `now`; a key with no copy, or on a host
    /// with no key, keeps them empty, so the key is drawn alone.
    fn fill_issue(&self, cells: &mut RowCells, now: DateTime<Utc>) {
        if cells.issue == DASH {
            return;
        }
        let host = self.host_of_session(&cells.session_id);
        let card = self.linear_issues.card(&host, &cells.issue, "", now);
        let Some(title) = card.title else {
            return;
        };
        cells.issue_state_color = card.state.as_ref().and_then(|state| state.color);
        cells.issue_state = card.state.map(|state| state.name);
        cells.issue_title = Some(title);
    }

    /// The queue strip's chips, longest wait first; empty hides the strip.
    #[must_use]
    pub fn dashboard_queue(&self) -> Vec<QueueChip> {
        let model = dashboard::model(&self.sidebar, &self.dashboard_facts.facts());
        let waits: Vec<RowInput<'_>> = model
            .waits()
            .iter()
            .filter_map(|row| self.dashboard_row_input(row))
            .collect();
        queue_chips(&waits, Utc::now())
    }

    /// The queue strip's accounts chip, while the accounts run dry later or
    /// are blocked now.
    #[must_use]
    pub fn dashboard_accounts_chip(&self) -> Option<AccountsChip> {
        accounts_chip(self.fleet_card().as_ref())
    }

    /// The header's day figures, `None` while they are not known.
    #[must_use]
    pub fn dashboard_figures(&self) -> Option<HeaderFigures> {
        self.dashboard_facts
            .store(&HostKey::Local)
            .and_then(|store| header_figures(store, Utc::now()))
    }

    /// The columns the view's last laid-out width shows; every one before
    /// the first layout.
    #[must_use]
    pub fn dashboard_columns(&self) -> Columns {
        visible_columns(self.dashboard_width.unwrap_or(f32::INFINITY))
    }

    /// Opens By status, saved like a toggle press, and scrolls
    /// `session_id`'s row to the top of its body, any drawer under it
    /// following. The scroll waits for the body's layout (`scroll_probe`).
    pub(crate) fn scroll_by_status_to(&mut self, session_id: &str, cx: &mut Context<Self>) {
        self.set_dashboard_view(DashboardView::ByStatus, cx);
        self.dashboard_scroll_to = Some(session_id.to_owned());
        cx.notify();
    }

    /// Shows the Dashboard's `view`, saving the choice when it changed, and
    /// starts or ends the watch on the Plan board the By repo lanes draw.
    pub(crate) fn set_dashboard_view(&mut self, view: DashboardView, cx: &mut Context<Self>) {
        if self.sidebar.set_dashboard_view(view) {
            self.save_ui();
        }
        self.sync_plan_watch(cx);
        cx.notify();
    }

    /// The keys of the view toggle, the Dashboard's one keyboard stop, in the
    /// main window: Tab reaches it while no drawn field or control holds the
    /// keyboard (a pane the tab change left behind is not drawn),
    /// Left and Right move one view without wrapping, Enter and Space step
    /// to the next view, By status wrapping to Compact, each once per press
    /// (a `held` repeat does nothing), and Tab or Escape leaves it, Escape also
    /// dropping Esc's one-click arms as it does anywhere else. `false` for
    /// any other key, so it goes on its way.
    pub(crate) fn on_dashboard_toggle_key(
        &mut self,
        ks: &Keystroke,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let dashboard = self
            .tabs
            .active_tab()
            .is_some_and(|tab| matches!(tab.content, TabContent::Dashboard));
        let plain = !(ks.modifiers.control || ks.modifiers.alt || ks.modifiers.platform);
        if !dashboard || !plain || !self.is_main_window(window) {
            return false;
        }
        if !self.dashboard_toggle_focus.is_focused(window) {
            let field_has_focus =
                self.root_focus.contains_focused(window, cx) && !self.root_focus.is_focused(window);
            if ks.key != "tab" || field_has_focus {
                return false;
            }
            self.dashboard_toggle_focus.focus(window, cx);
            cx.notify();
            return true;
        }
        let current = self.sidebar.dashboard_view();
        match ks.key.as_str() {
            "left" | "right" | "enter" | "space" if held => {}
            "left" => self.set_dashboard_view(current.left(), cx),
            "right" => self.set_dashboard_view(current.right(), cx),
            "enter" | "space" => self.set_dashboard_view(current.next(), cx),
            "tab" => {
                self.root_focus.focus(window, cx);
                cx.notify();
            }
            "escape" => {
                self.disarm_escape_arms();
                self.root_focus.focus(window, cx);
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    /// The By status view: its sticky column header, the scrolled body and
    /// the probe that carries out a pending scroll to a row.
    fn by_status_body(&self, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let t = theme(cx);
        let columns = self.dashboard_columns();
        let mut body: Vec<AnyElement> = Vec::new();
        if let Some(rows) = row_columns(self.dashboard_width) {
            self.status_rows(rows, &t, &mut body, cx);
        }
        let header = column_header(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            columns,
            &t,
        )
        .into_any_element();
        let scrolled = div()
            .id("dashboard-body")
            .debug_selector(|| "dashboard-body".to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .pb(px(20.0))
            .overflow_y_scroll()
            .track_scroll(&self.dashboard_scroll)
            .children(body)
            .into_any_element();
        [header, scrolled, scroll_probe(cx).into_any_element()]
    }

    /// The groups, their rows, the drawers under them and their asks, in
    /// `columns`' column set.
    fn status_rows(
        &self,
        columns: Columns,
        t: &UiTheme,
        body: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let accents = self.sidebar.session_accents();
        let groups = self.dashboard_view_rows();
        for (heading, rows) in groups {
            body.push(group_heading(
                crate::fonts::ui_text_size(cx),
                crate::fonts::ui_weight_shift(cx),
                heading,
                rows.len(),
                t,
            ));
            for cells in &rows {
                let accent = accents
                    .get(cells.session_id.as_str())
                    .copied()
                    .unwrap_or(t.text_2);
                body.push(self.dashboard_row(cells, columns, accent, cx));
                if let Some(drawer) = self.dashboard_drawer(&cells.session_id) {
                    body.push(drawer_element(&drawer, self.dashboard_width, cx));
                }
                if let Some(ask) = &cells.ask {
                    let answer_out = self
                        .sidebar
                        .session(&ask.session_id)
                        .is_some_and(|session| self.dashboard_answers.is_out_any_host(session));
                    body.push(ask_block_element(ask, answer_out, cx));
                }
                let host = self.host_of_session(&cells.session_id);
                let title_chips = self.title_chips();
                body.extend(cells.nested.iter().map(|nested| {
                    let issue = title_chips.chip(&host, &nested.name);
                    nested_row(&cells.session_id, nested, columns, issue.as_ref(), cx)
                }));
            }
        }
    }

    /// The Dashboard tab's body.
    pub(crate) fn dashboard_tab_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let counts = self.dashboard_header_counts();
        let chips = self.dashboard_queue();
        let accounts = self.dashboard_accounts_chip();
        let strip = !chips.is_empty() || accounts.as_ref().is_some_and(|chip| chip.blocked);
        let view: Vec<AnyElement> = match self.sidebar.dashboard_view() {
            DashboardView::ByStatus => self.by_status_body(cx).into_iter().collect(),
            DashboardView::Compact => vec![self.dashboard_compact_element(cx)],
            DashboardView::ByRepo => vec![self.dashboard_lanes_element(cx)],
        };
        let toggle = self.dashboard_view_toggle(cx);
        let offset = crate::fonts::ui_text_size(cx);
        let shift = crate::fonts::ui_weight_shift(cx);
        let tail = self.header_tail(offset, shift, &t, cx);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_w(px(0.0))
            .bg(gpui::rgb(t.ground))
            .text_size(crate::fonts::ui_px(cx, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text))
            .driver_id(|| "dashboard-view".to_owned())
            .child(header_strip(offset, shift, counts, tail, &t).child(toggle))
            .when(strip, |view| {
                view.child(queue_strip(&chips, accounts.as_ref(), cx))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(size_probe(cx))
                    .children(view),
            )
            .into_any_element()
    }

    /// What the header draws after its count pills: the day's figures once
    /// known, with This PC's Today share split out when it reports costs.
    fn header_tail(
        &self,
        offset: i8,
        shift: i8,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> HeaderTail {
        let Some(figures) = self.dashboard_figures() else {
            return HeaderTail::Unknown;
        };
        match self.costs_today_figure(offset, shift, t, cx) {
            Some((today, api)) => HeaderTail::Costs {
                today,
                api,
                figures: figures_view(offset, shift, figures, true, t),
            },
            None => HeaderTail::Figures(figures_view(offset, shift, figures, false, t)),
        }
    }

    /// The header's Today figure once This PC reports costs: the share, a
    /// click target that opens the Costs tab and never shrinks, and the API
    /// figure muted beside it, which opens the tab too and gives way first.
    fn costs_today_figure(
        &self,
        offset: i8,
        shift: i8,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let (share, api) = self.dashboard_costs_figure()?;
        let today = div()
            .id("dashboard-figure-costs")
            .driver_id(|| "dashboard-figure-costs".to_owned())
            .flex()
            .flex_none()
            .gap(px(4.0))
            .text_size(crate::fonts::ui_px_at(offset, 12.0))
            .text_color(gpui::rgb(t.text_2))
            .cursor_pointer()
            .tooltip(tooltip("Open Costs"))
            .child("Today")
            .child(figure(shift, share, "share", t))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_or_focus_costs(window, cx);
            }));
        let api = div()
            .id("dashboard-figure-costs-api")
            .driver_id(|| "dashboard-figure-costs-api".to_owned())
            .flex_shrink(API_SHRINK)
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            // The header's 14 px gap less 10: 4 px after the share.
            .ml(px(-10.0))
            .text_size(crate::fonts::ui_px_at(offset, 12.0))
            .text_color(gpui::rgb(t.faint))
            .cursor_pointer()
            .tooltip(tooltip("Open Costs"))
            .child(format!("· {api} API-equiv"))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_or_focus_costs(window, cx);
            }));
        Some((today.into_any_element(), api.into_any_element()))
    }

    /// The status glyph of the row for session `id`.
    pub(crate) fn row_glyph(&self, id: &str, t: &UiTheme) -> Glyph {
        self.sidebar.session(id).map_or_else(
            || {
                glyph(
                    SessionStatus::Idle,
                    false,
                    SessionMode::Interactive,
                    false,
                    t,
                )
            },
            |s| {
                let up = self.sidebar.session_agent_up(s);
                glyph(
                    s.status,
                    s.background,
                    marker_mode(s.mode, up),
                    self.sidebar.is_unseen(&s.id),
                    t,
                )
            },
        )
    }

    /// One listed session's two-line row.
    fn dashboard_row(
        &self,
        cells: &RowCells,
        columns: Columns,
        accent: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let offset = crate::fonts::ui_text_size(cx);
        let id = cells.session_id.clone();
        let name = format!("dashboard-row-{id}");
        let mark = self.row_glyph(&id, &t);
        let asking = format!("{name}-asking");
        let selector = name.clone();
        let host = self.host_of_session(&id);
        let issue = self.title_chips().chip(&host, &cells.label);
        let session = session_cell(cells, accent, &name, issue.as_ref(), cx);
        grid_line(div().id(SharedString::from(name.clone())))
            .driver_id(move || selector)
            .relative()
            .flex_none()
            .min_h(px(ROW_MIN_H))
            .py(px(5.0))
            .border_t_1()
            .border_color(gpui::rgb(t.line))
            .cursor_pointer()
            .hover(|style| style.bg(gpui::rgb(t.surface)))
            .when(cells.asking, |row| {
                row.bg(gpui::rgba(t.ask_wash)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.0))
                        .bg(gpui::rgb(t.asking))
                        .driver_id(move || asking),
                )
            })
            .child(fixed(GLYPH_W).child(glyph_view(
                mark,
                GlyphSize::Leaf,
                &format!("{name}-glyph"),
                &theme(cx),
            )))
            .child(fixed(SESSION_W).child(session))
            .when(columns.linear, |row| {
                row.child(fixed(LINEAR_W).child(linear_cell(cells, &name, &t)))
            })
            .child(
                tagged_flexible(NOW_SHARE, format!("{name}-now-cell")).child(now_cell(
                    offset,
                    crate::fonts::ui_weight_shift(cx),
                    cells,
                    mark.shape,
                    &name,
                    &t,
                )),
            )
            .when(columns.summary, |row| {
                row.child(
                    tagged_flexible(SUMMARY_SHARE, format!("{name}-summary-cell"))
                        .child(summary_cell(offset, cells, &name, &t)),
                )
            })
            .when(columns.agents, |row| {
                row.child(
                    fixed(AGENTS_W)
                        .text_color(gpui::rgb(t.text_2))
                        .child(line_text(&format!("{name}-agents"), &cells.agents)),
                )
            })
            .when(columns.context, |row| {
                row.child(fixed(CONTEXT_W).child(context_cell(offset, cells, &t)))
            })
            .when(columns.activity, |row| {
                row.child(fixed(ACTIVITY_W).child(activity_cell(cells, &t)))
            })
            .when(columns.track, |row| {
                row.child(track_cell(offset, cells, &t))
            })
            .child(tagged_fixed(RUN_W, format!("{name}-run")).child(numbers(
                offset,
                &cells.run,
                &cells.last,
                &t,
            )))
            .when(columns.cost, |row| {
                row.child(tagged_fixed(COST_W, format!("{name}-cost")).child(numbers(
                    offset,
                    &cells.cost,
                    &cells.tokens,
                    &t,
                )))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_dashboard_drawer(&id, cx);
            }))
            .into_any_element()
    }

    /// Starts the ages' repaint when the Dashboard tab becomes active and
    /// drops it when another tab does.
    pub(crate) fn sync_dashboard_repaint(&mut self, cx: &mut Context<Self>) {
        if !self.dashboard_active() {
            self.dashboard_timer = None;
            return;
        }
        if self.dashboard_timer.is_none() {
            self.arm_dashboard_repaint(cx);
        }
    }

    fn arm_dashboard_repaint(&mut self, cx: &mut Context<Self>) {
        let delay = self.dashboard_repaint_delay();
        self.dashboard_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Fails only when the view is gone, and the tab with it.
            this.update(cx, Self::repaint_dashboard).ok();
        }));
    }

    /// The timer fired: repaint the ages and go again while the tab is
    /// still the active one.
    fn repaint_dashboard(&mut self, cx: &mut Context<Self>) {
        if !self.dashboard_active() {
            self.dashboard_timer = None;
            return;
        }
        cx.notify();
        self.arm_dashboard_repaint(cx);
    }

    /// Every second while a listed session's status stamp, start or last
    /// activity is under a minute old, else every 30.
    fn dashboard_repaint_delay(&self) -> Duration {
        let now = Utc::now();
        let model = dashboard::model(&self.sidebar, &self.dashboard_facts.facts());
        let fresh = GroupKind::ALL
            .into_iter()
            .flat_map(|kind| model.rows(kind))
            .filter_map(|row| self.sidebar.session(&row.session_id))
            .flat_map(|session| {
                let last = self
                    .dashboard_facts
                    .facts_for(&session.id)
                    .and_then(|facts| facts.last_activity_at);
                [session.status_since, Some(session.started_at), last]
            })
            .flatten()
            .any(|at| (now - at).num_seconds() < FRESH_BELOW_SECONDS);
        if fresh { FAST_REPAINT } else { SLOW_REPAINT }
    }
}

/// The drawer's content width below which its Linear column goes under the
/// other two.
const DRAWER_STACK_W: f32 = 720.0;
/// The gap between the drawer's columns.
const DRAWER_COLUMN_GAP: f32 = 24.0;
/// About how wide one character of a worktree path draws, for its middle
/// ellipsis.
const PATH_CHAR_W: f32 = 7.0;
/// The `Worktree ` label's length in characters.
const WORKTREE_LABEL_CHARS: usize = 9;
/// The fewest characters of a worktree path a line keeps.
const PATH_MIN_CHARS: usize = 12;
/// The characters of a worktree path a line keeps before the first layout.
const PATH_UNLAID_CHARS: usize = 60;

/// Whether the drawer of a view `width` wide stacks its Linear column under
/// the other two, and how many characters of a worktree path that column
/// fits; before the first layout, three columns.
fn drawer_layout(width: Option<f32>) -> (bool, usize) {
    let Some(width) = width else {
        return (false, PATH_UNLAID_CHARS);
    };
    let inner = width - PAD_LEFT - GLYPH_W - GAP - PAD_RIGHT;
    let stacked = inner < DRAWER_STACK_W;
    let column = if stacked {
        inner
    } else {
        (inner - 2.0 * DRAWER_COLUMN_GAP) / 3.0
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a column's width in characters is a small non-negative count"
    )]
    let chars = (column / PATH_CHAR_W).max(0.0) as usize;
    (
        stacked,
        chars
            .saturating_sub(WORKTREE_LABEL_CHARS)
            .max(PATH_MIN_CHARS),
    )
}

/// The drawer under an open row, tagged `dashboard-drawer-{id}`: an error
/// line (`-error`) while the last request was refused; three equal columns,
/// the running summary (`-summary`) over the prompt (`-prompt`), the recent
/// work (`-work`) and the Linear column (`-linear`), which goes under the
/// other two in a view (`width`) too narrow for three; then `Go to pane`
/// (`-go-to-pane`), `Open diff` (`-open-diff`) while the session has
/// changed files, `Open {key}` (`-open-issue`) while it names an issue, and
/// the ended mark (`-ended`).
fn drawer_element(
    cells: &DrawerCells,
    width: Option<f32>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let name = format!("dashboard-drawer-{}", cells.session_id);
    let selector = name.clone();
    let error = cells.error.clone().map(|error| {
        let id = format!("{name}-error");
        line_text(&id, &error)
            .text_color(gpui::rgb(t.danger_text))
            .driver_id(move || id)
    });
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .pl(px(PAD_LEFT + GLYPH_W + GAP))
        .pr(px(PAD_RIGHT))
        .py(px(10.0))
        .bg(gpui::rgb(t.surface))
        .border_t_1()
        .border_color(gpui::rgb(t.line))
        .driver_id(move || selector)
        .when_some(error, ParentElement::child)
        .child(drawer_columns(&name, cells, width, cx))
        .child(drawer_buttons(&name, cells, cx))
        .into_any_element()
}

/// The drawer's three columns side by side, or in a view `width` too
/// narrow for three, the Linear column under the other two.
fn drawer_columns(name: &str, cells: &DrawerCells, width: Option<f32>, cx: &App) -> Div {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let (stacked, path_chars) = drawer_layout(width);
    let summary = drawer_summary_column(offset, shift, name, cells, &t);
    let work = drawer_work_column(offset, shift, name, cells, &t);
    let linear = drawer_linear_column(name, &cells.linear, path_chars, cx);
    let row = div()
        .flex()
        .gap(px(DRAWER_COLUMN_GAP))
        .child(summary)
        .child(work);
    if stacked {
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(row)
            .child(div().child(linear))
    } else {
        row.child(linear)
    }
}

/// The drawer's Linear column: its heading, the issue's lines, then each
/// worktree (`-linear-worktree`, each line `-linear-worktree-{n}`, its path cut in the middle to
/// `path_chars`), the tokens (`-linear-tokens`) and the start
/// (`-linear-started`).
fn drawer_linear_column(name: &str, linear: &DrawerLinear, path_chars: usize, cx: &App) -> Div {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let column_id = format!("{name}-linear");
    let worktree_id = format!("{column_id}-worktree");
    let tokens_id = format!("{column_id}-tokens");
    let started_id = format!("{column_id}-started");
    let worktrees: Vec<AnyElement> = linear
        .worktrees
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let text = format!("Worktree {}", middle_ellipsis(path, path_chars));
            let id = format!("{worktree_id}-{index}");
            line_text(&id, &text)
                .driver_id(move || id.clone())
                .into_any_element()
        })
        .collect();
    flexible()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .driver_id(move || column_id.clone())
        .child(drawer_heading(offset, shift, DRAWER_LINEAR, &t))
        .children(drawer_issue_lines(name, linear, &t))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .min_w(px(0.0))
                .driver_id(move || worktree_id.clone())
                .children(worktrees),
        )
        .child(line_text(&tokens_id, &linear.tokens).driver_id(move || tokens_id.clone()))
        .when_some(linear.started.clone(), |column, started| {
            column.child(line_text(&started_id, &started).driver_id(move || started_id.clone()))
        })
}

/// The Linear column's issue lines: `{KEY} · {state}` (`-linear-issue`),
/// the state in its colour, the title on at most two lines
/// (`-linear-title`), `{project} · {releases}` (`-linear-project`) and the
/// notice (`-linear-notice`), each only when known; a session that names
/// no issue reads `No Linear issue` (`-linear-none`), and a host whose
/// Linear is not shown draws none of them.
fn drawer_issue_lines(name: &str, linear: &DrawerLinear, t: &UiTheme) -> Vec<AnyElement> {
    if linear.issue_hidden {
        return Vec::new();
    }
    let Some(key) = linear.key.clone() else {
        let id = format!("{name}-linear-none");
        return vec![
            div()
                .text_color(gpui::rgb(t.subtle))
                .driver_id(move || id.clone())
                .child(NO_LINEAR_ISSUE)
                .into_any_element(),
        ];
    };
    let issue_id = format!("{name}-linear-issue");
    let state = linear.state.clone().map(|state| {
        div()
            .flex_none()
            .text_color(gpui::rgb(linear.state_color.unwrap_or(t.text_2)))
            .child(state)
    });
    let mut lines = vec![
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .min_w(px(0.0))
            .driver_id(move || issue_id.clone())
            .child(
                div()
                    .flex_none()
                    .font_family(DEFAULT_FAMILY)
                    .font_weight(FontWeight::BOLD)
                    .child(key),
            )
            .when_some(state, |line, state| {
                line.child(div().flex_none().text_color(gpui::rgb(t.text_2)).child("·"))
                    .child(state)
            })
            .into_any_element(),
    ];
    if let Some(title) = linear.title.clone() {
        let id = format!("{name}-linear-title");
        lines.push(
            div()
                .min_w(px(0.0))
                .overflow_hidden()
                .text_ellipsis()
                .line_clamp(2)
                .text_color(gpui::rgb(t.text_2))
                .driver_id(move || id.clone())
                .child(title)
                .into_any_element(),
        );
    }
    if let Some(project) = &linear.project {
        let id = format!("{name}-linear-project");
        lines.push(
            line_text(&id, project)
                .driver_id(move || id.clone())
                .into_any_element(),
        );
    }
    if let Some(notice) = linear.notice.clone() {
        let id = format!("{name}-linear-notice");
        lines.push(
            div()
                .text_color(gpui::rgb(t.subtle))
                .driver_id(move || id.clone())
                .child(notice)
                .into_any_element(),
        );
    }
    lines
}

/// What an empty drawer column reads: `Loading…` before the first answer,
/// then `Nothing yet`.
fn drawer_placeholder(cells: &DrawerCells) -> &'static str {
    if cells.loaded {
        NOTHING_YET
    } else {
        DRAWER_LOADING
    }
}

/// A drawer column's heading, in the group headings' capitals.
fn drawer_heading(offset: i8, shift: i8, text: &str, t: &UiTheme) -> Div {
    div()
        .text_size(crate::fonts::ui_px_at(offset, CAPS_TEXT))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
        .text_color(gpui::rgb(t.text_2))
        .child(text.to_uppercase())
}

/// The drawer's first column: the summary ring, each line after its window
/// label and before its source and age, then the first prompt.
fn drawer_summary_column(
    offset: i8,
    shift: i8,
    name: &str,
    cells: &DrawerCells,
    t: &UiTheme,
) -> Div {
    let small = crate::fonts::ui_px_at(offset, SMALL_TEXT);
    let lines: Vec<AnyElement> = if cells.summary.is_empty() {
        vec![
            div()
                .text_color(gpui::rgb(t.subtle))
                .child(drawer_placeholder(cells))
                .into_any_element(),
        ]
    } else {
        cells
            .summary
            .iter()
            .enumerate()
            .map(|(index, line)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .child(
                        fixed(52.0)
                            .text_size(small)
                            .text_color(gpui::rgb(t.subtle))
                            .child(line.window),
                    )
                    .child(
                        flexible().child(line_text(&format!("{name}-summary-{index}"), &line.text)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(small)
                            .text_color(gpui::rgb(t.subtle))
                            .child(line.meta.clone()),
                    )
                    .into_any_element()
            })
            .collect()
    };
    let summary_id = format!("{name}-summary");
    let prompt_id = format!("{name}-prompt");
    let prompt = cells.prompt.clone().unwrap_or_else(|| DASH.to_owned());
    flexible()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .driver_id(move || summary_id)
                .child(drawer_heading(offset, shift, DRAWER_SUMMARY, t))
                .children(lines),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(drawer_heading(offset, shift, DRAWER_PROMPT, t))
                .child(line_text(&prompt_id, &prompt).driver_id(move || prompt_id.clone())),
        )
}

/// The drawer's second column: its figures beside the heading, then each
/// commit, finished issue, changed file and the pull request.
fn drawer_work_column(offset: i8, shift: i8, name: &str, cells: &DrawerCells, t: &UiTheme) -> Div {
    let lines: Vec<AnyElement> = if cells.work.is_empty() {
        vec![
            div()
                .text_color(gpui::rgb(t.subtle))
                .child(drawer_placeholder(cells))
                .into_any_element(),
        ]
    } else {
        cells
            .work
            .iter()
            .enumerate()
            .map(|(index, line)| {
                line_text(&format!("{name}-work-{index}"), line).into_any_element()
            })
            .collect()
    };
    let work_id = format!("{name}-work");
    flexible()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .driver_id(move || work_id)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(drawer_heading(offset, shift, DRAWER_WORK, t))
                .when_some(cells.work_header.clone(), |heading, figures| {
                    heading.child(
                        div()
                            .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
                            .text_color(gpui::rgb(t.text_2))
                            .child(figures),
                    )
                }),
        )
        .children(lines)
}

/// The drawer's buttons, `Go to pane`, `Open diff` while there are
/// changed files and `Open {key}` while the session names an issue, then
/// the ended mark.
fn drawer_buttons(name: &str, cells: &DrawerCells, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let go = cells.session_id.clone();
    let diff = cells.session_id.clone();
    let issue = cells.session_id.clone();
    let ended_id = format!("{name}-ended");
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            outlined_button(
                offset,
                shift,
                &format!("{name}-go-to-pane"),
                ButtonSize::Compact,
                true,
                Layer::Base,
                &t,
            )
            .text_color(gpui::rgb(t.text_2))
            .child(GO_TO_PANE)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.select_session(&go, window, cx);
            })),
        )
        .when(cells.open_diff, |row| {
            row.child(
                outlined_button(
                    offset,
                    shift,
                    &format!("{name}-open-diff"),
                    ButtonSize::Compact,
                    true,
                    Layer::Base,
                    &t,
                )
                .text_color(gpui::rgb(t.text_2))
                .child(OPEN_DIFF)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, _| {
                    this.open_drawer_diff(&diff);
                })),
            )
        })
        .when_some(cells.linear.open_label(), |row, label| {
            row.child(
                outlined_button(
                    offset,
                    shift,
                    &format!("{name}-open-issue"),
                    ButtonSize::Compact,
                    true,
                    Layer::Base,
                    &t,
                )
                .text_color(gpui::rgb(t.text_2))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.open_drawer_issue(&issue, window, cx);
                })),
            )
        })
        .when(cells.ended, |row| {
            row.child(
                div()
                    .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
                    .text_color(gpui::rgb(t.subtle))
                    .driver_id(move || ended_id)
                    .child(DRAWER_ENDED),
            )
        })
}

/// The ask block under a waiting row, tagged `dash-ask-{id}`: its label and
/// the prompt's text, a permission's command in a mono box
/// (`dash-ask-{id}-command`), then a button per choice
/// (`dash-ask-choice-{id}-{n}`, `n` from 1) with its key hint, the first
/// primary, and `Go to pane` last (`dash-ask-go-{id}`). While an answer is
/// out for this wait (`answer_out`) the choice buttons draw disabled.
pub(crate) fn ask_block_element(
    block: &AskBlock,
    answer_out: bool,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let id = block.session_id.clone();
    let selector = format!("dash-ask-{id}");
    let mut buttons: Vec<AnyElement> = Vec::with_capacity(block.choices.len() + 1);
    if let Some(since) = block.since {
        let answer_at = (!answer_out).then_some(since);
        for (index, choice) in block.choices.iter().enumerate() {
            buttons.push(ask_choice_button(&id, index, choice, answer_at, cx));
        }
    }
    let go = id.clone();
    buttons.push(
        outlined_button(
            offset,
            shift,
            &format!("dash-ask-go-{id}"),
            ButtonSize::Compact,
            true,
            Layer::Base,
            &t,
        )
        .text_color(gpui::rgb(t.text_2))
        .child(GO_TO_PANE)
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.select_session(&go, window, cx);
        }))
        .into_any_element(),
    );
    div()
        .relative()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .pl(px(PAD_LEFT + GLYPH_W + GAP))
        .pr(px(PAD_RIGHT))
        .pb(px(8.0))
        .bg(gpui::rgba(t.ask_wash))
        .driver_id(move || selector)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(2.0))
                .bg(gpui::rgb(t.asking)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w(px(0.0))
                .child(
                    div()
                        .flex_none()
                        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                        .text_color(gpui::rgb(t.asking))
                        .child(block.label.clone()),
                )
                .child(line_text(&format!("dash-ask-{id}-text"), &block.text).flex_1()),
        )
        .when_some(block.command.clone(), |ask, command| {
            let name = format!("dash-ask-{id}-command");
            ask.child(
                div()
                    .flex_none()
                    .max_w_full()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(gpui::rgb(t.line))
                    .bg(gpui::rgb(t.surface))
                    .font_family(DEFAULT_FAMILY)
                    .font_weight(crate::fonts::mono_weight())
                    .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
                    .child(line_text(&name, &command))
                    .driver_id(move || name),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(buttons),
        )
        .into_any_element()
}

/// One answer button of an ask block: its label and key hint, primary when
/// it is the first; a press sends its choice against `answer_at`, and with
/// none (an answer is out) it draws disabled and takes no press.
fn ask_choice_button(
    id: &str,
    index: usize,
    choice: &AskChoice,
    answer_at: Option<chrono::DateTime<Utc>>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let selector = format!("dash-ask-choice-{id}-{}", index + 1);
    let make = if index == 0 {
        primary_button
    } else {
        outlined_button
    };
    let session = id.to_owned();
    let answer = choice.choice.clone();
    make(
        offset,
        shift,
        &selector,
        ButtonSize::Compact,
        answer_at.is_some(),
        Layer::Base,
        &t,
    )
    .gap(px(6.0))
    .child(choice.label.clone())
    .when_some(choice.hint.clone(), |button, hint| {
        button.child(
            div()
                .opacity(0.65)
                .text_size(crate::fonts::ui_px_at(offset, CAPS_TEXT))
                .child(hint),
        )
    })
    .when_some(choice.description.clone(), |button, description| {
        button.tooltip(crate::description_tooltip(description))
    })
    .when_some(answer_at, |button, since| {
        button.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if crate::activating_press::raised_the_window(event) {
                return;
            }
            let host = this.host_of_session(&session);
            this.answer_from_dashboard(&host, &session, since, answer.clone(), cx);
        }))
    })
    .into_any_element()
}

/// Carries out a pending scroll to a By status row. Drawn after the body, it
/// runs once the body has been laid out in this frame, which a scroll asked
/// for earlier would miss, and asks the body's handle to put the row's top
/// at the top of the view; the redraw after the frame applies it.
fn scroll_probe(cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.entity();
    canvas(
        move |_, _, cx| {
            let asked = root.update(cx, |this, _| {
                let id = this.dashboard_scroll_to.take()?;
                let rows = this.dashboard_view_rows();
                let index = *row_indices(&rows, |id| this.dashboard_drawer_open(id)).get(&id)?;
                this.dashboard_scroll.scroll_to_top_of_item(index);
                Some(index)
            });
            if asked.is_some() {
                cx.defer(move |cx| root.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Notes the laid-out size of the room under the header and queue strips; a
/// change redraws after the frame, since gpui drops a notify made while it
/// draws, so the columns and the Compact view's capacity follow a resize.
fn size_probe(cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.entity();
    canvas(
        move |bounds, _, cx| {
            let width = bounds.size.width / px(1.0);
            let height = bounds.size.height / px(1.0);
            let moved = root.update(cx, |this, _| {
                let differs = |held: Option<f32>, size: f32| {
                    held.is_none_or(|held| (held - size).abs() > 0.5)
                };
                let moved =
                    differs(this.dashboard_width, width) || differs(this.dashboard_height, height);
                if moved {
                    this.dashboard_width = Some(width);
                    this.dashboard_height = Some(height);
                }
                moved
            });
            if moved {
                cx.defer(move |cx| root.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A line of the grid: the row's padding and the gap between its cells.
pub(crate) fn grid_line<E: Styled>(element: E) -> E {
    element
        .flex()
        .items_center()
        .gap(px(GAP))
        .pl(px(PAD_LEFT))
        .pr(px(PAD_RIGHT))
}

pub(crate) fn fixed(width: f32) -> Div {
    div().flex_none().w(px(width)).min_w(px(0.0))
}

/// A fixed cell tagged `selector` for the specs.
fn tagged_fixed(width: f32, selector: String) -> Div {
    fixed(width).driver_id(move || selector)
}

/// The columns the rows draw in: `None` until the view's width has been
/// measured, so no frame draws a row in a column set it is about to change.
pub(crate) fn row_columns(width: Option<f32>) -> Option<Columns> {
    width.map(visible_columns)
}

pub(crate) fn flexible() -> Div {
    div().flex_1().min_w(px(0.0))
}

/// A flexible cell taking `weight` shares of the width left over.
pub(crate) fn flexible_weighted(weight: f32) -> Div {
    flexible().flex_grow(weight)
}

/// A flexible cell tagged `selector` for the specs.
fn tagged_flexible(weight: f32, selector: String) -> Div {
    flexible_weighted(weight).driver_id(move || selector)
}

/// One line of text that ends in `…` when its cell is too narrow.
pub(crate) fn line_text(id: &str, text: &str) -> Div {
    truncating(id, StyledText::new(text.to_owned()))
}

/// A cell's two lines, the second smaller and quieter.
pub(crate) fn two_lines(offset: i8, first: impl IntoElement, second: Option<Div>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .min_w(px(0.0))
        .child(first)
        .when_some(second, |cell, second| {
            cell.child(second.text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT)))
        })
}

/// The Linear column: the issue key (tagged `<name>-issue`), then, with the
/// host's copy of the issue, its state in the state's colour
/// (`<name>-issue-state`) and its title (`<name>-issue-title`), each after a
/// `·`.
fn linear_cell(cells: &RowCells, name: &str, t: &UiTheme) -> Div {
    let tag = format!("{name}-issue");
    let key_tag = tag.clone();
    let key = line_text(&tag, &cells.issue)
        .flex_none()
        .font_family(DEFAULT_FAMILY)
        .font_weight(FontWeight::BOLD)
        .driver_id(move || key_tag);
    let Some(title) = cells.issue_title.as_deref() else {
        return key;
    };
    let dot = || div().flex_none().text_color(gpui::rgb(t.text_2)).child("·");
    let state = cells.issue_state.as_deref().map(|state| {
        let state_tag = format!("{tag}-state");
        let selector = state_tag.clone();
        line_text(&state_tag, state)
            .flex_none()
            .text_color(gpui::rgb(cells.issue_state_color.unwrap_or(t.text_2)))
            .driver_id(move || selector)
    });
    let title_tag = format!("{tag}-title");
    let selector = title_tag.clone();
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .min_w(px(0.0))
        .child(key)
        .when_some(state, |line, state| line.child(dot()).child(state))
        .child(dot())
        .child(
            line_text(&title_tag, title)
                .flex_1()
                .text_color(gpui::rgb(t.text_2))
                .driver_id(move || selector),
        )
}

/// The Session column's two lines: the title, led by its Linear chip
/// `issue` (tagged `<name>-title-issue`) and then showing the rest, over
/// the container and branch.
pub(crate) fn session_cell(
    cells: &RowCells,
    accent: u32,
    name: &str,
    issue: Option<&TitleChip>,
    cx: &mut Context<RootView>,
) -> Div {
    let (offset, shift) = (
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
    );
    let t = &theme(cx);
    let text = issue.map_or(cells.label.as_str(), |issue| issue.rest.as_str());
    let label = line_text(&format!("{name}-label"), text)
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD));
    let first = match issue {
        None => label,
        Some(issue) => div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w(px(0.0))
            .child(framed_issue_chip(format!("{name}-title-issue"), issue, cx))
            .child(label.flex_1().min_w(px(0.0))),
    };
    let second = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .min_w(px(0.0))
        .child(
            div()
                .flex_none()
                .size(px(7.0))
                .rounded(px(2.0))
                .bg(gpui::rgb(accent)),
        )
        .child(
            div()
                .flex_none()
                .text_color(gpui::rgb(t.text_2))
                .child(cells.container.clone()),
        )
        .child(
            line_text(&format!("{name}-branch"), &cells.branch)
                .flex_1()
                .font_family(DEFAULT_FAMILY)
                .font_weight(crate::fonts::mono_weight())
                .text_color(gpui::rgb(t.subtle)),
        );
    two_lines(offset, first, Some(second))
}

/// The state word's colour: the glyph's hue, quieter for an idle, starting
/// or ended session.
pub(crate) fn state_colour(shape: Shape, t: &UiTheme) -> u32 {
    match shape {
        Shape::Working | Shape::Background => t.working,
        Shape::Asking => t.asking,
        Shape::Waiting => t.waiting,
        Shape::Error => t.danger,
        Shape::Idle => t.text_2,
        Shape::Spawning | Shape::Stopped => t.subtle,
    }
}

pub(crate) fn now_cell(
    offset: i8,
    shift: i8,
    cells: &RowCells,
    shape: Shape,
    name: &str,
    t: &UiTheme,
) -> Div {
    let first = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .flex_none()
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(state_colour(shape, t)))
                .child(cells.state_word.clone()),
        )
        .when_some(cells.age.clone(), |line, age| {
            line.child(
                div()
                    .flex_none()
                    .text_color(gpui::rgb(t.subtle))
                    .child(format!("· {age}")),
            )
        })
        .children(cells.stuck.iter().enumerate().map(|(index, flag)| {
            stuck_flag(offset, shift, &format!("{name}-flag-{index}"), flag, t)
        }));
    two_lines(
        offset,
        first,
        Some(
            div()
                .min_w(px(0.0))
                .debug_selector({
                    let selector = format!("{name}-now");
                    move || selector
                })
                .text_color(gpui::rgb(t.text_2))
                .child(StyledText::new(cells.now.clone())),
        ),
    )
}

fn summary_cell(offset: i8, cells: &RowCells, name: &str, t: &UiTheme) -> Div {
    two_lines(
        offset,
        line_text(&format!("{name}-summary"), &cells.summary),
        cells.summary_older.as_ref().map(|older| {
            line_text(&format!("{name}-summary-older"), older).text_color(gpui::rgb(t.subtle))
        }),
    )
}

/// One stuck flag: a tag that ends in `…` once its cell is narrower than it,
/// with its whole text in a tooltip. In a row's Now cell it shrinks with its
/// line rather than spilling into the next column; a nested row's stuck cell
/// sizes to the whole flag and clips it only once the task beside it has
/// given up all its room.
pub(crate) fn stuck_flag(
    offset: i8,
    shift: i8,
    id: &str,
    text: &str,
    t: &UiTheme,
) -> impl IntoElement + use<> {
    let selector = id.to_owned();
    truncating(id, StyledText::new(text.to_owned()))
        .id(SharedString::from(id.to_owned()))
        .tooltip(tooltip(text.to_owned()))
        .driver_id(move || selector.clone())
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .px(px(5.0))
        .rounded(px(3.0))
        .bg(gpui::rgba(t.danger_wash))
        .text_size(crate::fonts::ui_px_at(offset, 11.0))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
        .text_color(gpui::rgb(t.danger))
}

/// The context bar and its figure, tagged `dashboard-ctx-{id}`, and
/// `dashboard-ctx-{id}-hot` on the bar's fill past 80%; a token figure stands
/// alone.
pub(crate) fn context_cell(offset: i8, cells: &RowCells, t: &UiTheme) -> Div {
    let base = format!("dashboard-ctx-{}", cells.session_id);
    let hot = format!("{base}-hot");
    let colour = if cells.context_hot {
        t.context_hot
    } else {
        t.text_2
    };
    let fill = cells
        .context_percent
        .map(|percent| BAR_W * f32::from(percent.min(100)) / 100.0);
    let bar = cells.has_context_bar().then(|| {
        div()
            .flex_none()
            .w(px(BAR_W))
            .h(px(BAR_H))
            .rounded(px(3.0))
            .overflow_hidden()
            .bg(gpui::rgb(t.chip))
            .when_some(fill, |bar, fill| {
                bar.child(
                    div()
                        .h_full()
                        .w(px(fill))
                        .bg(gpui::rgb(colour))
                        .when(cells.context_hot, |fill| fill.driver_id(move || hot)),
                )
            })
    });
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
        .text_color(gpui::rgb(colour))
        .driver_id(move || base)
        .children(bar)
        .child(cells.context.clone())
}

/// The ten one-minute bars, faint while the window is quiet.
fn activity_cell(cells: &RowCells, t: &UiTheme) -> Div {
    let name = format!("dashboard-spark-{}", cells.session_id);
    let (colour, opacity) = if cells.activity_quiet {
        (t.faint, 1.0)
    } else {
        (t.working, 0.75)
    };
    div()
        .flex()
        .items_end()
        .gap(px(1.5))
        .h(px(18.0))
        .driver_id(move || name)
        .children(cells.activity.iter().map(|height| {
            div()
                .flex_none()
                .w(px(5.0))
                .h(px(*height))
                .bg(gpui::rgb(colour))
                .opacity(opacity)
        }))
}

/// The Last 2 h cell: the bar over its short caption, empty while no record
/// of the session is held.
fn track_cell(offset: i8, cells: &RowCells, t: &UiTheme) -> Div {
    let id = cells.session_id.as_str();
    let selector = format!("dashboard-track={id}");
    fixed(TRACK_W)
        .flex()
        .flex_col()
        .gap(px(3.0))
        .driver_id(move || selector)
        .when_some(cells.track.as_ref(), |cell, track| {
            cell.children(track_contents(offset, id, track, t))
        })
}

/// The bar over its short caption, the content of a Last 2 h cell.
fn track_contents(offset: i8, id: &str, track: &Track, t: &UiTheme) -> [AnyElement; 2] {
    [
        track_bar(id, track, t).into_any_element(),
        track_caption(offset, id, &track.short, t).into_any_element(),
    ]
}

fn track_caption(offset: i8, id: &str, short: &str, t: &UiTheme) -> Div {
    let name = format!("dashboard-track-caption={id}");
    line_text(&name, short)
        .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
        .text_color(gpui::rgb(t.subtle))
        .driver_id(move || name)
}

/// The two-hour bar: its runs, its hold ticks over them, and a gap's note as
/// its tooltip.
pub(crate) fn track_bar(id: &str, track: &Track, t: &UiTheme) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("dashboard-track-bar-{id}")))
        .relative()
        .flex_none()
        .w_full()
        .h(px(TRACK_BAR_H))
        .overflow_hidden()
        .children(track.runs.iter().map(|run| track_run(id, run, t)))
        .children(track.ticks.iter().map(|tick| hold_tick(*tick, t)))
        .when_some(track.note.clone(), |bar, note| bar.tooltip(tooltip(note)))
}

/// One run of the bar, placed by its fractions.
pub(crate) fn track_run(id: &str, run: &BarRun, t: &UiTheme) -> AnyElement {
    let placed = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(run.start))
        .w(relative(run.width))
        .min_w(px(1.0));
    let colour = match run.kind {
        RunKind::Working => t.working,
        RunKind::Asking => t.asking,
        RunKind::Finished => t.waiting,
        RunKind::Idle => t.line,
        RunKind::Gap => {
            let selector = format!("dashboard-track-gap={id}");
            let line = t.line;
            return placed
                .driver_id(move || selector)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| paint_hatch(bounds, line, window),
                    )
                    .size_full(),
                )
                .into_any_element();
        }
    };
    placed.bg(gpui::rgb(colour)).into_any_element()
}

/// A gate hold's mark, brighter while the hold is open.
pub(crate) fn hold_tick(tick: HoldTick, t: &UiTheme) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(tick.at))
        .w(px(TICK_W))
        .bg(gpui::rgb(if tick.open { t.text } else { t.text_2 }))
}

/// Thin 45° strokes across `bounds`, each cut off at its edges.
fn paint_hatch(bounds: Bounds<Pixels>, colour: u32, window: &mut Window) {
    let width = bounds.size.width / px(1.0);
    let height = bounds.size.height / px(1.0);
    let mut foot = -height;
    while foot < width {
        let (left, right) = (foot.max(0.0), (foot + height).min(width));
        let mut path = PathBuilder::stroke(px(HATCH_STROKE));
        path.move_to(bounds.origin + point(px(left), px(height - (left - foot))));
        path.line_to(bounds.origin + point(px(right), px(height - (right - foot))));
        match path.build() {
            Ok(path) => window.paint_path(path, gpui::rgb(colour)),
            Err(err) => tracing::warn!("the track's gap hatch did not build: {err:?}"),
        }
        foot += HATCH_STEP;
    }
}

/// A right-aligned pair of figures, the second smaller and quieter.
pub(crate) fn numbers(offset: i8, first: &str, second: &str, t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(2.0))
        .whitespace_nowrap()
        .child(first.to_owned())
        .child(
            div()
                .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
                .text_color(gpui::rgb(t.subtle))
                .child(second.to_owned()),
        )
}

/// Fills each nested dispatch row's own track from the held segments; a
/// subagent, shell or gate node carries none.
fn dispatch_tracks(tracks: &HostTracks, nested: &mut [NestedRow], now: DateTime<Utc>) {
    for row in nested {
        row.track = row
            .key
            .strip_prefix("dispatch:")
            .and_then(|run_id| tracks.dispatch_track_for(run_id, now));
    }
}

/// The least width of a nested row's stuck cell: every column from Context
/// to the track, less the track when the row draws its own; empty when none
/// of them is drawn.
fn nested_stuck_w(columns: Columns, own_track: bool) -> f32 {
    let track = if columns.track { GAP + TRACK_W } else { 0.0 };
    let context = if columns.context { CONTEXT_W } else { 0.0 };
    let others = context
        + if columns.agents { AGENTS_W + GAP } else { 0.0 }
        + if columns.activity {
            GAP + ACTIVITY_W
        } else {
            0.0
        };
    others + if own_track { 0.0 } else { track }
}

/// A nested row's task across Now and Summary, tagged `<row>-task`; in the
/// mono face for a shell's command.
fn nested_task(offset: i8, name: &str, nested: &NestedRow, t: &UiTheme) -> Div {
    let id = format!("{name}-task");
    let task = line_text(&id, &nested.task).text_color(gpui::rgb(t.text_2));
    let task = if nested.mono {
        task.font_family(DEFAULT_FAMILY)
            .font_weight(crate::fonts::mono_weight())
            .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
    } else {
        task
    };
    flexible().driver_id(move || id).child(task)
}

/// A nested dispatch row's Last 2 h cell, tagged
/// `dashboard-sub-<session>-<key>-track`: the bar alone, centred in the row,
/// which is too short for its caption.
fn nested_track_cell(name: &str, track: &Track, t: &UiTheme) -> Div {
    let selector = format!("{name}-track");
    fixed(TRACK_W)
        .driver_id(move || selector)
        .child(track_bar(name, track, t))
}

/// A node of a Working row's agent tree: its name across the Session and
/// Linear columns, its task across Now and Summary, its stuck flag, and its
/// age under Run. With `issue`, the name leads with its Linear identifier
/// (tagged `<row>-issue`) and shows the rest.
pub(crate) fn nested_row(
    session_id: &str,
    nested: &NestedRow,
    columns: Columns,
    issue: Option<&TitleChip>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let (offset, shift, t) = (
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        &theme(cx),
    );
    let name = format!("dashboard-sub-{session_id}-{}", nested.key);
    let target = issue.map(|issue| issue_target(format!("{name}-issue"), issue, cx));
    let text = issue.map_or(nested.name.as_str(), |issue| issue.rest.as_str());
    let name_w = SESSION_W + if columns.linear { GAP + LINEAR_W } else { 0.0 };
    let drawn_track = nested.track.as_ref().filter(|_| columns.track);
    let stuck_w = nested_stuck_w(columns, drawn_track.is_some());
    let indent = 12.0 + if nested.depth > 0 { 18.0 } else { 0.0 };
    let (selector, age) = (name.clone(), format!("{name}-age"));
    grid_line(div())
        .flex_none()
        .h(crate::fonts::ui_px_at(offset, SUBROW_H))
        .text_size(crate::fonts::ui_px_at(offset, 12.0))
        .driver_id(move || selector)
        .when(nested.dimmed, |row| row.opacity(DIMMED))
        .child(fixed(GLYPH_W))
        .child(
            fixed(name_w).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(indent))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.0))
                            .font_family(DEFAULT_FAMILY)
                            .font_weight(crate::fonts::mono_weight())
                            .text_color(gpui::rgb(t.line_strong))
                            .child("└"),
                    )
                    .child(glyph_view(
                        agent_glyph(nested.state, t),
                        GlyphSize::Footer,
                        &format!("{name}-glyph"),
                        t,
                    ))
                    .children(target)
                    .child(line_text(&format!("{name}-name"), text).flex_1())
                    .when_some(nested.spawn.as_deref(), |cell, spawn| {
                        let spawn_id = format!("{name}-spawn");
                        cell.child(
                            line_text(&spawn_id, spawn)
                                .flex_none()
                                .text_color(gpui::rgb(t.text_2))
                                .driver_id(move || spawn_id.clone()),
                        )
                    }),
            ),
        )
        .child(nested_task(offset, &name, nested, t))
        .when(stuck_w > 0.0 || nested.stuck.is_some(), |row| {
            row.child(
                div()
                    .min_w(px(stuck_w))
                    .when_some(nested.stuck.as_deref(), |cell, flag| {
                        cell.child(stuck_flag(offset, shift, &format!("{name}-flag"), flag, t))
                    }),
            )
        })
        .when_some(drawn_track, |row, track| {
            row.child(nested_track_cell(&name, track, t))
        })
        .child(
            fixed(RUN_W)
                .flex()
                .justify_end()
                .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
                .text_color(gpui::rgb(t.subtle))
                .driver_id(move || age)
                .child(nested.age.clone()),
        )
        .when(columns.cost, |row| row.child(fixed(COST_W)))
        .into_any_element()
}

/// A group's heading and its row count; the Needs you heading in amber.
fn group_heading(
    offset: i8,
    shift: i8,
    heading: &'static str,
    count: usize,
    t: &UiTheme,
) -> AnyElement {
    let colour = if heading == GroupKind::NeedsYou.heading() {
        t.asking
    } else {
        t.text_2
    };
    let name = format!(
        "dashboard-group-{}",
        heading.to_lowercase().replace(' ', "-")
    );
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .pt(px(12.0))
        .pb(px(5.0))
        .pl(px(PAD_LEFT))
        .pr(px(PAD_RIGHT))
        .driver_id(move || name)
        .child(
            div()
                .text_size(crate::fonts::ui_px_at(offset, CAPS_TEXT))
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(colour))
                .child(heading.to_uppercase()),
        )
        .child(
            div()
                .text_size(crate::fonts::ui_px_at(offset, 11.0))
                .text_color(gpui::rgb(t.subtle))
                .child(count.to_string()),
        )
        .into_any_element()
}

/// The column names over the rows, outside the scrolled body so they stay.
fn column_header(offset: i8, shift: i8, columns: Columns, t: &UiTheme) -> Div {
    let caps = |text: &'static str| {
        div()
            .text_size(crate::fonts::ui_px_at(offset, CAPS_TEXT))
            .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
            .text_color(gpui::rgb(t.subtle))
            .child(text)
    };
    grid_line(div())
        .flex_none()
        .h(crate::fonts::ui_px_at(offset, COLUMNS_H))
        .border_b_1()
        .border_color(gpui::rgb(t.line))
        .driver_id(|| "dashboard-columns".to_owned())
        .child(fixed(GLYPH_W))
        .child(fixed(SESSION_W).child(caps("SESSION")))
        .when(columns.linear, |line| {
            line.child(fixed(LINEAR_W).child(caps("LINEAR")))
        })
        .child(flexible_weighted(NOW_SHARE).child(caps("NOW")))
        .when(columns.summary, |line| {
            line.child(flexible_weighted(SUMMARY_SHARE).child(caps("SUMMARY")))
        })
        .when(columns.agents, |line| {
            line.child(fixed(AGENTS_W).child(caps("AGENTS")))
        })
        .when(columns.context, |line| {
            line.child(
                tagged_fixed(CONTEXT_W, "dashboard-col-context".to_owned()).child(caps("CONTEXT")),
            )
        })
        .when(columns.activity, |line| {
            line.child(fixed(ACTIVITY_W).child(caps("10 MIN")))
        })
        .when(columns.track, |line| {
            line.child(fixed(TRACK_W).child(caps("LAST 2 H")))
        })
        .child(
            tagged_fixed(RUN_W, "dashboard-col-run".to_owned())
                .flex()
                .justify_end()
                .child(caps("RUN · LAST")),
        )
        .when(columns.cost, |line| {
            line.child(
                tagged_fixed(COST_W, "dashboard-col-cost".to_owned())
                    .flex()
                    .justify_end()
                    .child(caps("COST")),
            )
        })
}

/// The header's four count pills: the `need you` pill on its own, so the
/// header keeps it whole, and the box of the other three, which wrap out of
/// sight a whole pill at a time once the day figures are gone.
fn count_pills(offset: i8, shift: i8, counts: HeaderCounts, t: &UiTheme) -> (Div, Div) {
    let marks = [
        glyph(
            SessionStatus::AwaitingInput,
            false,
            SessionMode::Interactive,
            false,
            t,
        ),
        glyph(
            SessionStatus::Working,
            false,
            SessionMode::Interactive,
            false,
            t,
        ),
        glyph(
            SessionStatus::Idle,
            false,
            SessionMode::Interactive,
            false,
            t,
        ),
        glyph(
            SessionStatus::Idle,
            false,
            SessionMode::Interactive,
            true,
            t,
        ),
    ];
    let mut pills: Vec<Div> = header_pills(counts)
        .into_iter()
        .zip(marks)
        .enumerate()
        .map(|(index, (pill, mark))| {
            let asking = index == 0;
            let name = format!("dashboard-pill-{}", pill.label.replace(' ', "-"));
            div()
                .flex()
                .flex_none()
                .h(crate::fonts::ui_px_at(offset, PILL_H))
                .items_center()
                .gap(px(6.0))
                .text_size(crate::fonts::ui_px_at(offset, 12.0))
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .text_color(gpui::rgb(if asking { t.asking } else { t.text_2 }))
                .when(asking, |pill| {
                    pill.bg(gpui::rgba(t.ask_wash))
                        .border_1()
                        .border_color(gpui::rgba(t.ask_border))
                })
                .when(!asking, |pill| pill.bg(gpui::rgb(t.chip)))
                .child(glyph_view(
                    mark,
                    GlyphSize::Footer,
                    &format!("{name}-glyph"),
                    t,
                ))
                .child(
                    div()
                        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                        .text_color(gpui::rgb(if asking { t.asking } else { t.text }))
                        .child(pill.count.to_string()),
                )
                .child(pill.label)
                .driver_id(move || name)
        })
        .collect();
    // The `need you` pill gives way only once the box of the other three is
    // empty: the box's shrink factor dwarfs the pill's, so it takes nearly
    // every pixel of overflow first.
    let first = pills
        .remove(0)
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .overflow_hidden();
    let others = div()
        .flex()
        .flex_wrap()
        .flex_shrink(1000.0)
        .h(crate::fonts::ui_px_at(offset, PILL_H))
        // The header's 14 px gap and the pills' own 4 px: the box starts
        // 4 px after the `need you` pill.
        .ml(px(-10.0))
        .min_w(px(0.0))
        .overflow_hidden()
        .gap(px(4.0))
        .driver_id(|| "dashboard-pills".to_owned())
        .children(pills);
    (first, others)
}

/// What the header draws after its count pills ([`header_tail_children`]).
enum HeaderTail {
    /// The day's figures are not known yet.
    Unknown,
    /// The day's figures, Today's API-equiv first.
    Figures(Div),
    /// The day's figures after This PC's Today share and its API-equiv.
    Costs {
        today: AnyElement,
        api: AnyElement,
        figures: Div,
    },
}

// Taffy hands each shrinking item a share of the overflow in proportion to
// its shrink factor times its width, in f32, so a share many orders of
// magnitude below another's rounds to nothing. With costs the day figures
// give way first, then the API-equiv, then the count pills (1000), and the
// Today share never.
const API_SHRINK: f32 = 1e15;
const FIGURES_SHRINK: f32 = 1e30;

/// The header's children after the count pills.
fn header_tail_children(tail: HeaderTail) -> Vec<AnyElement> {
    // Grows from nothing, so the figures get only the room the pills and
    // the view toggle leave, and the pills shrink only once the figures are
    // gone. With costs it stays empty and pushes the Today share and the
    // figures to the view toggle.
    let room = div()
        .flex()
        .flex_1()
        .justify_end()
        .min_w(px(0.0))
        .overflow_hidden();
    match tail {
        HeaderTail::Unknown => vec![room.into_any_element()],
        HeaderTail::Figures(figures) => vec![room.child(figures).into_any_element()],
        HeaderTail::Costs {
            today,
            api,
            figures,
        } => vec![
            room.into_any_element(),
            today,
            api,
            // The header's 14 px gap and 2: 16 px, as between the figures.
            figures
                .flex_shrink(FIGURES_SHRINK)
                .ml(px(2.0))
                .into_any_element(),
        ],
    }
}

/// The title, the count pills and, once known, the day's figures
/// ([`figures_view`], [`header_tail_children`]).
fn header_strip(offset: i8, shift: i8, counts: HeaderCounts, tail: HeaderTail, t: &UiTheme) -> Div {
    let (need_you, pills) = count_pills(offset, shift, counts, t);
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
        .driver_id(|| "dashboard-header".to_owned())
        .child(
            div()
                .flex_none()
                .text_size(crate::fonts::ui_px_at(offset, 15.0))
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .child("Dashboard"),
        )
        .child(need_you)
        .child(pills)
        .children(header_tail_children(tail))
}

fn figure(shift: i8, value: String, after: &'static str, t: &UiTheme) -> Div {
    div()
        .flex()
        .gap(px(4.0))
        .child(
            div()
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(t.text))
                .child(value),
        )
        .child(after)
}

/// The day's figures; without the Today API-equiv figure when This PC
/// reports `costs`, whose Today share the header draws ahead of them.
fn figures_view(offset: i8, shift: i8, figures: HeaderFigures, costs: bool, t: &UiTheme) -> Div {
    let cost = figures.cost;
    let today = (!costs).then(|| {
        div()
            .flex()
            .gap(px(4.0))
            .child("Today")
            .child(figure(shift, cost, "API-equiv", t))
    });
    let releases = figures.releases.into_iter().map(|release| {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a share between 0 and 1 of a 44 px bar"
        )]
        let fill = (44.0 * release.share) as f32;
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(crate::fonts::ui_px_at(offset, SMALL_TEXT))
            .child(release.name)
            .child(
                div()
                    .w(px(44.0))
                    .h(px(4.0))
                    .rounded(px(2.0))
                    .overflow_hidden()
                    .bg(gpui::rgb(t.chip))
                    .child(div().h_full().w(px(fill)).bg(gpui::rgb(t.lilac))),
            )
            .child(format!("{}/{}", release.done, release.total))
    });
    div()
        .flex()
        .flex_shrink(1.0)
        .min_w(px(0.0))
        .overflow_hidden()
        .items_center()
        .gap(px(16.0))
        .text_size(crate::fonts::ui_px_at(offset, 12.0))
        .text_color(gpui::rgb(t.text_2))
        .driver_id(|| "dashboard-figures".to_owned())
        .children(today)
        .child(figure(shift, figures.tokens, "tokens", t))
        .child(figure(
            shift,
            figures.commits.to_string(),
            count_label(figures.commits, "commit", "commits"),
            t,
        ))
        .when_some(figures.issues_done, |strip, done| {
            strip.child(figure(
                shift,
                done.to_string(),
                count_label(done, "issue Done", "issues Done"),
                t,
            ))
        })
        .children(releases)
        .when_some(figures.synced, |strip, synced| {
            strip.child(
                div()
                    .text_size(crate::fonts::ui_px_at(offset, 11.0))
                    .text_color(gpui::rgb(t.subtle))
                    .child(synced),
            )
        })
}

/// Where in the By status body each session's row sits: after its group's
/// heading, and after the rows, open drawers, ask blocks and nested rows
/// before it, as `by_status_body` pushes them; `drawer_open` says whether
/// a session's drawer is open.
pub(crate) fn row_indices(
    groups: &[(&'static str, Vec<RowCells>)],
    drawer_open: impl Fn(&str) -> bool,
) -> HashMap<String, usize> {
    let mut row_at = HashMap::new();
    let mut at = 0;
    for (_, rows) in groups {
        at += 1;
        for cells in rows {
            row_at.insert(cells.session_id.clone(), at);
            at += 1
                + usize::from(drawer_open(&cells.session_id))
                + usize::from(cells.ask.is_some())
                + cells.nested.len();
        }
    }
    row_at
}

/// The sessions waiting on the user, longest first, each chip opening By
/// status and scrolling its row into view, then the accounts chip, then the
/// order's hint.
fn queue_strip(
    chips: &[QueueChip],
    accounts: Option<&AccountsChip>,
    cx: &mut Context<RootView>,
) -> Div {
    let t = theme(cx);
    let mark = glyph(
        SessionStatus::AwaitingInput,
        false,
        SessionMode::Interactive,
        false,
        &theme(cx),
    );
    let chips = chips.iter().map(|chip| {
        let name = format!("dashboard-queue-{}", chip.session_id);
        let session_id = chip.session_id.clone();
        let selector = name.clone();
        div()
            .id(SharedString::from(name.clone()))
            .driver_id(move || selector)
            .flex()
            .flex_shrink(1.0)
            .items_center()
            .gap(px(7.0))
            .min_w(px(0.0))
            .max_w(px(560.0))
            .pl(px(7.0))
            .pr(px(9.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(gpui::rgba(t.ask_border))
            .bg(gpui::rgb(t.raised))
            .text_size(crate::fonts::ui_px(cx, 12.0))
            .cursor_pointer()
            .child(glyph_view(
                mark,
                GlyphSize::Leaf,
                &format!("{name}-glyph"),
                &theme(cx),
            ))
            .child(
                div()
                    .flex_none()
                    .font_family(DEFAULT_FAMILY)
                    .font_weight(FontWeight::BOLD)
                    .child(chip.title.clone()),
            )
            .child(line_text(&format!("{name}-prompt"), &chip.prompt).flex_1())
            .child(
                div()
                    .flex_none()
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .text_color(gpui::rgb(t.asking))
                    .child(chip.age.clone()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.scroll_by_status_to(&session_id, cx);
            }))
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(18.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(gpui::rgb(t.line))
        .bg(gpui::rgba(t.ask_wash))
        .driver_id(|| "dashboard-queue-strip".to_owned())
        .child(
            div()
                .flex_none()
                .text_size(crate::fonts::ui_px(cx, CAPS_TEXT))
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(t.asking))
                .child("QUEUE"),
        )
        .children(chips)
        .children(accounts.map(|chip| accounts_queue_chip(chip, cx)))
        .child(div().flex_1())
        .child(
            div()
                .flex_none()
                .text_size(crate::fonts::ui_px(cx, SMALL_TEXT))
                .text_color(gpui::rgb(t.subtle))
                .child(QUEUE_HINT),
        )
}

/// The queue strip's accounts chip, its text in the danger colour while
/// every account is blocked now and the warning one while they run dry
/// later; a click opens the footer's accounts popover.
fn accounts_queue_chip(chip: &AccountsChip, cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    let tone = if chip.blocked { t.danger } else { t.warning };
    div()
        .id("dashboard-queue-accounts")
        .driver_id(|| "dashboard-queue-accounts".to_owned())
        .flex()
        .flex_none()
        .items_center()
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(gpui::rgb(tone))
        .bg(gpui::rgb(t.raised))
        .text_size(crate::fonts::ui_px(cx, 12.0))
        .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
        .text_color(gpui::rgb(tone))
        .cursor_pointer()
        .child(chip.text.clone())
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.open_accounts();
            cx.notify();
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_linear_column_draws_no_issue_line() {
        let hidden = DrawerLinear {
            issue_hidden: true,
            ..DrawerLinear::default()
        };
        assert!(
            drawer_issue_lines("d", &hidden, &UiTheme::CONTRAST).is_empty(),
            "Linear off or a host without links: no issue line at all"
        );
    }

    #[test]
    fn a_shown_linear_column_without_an_issue_says_no_linear_issue() {
        let lines = drawer_issue_lines("d", &DrawerLinear::default(), &UiTheme::CONTRAST);
        assert_eq!(lines.len(), 1, "the 'No Linear issue' line alone");
    }

    #[test]
    fn dashboard_rows_wait_for_the_measured_width() {
        assert!(
            row_columns(None).is_none(),
            "no rows before the width is measured: a frame would draw the wrong column set"
        );
        assert_eq!(
            row_columns(Some(1000.0)),
            Some(visible_columns(1000.0)),
            "once measured, the rows draw in the columns its width fits"
        );
    }
}
