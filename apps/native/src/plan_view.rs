//! The Plan tab's body: the header with the repo pills, the chip for repos
//! with no team, the Active only switch, the Backlog chip and the sync line,
//! then the columns of cards or the state that stands in their place, and the
//! selected issue's detail docked beside them ([`detail`]). The board's model
//! is [`crate::plan`], its words are in [`text`]; this module only renders
//! them and forwards the clicks.

pub(crate) mod backlog;
mod card;
pub(crate) mod detail;
pub(crate) mod start;
pub(crate) mod teams;
mod text;

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, SharedString,
    Stateful, StyledText, div, prelude::*, px,
};
use protocol::{PlanIssue, PlanProblem};

use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{ui_px, ui_text_size, ui_weight, ui_weight_shift};
use crate::plan::{
    GroupKey, PlanBacklogView, PlanColumns, PlanFilter, PlanPill, TODO_GROUP_SHOWN, TodoGroup,
};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, UI_TEXT_SIZE, description_tooltip};
use text::{Body, SyncLine};

/// A column's least width, in px: a narrower tab scrolls the board sideways.
const COLUMN_MIN_WIDTH: f32 = 200.0;
/// The gap between two columns and the board's side padding, in px.
const COLUMN_GAP: f32 = 10.0;
const BOARD_PAD: f32 = 14.0;
/// The board's least width, its four columns at their least, and what an
/// open Backlog column adds.
const BOARD_MIN_WIDTH: f32 = 4.0 * COLUMN_MIN_WIDTH + 3.0 * COLUMN_GAP + 2.0 * BOARD_PAD;
const BACKLOG_MIN_WIDTH: f32 = COLUMN_MIN_WIDTH + COLUMN_GAP;
/// The sync line's greatest width, in px; a longer one ends in `…`.
const SYNC_MAX_WIDTH: f32 = 420.0;
/// A repo dot's size, in px.
const DOT: f32 = 7.0;
/// The Active only switch's track and knob, in px.
const TRACK_WIDTH: f32 = 24.0;
const TRACK_HEIGHT: f32 = 13.0;
const KNOB: f32 = 9.0;

/// A repo as the board names it.
struct RepoLook {
    name: String,
    accent: Option<u32>,
}

/// What every part of one frame's board reads.
struct Scene<'a> {
    t: UiTheme,
    now: DateTime<Utc>,
    columns: PlanColumns<'a>,
    /// The shown teams' backlogs.
    backlog: PlanBacklogView<'a>,
    /// This PC's repos by id.
    repos: HashMap<&'a str, RepoLook>,
    /// The repo that stands for each team key.
    teams: HashMap<&'a str, &'a str>,
}

impl Scene<'_> {
    /// The repo that stands for team `key`, when This PC lists it.
    fn team_repo(&self, key: &str) -> Option<&RepoLook> {
        self.repos.get(self.teams.get(key)?)
    }

    fn team_accent(&self, key: &str) -> Option<u32> {
        self.team_repo(key)?.accent
    }
}

/// One column's heading, its cards and what it says without any.
struct Column {
    name: &'static str,
    title: &'static str,
    empty: &'static str,
    rule: u32,
    /// The count in the heading, once it is known.
    count: Option<usize>,
    /// What the heading says beside the count.
    note: Option<String>,
    cards: Vec<AnyElement>,
}

