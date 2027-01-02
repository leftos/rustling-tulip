//! A gate log tab's lines: a list over every line of the log, each row its
//! time and its text on one line. Each draw records the rows in view and asks
//! the run's host for the ones not held.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, ElementId, HighlightStyle, ScrollEvent, SharedString, StyledText,
    UniformListScrollHandle, div, prelude::*, px, uniform_list,
};
use protocol::{GateLogLine, GateLogLineKind};

use super::bounds_probe;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::follow_tab_view::{PAD_X, PAD_Y, line_size};
use crate::gate_log::{GateLogView, WordTone, status_word};
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, fonts, new_request_id};

/// The time column's width and the gap after it, in pixels.
const TIME_WIDTH: f32 = 44.0;
const TIME_GAP: f32 = 14.0;

/// The rows a list scrolled by `scroll` shows, `row_height` px tall each, of
/// `total`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the rows are floored or raised to whole numbers, at least zero"
)]
fn rows_in_view(scroll: &UniformListScrollHandle, row_height: f32, total: u64) -> Range<u64> {
    let (top, height) = {
        let state = scroll.0.borrow();
        let handle = &state.base_handle;
        (
            -handle.offset().y / px(1.0),
            handle.bounds().size.height / px(1.0),
        )
    };
    if row_height <= 0.0 || height <= 0.0 {
        return 0..0;
    }
    let first = (top / row_height).floor().max(0.0) as u64;
    let end = ((top + height) / row_height).ceil().max(0.0) as u64;
    first.min(total)..end.min(total)
}

/// The colour of `line`'s text, in a failure's block when `marked`.
fn text_color(line: &GateLogLine, marked: bool, t: &UiTheme) -> u32 {
    match line.kind {
        _ if marked => t.text,
        GateLogLineKind::Verdict => t.text,
        GateLogLineKind::Note => t.muted,
        GateLogLineKind::Command | GateLogLineKind::Unknown => t.text_2,
    }
}

/// `line`'s text, its status word in its own colour.
fn line_text(line: &GateLogLine, t: &UiTheme) -> StyledText {
    let word = status_word(line).map(|(at, tone)| {
        let color = match tone {
            WordTone::Good => t.waiting,
            WordTone::Bad => t.danger,
            WordTone::Warning => t.ochre,
        };
        (at, HighlightStyle::color(gpui::rgb(color).into()))
    });
    StyledText::new(line.text.clone()).with_highlights(word)
}

/// Row `number` of `view` in tab `tab_id` (tagged
/// `gate-log-row-<id>-<number>`), `height` px tall; empty while its line is
/// not held.
fn log_row(view: &GateLogView, tab_id: &str, number: u64, height: f32, t: &UiTheme) -> Div {
    let name = format!("gate-log-row-{tab_id}-{number}");
    let marked = view.in_failure(number);
    let text = view.line(number).map(|line| {
        truncating(&name, line_text(line, t))
            .flex_1()
            .text_color(gpui::rgb(text_color(line, marked, t)))
    });
    div()
        .driver_id(move || name)
        .relative()
        .flex()
        .w_full()
        .h(px(height))
        .px(px(PAD_X))
        .overflow_hidden()
        .when(marked, |row| {
            row.bg(gpui::rgba(t.danger_wash)).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(gpui::rgb(t.danger)),
            )
        })
        .child(
            div()
                .flex_none()
                .w(px(TIME_WIDTH))
                .mr(px(TIME_GAP))
                .whitespace_nowrap()
                .text_right()
                .text_color(gpui::rgb(t.muted))
                .children(view.margin_time(number)),
        )
        .children(text)
}

impl RootView {
    /// The lines of gate log tab `tab_id` (tagged `gate-log-rows-<id>`),
    /// `total` of them, in the terminal font, scrolled by `scroll`: at the end
    /// while the tab follows it, and holding still while scrolled up.
    pub(super) fn gate_log_rows(
        &self,
        tab_id: &str,
        total: u64,
        scroll: &UniformListScrollHandle,
        cx: &mut Context<Self>,
    ) -> Div {
        let (size, height) = line_size(cx);
        let name = format!("gate-log-rows-{tab_id}");
        if self.gate_logs.tab_following(tab_id) == Some(true) {
            scroll.scroll_to_bottom();
        }
        let (drawn, scrolled) = (tab_id.to_owned(), tab_id.to_owned());
        let list = uniform_list(
            ElementId::Name(SharedString::from(name.clone())),
            usize::try_from(total).unwrap_or(usize::MAX),
            cx.processor(move |this, rows: Range<usize>, _, cx| {
                this.draw_gate_log_rows(&drawn, rows, height, &theme(cx))
            }),
        )
        .track_scroll(scroll)
        .on_scroll(cx.listener({
            let scroll = scroll.clone();
            move |_, _: &ScrollEvent, _, cx| {
                let (tab_id, scroll) = (scrolled.clone(), scroll.clone());
                let root = cx.weak_entity();
                // Read once the wheel has moved the lines.
                cx.defer(move |cx| {
                    let at_end = scroll.is_scrolled_to_end().unwrap_or(true);
                    let read = root.update(cx, |this, cx| {
                        this.gate_logs.scrolled(&tab_id, at_end);
                        cx.notify();
                    });
                    if let Err(err) = read {
                        tracing::debug!("a gate log scroll's root view has gone: {err:#}");
                    }
                });
            }
        }))
        .size_full();
        let (probed, handle) = (tab_id.to_owned(), scroll.clone());
        // Drawn after the list, which has scrolled by then.
        let probe = bounds_probe(
            move |root, _| root.gate_log_drawn(&probed, rows_in_view(&handle, height, total)),
            cx,
        );
        div()
            .driver_id(move || name)
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .py(px(PAD_Y))
            .font_family(self.log_family())
            .font_weight(fonts::mono_weight())
            .text_size(size)
            .line_height(px(height))
            .child(list)
            .child(probe)
    }

    fn draw_gate_log_rows(
        &self,
        tab_id: &str,
        rows: Range<usize>,
        height: f32,
        t: &UiTheme,
    ) -> Vec<AnyElement> {
        let Some(view) = self.gate_logs.tab(tab_id) else {
            return Vec::new();
        };
        rows.map(|row| log_row(view, tab_id, row as u64, height, t).into_any_element())
            .collect()
    }

    /// Gate log tab `tab_id` drew `rows`: asks the run's host for the lines
    /// not held there. Returns whether other rows were in view before.
    fn gate_log_drawn(&mut self, tab_id: &str, rows: Range<u64>) -> bool {
        let drawn = self.gate_logs.drawn(tab_id, rows, new_request_id);
        for (host, ask) in drawn.asks {
            self.send_to(&host, ask);
        }
        drawn.moved
    }
}
