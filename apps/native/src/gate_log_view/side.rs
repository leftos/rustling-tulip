//! The outline beside a gate log: the run's stages with how long each took,
//! its failures with when each happened, and the programs that used the most
//! CPU. A click on a stage or a failure goes to its line.

use chrono::{DateTime, TimeDelta, Utc};
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, SharedString, Stateful, StyledText, div,
    prelude::*, px,
};
use protocol::{GateLogFailure, GateLogStage};

use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{self, ui_px_at};
use crate::gate_log::{
    GateLogView, Outline, SentTo, clock_text, cpu_text, program_name, short_title, stage_name,
    stage_took, took_text,
};
use crate::gates::GateTabStatus;
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, UI_TEXT_SIZE, tooltip};

/// The list's width, in pixels.
const SIDE_WIDTH: f32 = 270.0;
/// A row's padding, in pixels, across and down.
const ROW_PAD_X: f32 = 12.0;
const ROW_PAD_Y: f32 = 3.0;

/// The Failures heading's one row in a failed run that lists none.
const NONE_RECOGNISED: &str = "None recognised";
/// The last Failures row when the log holds more than are listed.
const MORE_FAILURES: &str = "More failures are not listed";

/// A row of the list, `name` cut with "…" before `value`, muted at the right;
/// tagged `selector`.
fn side_row(selector: String, name: String, value: String, t: &UiTheme) -> Stateful<Div> {
    let text = truncating(&selector, StyledText::new(name)).flex_1();
    div()
        .id(ElementId::Name(SharedString::from(selector.clone())))
        .driver_id(move || selector)
        .flex()
        .gap(px(8.0))
        .px(px(ROW_PAD_X))
        .py(px(ROW_PAD_Y))
        .child(text)
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_color(gpui::rgb(t.muted))
                .child(value),
        )
}

/// A muted row of the Failures that only says something (tagged
/// `gate-log-failures-note-<id>`).
fn side_note(tab_id: &str, text: &'static str, t: &UiTheme) -> AnyElement {
    let name = format!("gate-log-failures-note-{tab_id}");
    div()
        .driver_id(move || name)
        .px(px(ROW_PAD_X))
        .py(px(ROW_PAD_Y))
        .text_color(gpui::rgb(t.muted))
        .child(text)
        .into_any_element()
}

/// Heading `title` over `rows`; none without rows.
fn side_block(title: &'static str, rows: Vec<AnyElement>, cx: &Context<RootView>) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    let weight = fonts::ui_weight_at(fonts::ui_weight_shift(cx), FontWeight::SEMIBOLD);
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .pb(px(8.0))
            .child(
                div()
                    .px(px(ROW_PAD_X))
                    .py(px(ROW_PAD_Y))
                    .font_weight(weight)
                    .text_color(gpui::rgb(theme(cx).muted))
                    .child(title),
            )
            .children(rows),
    )
}

/// A stage as its row shows it.
struct StageRow {
    name: String,
    took: String,
    line: u64,
    /// Whether the tab was sent to it, or else its top row belongs to it.
    marked: bool,
}