impl RootView {
    /// The Plan tab's body.
    pub(crate) fn plan_board_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let filter = self.sidebar.plan_filter();
        let live = self.plan_live_repos();
        let store = &self.plan_ui.store;
        let all = store.columns(&PlanFilter::default(), &live, &BTreeSet::new());
        let scene = Scene {
            t,
            now: Utc::now(),
            columns: store.columns(filter, &live, &self.plan_ui.expanded),
            backlog: store.backlog(filter, &live),
            repos: self.plan_repo_looks(),
            teams: store.team_repos(filter, &live),
        };
        let all_total = all.counts.total();
        // An open Backlog column has cards of its own to show.
        let shown = if self.plan_backlog_open() {
            all_total
        } else {
            scene.columns.counts.total()
        };
        let body = text::body(self.plan_served(), store.status(), all_total, shown);
        let on_board = matches!(body, Body::NoMatch | Body::Columns);
        let body = match body {
            Body::Unsupported => line("plan-unsupported", text::UNSUPPORTED_TEXT.to_owned(), &t),
            Body::Loading => line("plan-loading", text::LOADING_TEXT.to_owned(), &t),
            Body::Problem(problem) => problem_view(&problem, &t, cx),
            Body::Failed(words) => line("plan-failed", words, &t),
            Body::NoMatch => no_match_view(&t, cx),
            Body::Columns => self.board_view(&scene, cx),
        };
        let board = div()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w(px(0.0))
            .child(self.plan_header(&scene, !all.pills.is_empty(), on_board, cx))
            .child(body);
        div()
            .relative()
            .flex()
            .flex_1()
            .size_full()
            .min_w(px(0.0))
            .bg(gpui::rgb(t.ground))
            .text_size(ui_px(cx, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text))
            .driver_id(|| "plan-view".to_owned())
            .child(detail::room_probe(cx))
            .children(self.plan_body(board, &scene, cx))
            .into_any_element()
    }

    /// This PC's repos by id, as the board names and colours them.
    fn plan_repo_looks(&self) -> HashMap<&str, RepoLook> {
        self.sidebar
            .repos()
            .iter()
            .map(|repo| {
                let look = RepoLook {
                    name: repo.name.clone(),
                    accent: self.sidebar.repo_accent(&HostKey::Local, &repo.id),
                };
                (repo.id.as_str(), look)
            })
            .collect()
    }

    /// The header row, which wraps on a narrow tab: the title and, with
    /// `pills`, All and the repos, then the chip for repos with no team; at
    /// the right the Active only switch, the Backlog chip over a board
    /// (`on_board`) and the sync line.
    fn plan_header(
        &self,
        scene: &Scene<'_>,
        pills: bool,
        on_board: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &scene.t;
        let picked = scene.columns.pills.iter().any(|pill| pill.selected);
        let all = pills.then(|| all_pill(!picked, t, cx));
        let repos: Vec<_> = scene
            .columns
            .pills
            .iter()
            .map(|pill| repo_pill(pill, scene, cx))
            .collect();
        let no_team = teams::no_team_chip(scene, cx);
        let backlog = on_board.then(|| self.backlog_chip(scene, cx));
        let sync = text::sync_line(&self.plan_ui.store.status(), scene.now)
            .filter(|_| self.plan_served())
            .map(|sync| sync_view(sync, t, cx));
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(px(8.0))
            .gap_y(px(6.0))
            .px(px(18.0))
            .py(px(9.0))
            .border_b_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.surface))
            .driver_id(|| "plan-header".to_owned())
            .child(
                div()
                    .flex_none()
                    .mr(px(6.0))
                    .text_size(ui_px(cx, 15.0))
                    .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                    .child("Plan"),
            )
            .children(all)
            .children(repos)
            .children(no_team)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .min_w(px(0.0))
                    .ml_auto()
                    .child(self.active_only_switch(t, cx))
                    .children(backlog)
                    .children(sync),
            )
    }

    /// The Active only switch.
    fn active_only_switch(&self, t: &UiTheme, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.sidebar.plan_filter().active_only;
        let (track, knob) = if on {
            (t.accent, t.on_accent)
        } else {
            (t.chip, t.subtle)
        };
        div()
            .id("plan-active-only")
            .driver_id(|| "plan-active-only".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .text_size(ui_px(cx, 12.0))
            .text_color(gpui::rgb(if on { t.text } else { t.text_2 }))
            .child("Active only")
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .when(on, Styled::justify_end)
                    .w(px(TRACK_WIDTH))
                    .h(px(TRACK_HEIGHT))
                    .px(px(2.0))
                    .rounded_full()
                    .bg(gpui::rgb(track))
                    .child(div().size(px(KNOB)).rounded_full().bg(gpui::rgb(knob))),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let mut filter = this.sidebar.plan_filter().clone();
                filter.active_only = !filter.active_only;
                this.set_plan_filter(filter, cx);
            }))
    }

    /// The Backlog column while it is open and the four columns, which scroll
    /// sideways under their least width.
    fn board_view(&self, scene: &Scene<'_>, cx: &mut Context<Self>) -> AnyElement {
        let backlog = self.backlog_column(scene, cx);
        let min_width = match &backlog {
            Some(_) => BOARD_MIN_WIDTH + BACKLOG_MIN_WIDTH,
            None => BOARD_MIN_WIDTH,
        };
        let columns: Vec<Div> = backlog
            .into_iter()
            .chain(self.board_columns(scene, cx))
            .map(|column| column_view(column, &scene.t, cx))
            .collect();
        div()
            .id("plan-board")
            .driver_id(|| "plan-board".to_owned())
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .child(
                div()
                    .flex()
                    .w_full()
                    .h_full()
                    .min_w(px(min_width))
                    .gap(px(COLUMN_GAP))
                    .px(px(BOARD_PAD))
                    .pt(px(COLUMN_GAP))
                    .children(columns),
            )
            .into_any_element()
    }

    fn board_columns(&self, scene: &Scene<'_>, cx: &mut Context<Self>) -> [Column; 4] {
        let (t, board) = (&scene.t, &scene.columns);
        let todo = board
            .todo
            .iter()
            .flat_map(|group| self.todo_group(group, scene, cx))
            .collect();
        [
            Column {
                name: "todo",
                title: "To do",
                empty: "Nothing to do",
                rule: t.faint,
                count: Some(board.counts.todo),
                note: None,
                cards: todo,
            },
            Column {
                name: "doing",
                title: "Doing",
                empty: "Nothing in progress",
                rule: t.working,
                count: Some(board.counts.doing),
                note: None,
                cards: self.plain_cards(&board.doing, scene, cx),
            },
            Column {
                name: "blocked",
                title: "Blocked",
                empty: "Nothing blocked",
                rule: t.danger,
                count: Some(board.counts.blocked),
                note: None,
                cards: self.plain_cards(&board.blocked, scene, cx),
            },
            Column {
                name: "done",
                title: "Done · 7 d",
                empty: "Nothing finished in 7 days",
                rule: t.lilac,
                count: Some(board.counts.done),
                note: None,
                cards: self.plain_cards(&board.done, scene, cx),
            },
        ]
    }

    fn plain_cards(
        &self,
        issues: &[&PlanIssue],
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        issues
            .iter()
            .map(|issue| self.plan_card(issue, false, scene, cx).into_any_element())
            .collect()
    }

    /// A To do group: its heading, its cards and the line that shows the
    /// rest or folds them again.
    fn todo_group(
        &self,
        group: &TodoGroup<'_>,
        scene: &Scene<'_>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut parts = vec![group_heading(group, scene, cx).into_any_element()];
        parts.extend(group.cards.iter().map(|card| {
            self.plan_card(card.issue, card.nested, scene, cx)
                .into_any_element()
        }));
        let label = if group.more > 0 {
            Some(format!("{} more · Show all", group.more))
        } else if group.cards.len() > TODO_GROUP_SHOWN {
            Some("Show fewer".to_owned())
        } else {
            None
        };
        parts.extend(label.map(|label| more_line(&group.key, label, &scene.t, cx)));
        parts
    }
}

/// A repo's dot in its accent, faint without one.
fn repo_dot(accent: Option<u32>, t: &UiTheme) -> Div {
    div()
        .flex_none()
        .size(px(DOT))
        .rounded_full()
        .bg(gpui::rgb(accent.unwrap_or(t.faint)))
}

/// A pill's frame tagged `selector`, lit while `selected`.
fn pill_frame(
    selector: String,
    selected: bool,
    t: &UiTheme,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = *t;
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .text_size(ui_px(cx, 12.0))
        .cursor_pointer()
        .when(selected, |pill| {
            pill.bg(gpui::rgb(t.chip))
                .border_color(gpui::rgb(t.text_2))
                .text_color(gpui::rgb(t.text))
        })
        .when(!selected, |pill| {
            pill.border_color(gpui::rgb(t.line_strong))
                .text_color(gpui::rgb(t.text_2))
                .hover(move |style| style.text_color(gpui::rgb(t.text)))
        })
}

fn all_pill(selected: bool, t: &UiTheme, cx: &mut Context<RootView>) -> Stateful<Div> {
    pill_frame("plan-pill-all".to_owned(), selected, t, cx)
        .child("All")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            let mut filter = this.sidebar.plan_filter().clone();
            filter.repo = None;
            this.set_plan_filter(filter, cx);
        }))
}