impl RootView {
    /// The outline of `view` for gate log tab `tab_id` (tagged
    /// `gate-log-side-<id>`), scrolling when it is taller than the tab.
    pub(super) fn gate_log_side(
        &self,
        tab_id: &str,
        view: &GateLogView,
        outline: &Outline,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let name = format!("gate-log-side-{tab_id}");
        let stages = self.stage_rows(tab_id, view, cx);
        let failures = Self::failure_rows(tab_id, view, outline, cx);
        let programs = outline
            .programs
            .iter()
            .enumerate()
            .map(|(index, program)| {
                let selector = format!("gate-log-cpu-{tab_id}-{index}");
                side_row(
                    selector,
                    program_name(program),
                    cpu_text(program.cpu_ms),
                    &t,
                )
                .into_any_element()
            })
            .collect();
        let scrolling = div()
            .id(ElementId::Name(SharedString::from(name.clone())))
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py(px(8.0))
            .children(side_block("Stages", stages, cx))
            .children(side_block("Failures", failures, cx))
            .children(side_block("Most CPU", programs, cx));
        div()
            .driver_id(move || name)
            .flex_none()
            .w(px(SIDE_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(gpui::rgb(t.line))
            .text_size(ui_px_at(fonts::ui_text_size(cx), UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text_2))
            .child(scrolling)
    }

    /// The time an open stage counts to: the wall clock while the run of gate
    /// log tab `tab_id` goes on, else the log's last line, since a run that
    /// was killed leaves its stage open.
    fn stage_clock(&self, tab_id: &str, view: &GateLogView, outline: &Outline) -> DateTime<Utc> {
        let now = self.wall_now();
        let status = self.gate_status_of(tab_id);
        if matches!(
            status,
            Some(GateTabStatus::Queued | GateTabStatus::Running { .. })
        ) {
            return now;
        }
        let last = i64::try_from(view.last_at_ms()).ok();
        let last = last.and_then(TimeDelta::try_milliseconds);
        let ended = outline.begun_at.zip(last);
        ended
            .and_then(|(begun, last)| begun.checked_add_signed(last))
            .unwrap_or(now)
    }

    /// The stages the side list of gate log tab `tab_id` shows, in order.
    fn stage_list(&self, tab_id: &str, view: &GateLogView) -> Vec<StageRow> {
        let Some(outline) = view.outline() else {
            return Vec::new();
        };
        let now = self.stage_clock(tab_id, view, outline);
        let top = view.rows(tab_id).start;
        let stages: Vec<(&GateLogStage, String)> = outline
            .stages
            .iter()
            .filter_map(|stage| Some((stage, stage_name(stage)?)))
            .collect();
        let current = match view.sent_to_stage(tab_id) {
            Some(line) => stages.iter().position(|(stage, _)| stage.line == line),
            None => stages.iter().rposition(|(stage, _)| stage.line <= top),
        };
        stages
            .into_iter()
            .enumerate()
            .map(|(index, (stage, name))| StageRow {
                name,
                took: took_text(stage_took(stage, outline.begun_at, now)),
                line: stage.line,
                marked: current == Some(index),
            })
            .collect()
    }

    /// How long each stage gate log tab `tab_id` lists has taken, as its row
    /// shows it, and whether the row is marked.
    #[must_use]
    pub fn gate_log_stages(&self, tab_id: &str) -> Vec<(String, bool)> {
        let Some(view) = self.gate_logs.tab(tab_id) else {
            return Vec::new();
        };
        let stages = self.stage_list(tab_id, view).into_iter();
        stages.map(|stage| (stage.took, stage.marked)).collect()
    }

    /// The rows of the stages.
    fn stage_rows(
        &self,
        tab_id: &str,
        view: &GateLogView,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = theme(cx);
        self.stage_list(tab_id, view)
            .into_iter()
            .enumerate()
            .map(|(index, stage)| {
                let selector = format!("gate-log-stage-{tab_id}-{index}");
                let row = side_row(selector, stage.name, stage.took, &t)
                    .when(stage.marked, |row| row.bg(gpui::rgb(t.hover_bg)));
                Self::goes_to(row, tab_id, SentTo::Stage(stage.line), cx)
            })
            .collect()
    }

    /// The rows of the failures, the one the tab was last sent to marked.
    fn failure_rows(
        tab_id: &str,
        view: &GateLogView,
        outline: &Outline,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = theme(cx);
        if outline.failures.is_empty() && view.failed() {
            return vec![side_note(tab_id, NONE_RECOGNISED, &t)];
        }
        let sent_to = view.sent_to(tab_id);
        let mut rows: Vec<AnyElement> = outline
            .failures
            .iter()
            .enumerate()
            .map(|(index, failure)| {
                let GateLogFailure {
                    title, line, at_ms, ..
                } = failure;
                let selector = format!("gate-log-failure-{tab_id}-{index}");
                let name = short_title(title).to_owned();
                let row = side_row(selector, name, clock_text(*at_ms), &t)
                    .tooltip(tooltip(title.clone()))
                    .when(sent_to == Some(*line), |row| {
                        row.bg(gpui::rgba(t.danger_wash))
                    });
                Self::goes_to(row, tab_id, SentTo::Failure(*line), cx)
            })
            .collect();
        if outline.more_failures {
            rows.push(side_note(tab_id, MORE_FAILURES, &t));
        }
        rows
    }

    /// `row`, a click on which sends tab `tab_id` to `to`.
    fn goes_to(row: Stateful<Div>, tab_id: &str, to: SentTo, cx: &mut Context<Self>) -> AnyElement {
        let hover = theme(cx).hover_bg;
        let tab_id = tab_id.to_owned();
        row.cursor_pointer()
            .hover(move |style| style.bg(gpui::rgb(hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.go_to_gate_line(&tab_id, to, cx);
            }))
            .into_any_element()
    }
}