fn repo_pill(pill: &PlanPill<'_>, scene: &Scene<'_>, cx: &mut Context<RootView>) -> Stateful<Div> {
    let id = pill.repo_id.to_owned();
    let menu_id = id.clone();
    let look = scene.repos.get(pill.repo_id);
    let name = look.map_or_else(|| id.clone(), |look| look.name.clone());
    pill_frame(format!("plan-pill-{id}"), pill.selected, &scene.t, cx)
        .child(repo_dot(look.and_then(|look| look.accent), &scene.t))
        .child(name)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            let filter = text::picked(this.sidebar.plan_filter(), &id);
            this.set_plan_filter(filter, cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.open_plan_pill_menu(&menu_id, event.position, window, cx);
                cx.stop_propagation();
            }),
        )
}

/// The sync line, whole in its tooltip when it is cut.
fn sync_view(sync: SyncLine, t: &UiTheme, cx: &mut Context<RootView>) -> Stateful<Div> {
    let colour = if sync.stale { t.danger } else { t.subtle };
    let tag = format!("plan-sync={}", sync.text);
    div()
        .id("plan-sync")
        .driver_id(move || tag)
        .flex()
        .min_w(px(0.0))
        .max_w(px(SYNC_MAX_WIDTH))
        .text_size(ui_px(cx, 12.0))
        .text_color(gpui::rgb(colour))
        .tooltip(description_tooltip(sync.text.clone()))
        .child(truncating("plan-sync-text", StyledText::new(sync.text)))
}

/// One line in place of the columns, tagged `selector` and by its words.
fn line(selector: &'static str, words: String, t: &UiTheme) -> AnyElement {
    state_frame(selector, words, t).into_any_element()
}

fn state_frame(selector: &'static str, words: String, t: &UiTheme) -> Div {
    let tag = format!("{selector}={words}");
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .p(px(18.0))
        .text_color(gpui::rgb(t.text_2))
        .driver_id(|| selector.to_owned())
        .child(div().driver_id(move || tag).child(words))
}

/// Why the host has no board, with the way to mend it when there is one.
fn problem_view(problem: &PlanProblem, t: &UiTheme, cx: &mut Context<RootView>) -> AnyElement {
    let button = text::offers_settings(problem).then(|| {
        state_button("plan-open-settings", t, cx)
            .child("Open Linear settings")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_settings(window, cx);
                this.show_settings_tab("Linear", window, cx);
            }))
    });
    state_frame("plan-problem", text::problem_text(problem).to_owned(), t)
        .children(button)
        .into_any_element()
}

/// The filter hides every issue: say so and offer to drop it.
fn no_match_view(t: &UiTheme, cx: &mut Context<RootView>) -> AnyElement {
    let button = state_button("plan-clear-filter", t, cx)
        .child("Show all repos")
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            let filter = PlanFilter {
                detail_width: this.sidebar.plan_filter().detail_width,
                ..PlanFilter::default()
            };
            this.set_plan_filter(filter, cx);
        }));
    state_frame("plan-no-match", text::NO_MATCH_TEXT.to_owned(), t)
        .child(button)
        .into_any_element()
}

fn state_button(selector: &str, t: &UiTheme, cx: &mut Context<RootView>) -> Stateful<Div> {
    let (offset, shift) = (ui_text_size(cx), ui_weight_shift(cx));
    let size = ButtonSize::Compact;
    outlined_button(offset, shift, selector, size, true, Layer::Base, t)
}

/// One column: its rule, title, count and note, then its cards in a scroll
/// of their own.
fn column_view(column: Column, t: &UiTheme, cx: &mut Context<RootView>) -> Div {
    let name = column.name;
    let empty = column.cards.is_empty().then(|| {
        div()
            .px(px(4.0))
            .text_color(gpui::rgb(t.subtle))
            .driver_id(move || format!("plan-empty-{name}"))
            .child(column.empty)
    });
    let heading = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.0))
        .px(px(4.0))
        .pt(px(6.0))
        .pb(px(7.0))
        .border_t_2()
        .border_color(gpui::rgb(column.rule))
        .child(
            div()
                .font_weight(ui_weight(cx, FontWeight::SEMIBOLD))
                .child(column.title),
        )
        .children(column.count.map(|count| {
            let tag = format!("plan-count-{name}={count}");
            div()
                .text_size(ui_px(cx, 12.0))
                .text_color(gpui::rgb(t.subtle))
                .driver_id(move || tag)
                .child(count.to_string())
        }))
        .children(column.note.map(|note| {
            let tag = format!("plan-note-{name}={note}");
            div()
                .text_size(ui_px(cx, 12.0))
                .text_color(gpui::rgb(t.danger))
                .driver_id(move || tag)
                .child(note)
        }));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(COLUMN_MIN_WIDTH))
        .min_h(px(0.0))
        .driver_id(move || format!("plan-column-{name}"))
        .child(heading)
        .child(
            div()
                .id(SharedString::from(format!("plan-scroll-{name}")))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .gap(px(6.0))
                .pb(px(8.0))
                .overflow_y_scroll()
                .children(column.cards)
                .children(empty),
        )
}

/// A To do group's heading: its repo's dot and name, then its project.
fn group_heading(group: &TodoGroup<'_>, scene: &Scene<'_>, cx: &mut Context<RootView>) -> Div {
    let t = &scene.t;
    let team = &group.key.team_key;
    let look = scene.team_repo(team);
    let name = look.map_or_else(|| team.clone(), |look| look.name.clone());
    let id = format!("plan-group-{}", group_name(&group.key));
    let project = format!("· {}", group.name.unwrap_or("No project"));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .px(px(2.0))
        .pt(px(4.0))
        .text_size(ui_px(cx, 11.0))
        .text_color(gpui::rgb(t.subtle))
        .child(repo_dot(look.and_then(|look| look.accent), t))
        .child(
            div()
                .flex_none()
                .font_weight(ui_weight(cx, FontWeight::MEDIUM))
                .text_color(gpui::rgb(t.text_2))
                .child(name),
        )
        .child(truncating(&id, StyledText::new(project)).flex_1())
}

/// A group's name in its selectors: its team, then its project or `none`.
fn group_name(key: &GroupKey) -> String {
    let project = key.project_id.as_deref().unwrap_or("none");
    format!("{}-{project}", key.team_key)
}

/// The line that expands group `key`, or folds it again.
fn more_line(key: &GroupKey, label: String, t: &UiTheme, cx: &mut Context<RootView>) -> AnyElement {
    let t = *t;
    let selector = format!("plan-more-{}", group_name(key));
    let key = key.clone();
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector)
        .flex_none()
        .px(px(4.0))
        .py(px(2.0))
        .text_size(ui_px(cx, 11.5))
        .text_color(gpui::rgb(t.subtle))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .child(label)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_plan_group(&key);
            cx.notify();
        }))
        .into_any_element()
}
