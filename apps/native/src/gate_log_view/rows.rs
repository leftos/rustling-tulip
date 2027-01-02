//! A gate log tab's lines: a list over every line of the log, each row its
//! time and its text on one line, whose text scrolls sideways with every other
//! row's. Each draw records the rows in view and asks
//! the run's host for the ones not held.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, DispatchPhase, Div, ElementId, Font, HitboxBehavior, ScrollEvent,
    SharedString, Stateful, UniformListScrollHandle, canvas, div, font, prelude::*, px,
    uniform_list,
};
use protocol::{GateLogLine, GateLogLineKind};

use super::bounds_probe;
use super::links::{LineMarks, line_links, line_text};
use crate::driver_id::DriverId as _;
use crate::follow_tab_view::{PAD_X, PAD_Y, line_size};
use crate::gate_log::{Find, GateLogView, drawn};
use crate::tool_links::ToolLinks;
use crate::ui_theme::{UiTheme, theme};
use crate::viewer_tab_view::{find_current_bg, find_match_bg};
use crate::{RootView, fonts, new_request_id};

/// The time column's width and the gap after it, in pixels.
const TIME_WIDTH: f32 = 44.0;
const TIME_GAP: f32 = 14.0;
/// How far past its last character a text scrolls, in pixels, so a rounded
/// width never cuts that character.
const END_SLACK: f32 = 1.0;
/// How many characters show after a match scrolled to sideways.
const MATCH_SPARE: f32 = 4.0;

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

/// How far a tab's text is scrolled sideways, and how wide the column that
/// shows it is, in pixels.
#[derive(Debug, Default)]
pub(super) struct Sideways {
    offset: f32,
    /// As last drawn.
    width: f32,
}

impl Sideways {
    /// The farthest a text `text` px wide scrolls: to its end at the column's
    /// right edge, and not at all when it fits.
    fn farthest(&self, text: f32) -> f32 {
        if text <= self.width {
            return 0.0;
        }
        (text - self.width).ceil() + END_SLACK
    }

    /// Scrolls a text `text` px wide to the right by `by`.
    fn scroll(&mut self, by: f32, text: f32) {
        self.offset = (self.offset + by).clamp(0.0, self.farthest(text));
    }

    /// Takes the column's width as drawn, for a text `text` px wide; returns
    /// whether that leaves less to scroll than the text was scrolled.
    fn measure(&mut self, width: f32, text: f32) -> bool {
        self.width = width;
        let farthest = self.farthest(text);
        let past = self.offset > farthest;
        self.offset = self.offset.min(farthest);
        past
    }

    /// Shows the stretch `at` of a line `line` px wide, in a text `text` px wide
    /// whose characters are `cell` px: at the text's start when it shows there,
    /// else just far enough, with [`MATCH_SPARE`] characters after it.
    fn reveal(&mut self, at: &Range<f32>, line: f32, text: f32, cell: f32) {
        // A longer line is cut by a `…` in the column's last character.
        if line <= self.width || at.end + cell <= self.width {
            self.reset();
            return;
        }
        let far = at.end + MATCH_SPARE * cell - self.width;
        self.offset = far.min(at.start).clamp(0.0, self.farthest(text));
    }

    /// Puts the text back at its start.
    pub(super) fn reset(&mut self) {
        self.offset = 0.0;
    }
}

/// How wide `cells` cells of `cell` px are, in pixels.
#[expect(
    clippy::cast_precision_loss,
    reason = "a line's character count is far below f32's exact range"
)]
fn cells_width(cells: usize, cell: f32) -> f32 {
    cells as f32 * cell
}

/// What every row of a tab's list is drawn by.
struct RowDraw<'a> {
    view: &'a GateLogView,
    tab_id: &'a str,
    /// A row's height, in pixels.
    height: f32,
    /// How far the text is scrolled sideways, in pixels.
    sideways: f32,
    /// Whether the run's folder is known.
    foldered: bool,
    /// The links already found in texts.
    links: &'a ToolLinks,
    /// The search of the tab's open find bar.
    find: Option<&'a Find>,
    t: &'a UiTheme,
}

impl RowDraw<'_> {
    /// Row `number` (tagged `gate-log-row-<id>-<number>`); empty while its
    /// line is not held.
    fn row(&self, number: u64) -> Stateful<Div> {
        let (view, t) = (self.view, self.t);
        let name = format!("gate-log-row-{}-{number}", self.tab_id);
        let marked = view.in_failure(number);
        let text = view
            .line(number)
            .map(|line| self.text(&name, number, line, marked));
        div()
            .id(ElementId::Name(SharedString::from(name.clone())))
            .driver_id(move || name)
            .relative()
            .flex()
            .w_full()
            .h(px(self.height))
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
            .child(self.margin(number))
            .children(text)
    }

    /// Row `number`'s time (tagged `gate-log-time-<id>-<number>`).
    fn margin(&self, number: u64) -> Div {
        let name = format!("gate-log-time-{}-{number}", self.tab_id);
        div()
            .driver_id(move || name)
            .flex_none()
            .w(px(TIME_WIDTH))
            .mr(px(TIME_GAP))
            .whitespace_nowrap()
            .text_right()
            .text_color(gpui::rgb(self.t.muted))
            .children(self.view.margin_time(number))
    }

    /// The text of row `name`, `line` numbered `number` (tagged
    /// `gate-log-text-<id>-<number>`): it starts as far left of its column as
    /// it is scrolled and ends, in `…` when it is longer, at the column's
    /// right edge.
    fn text(&self, name: &str, number: u64, line: &GateLogLine, marked: bool) -> Div {
        let tag = format!("gate-log-text-{}-{number}", self.tab_id);
        let on = self.find.and_then(Find::line) == Some(number);
        let marks = LineMarks {
            links: line_links(self.links, line, self.foldered),
            places: self.find.map_or_default(|find| find.places(&line.text)),
            tint: if on {
                find_current_bg(self.t)
            } else {
                find_match_bg(self.t)
            },
        };
        let text = line_text(name, self.tab_id, line, marks, self.t)
            .driver_id(move || tag)
            .ml(px(-self.sideways))
            .text_color(gpui::rgb(text_color(line, marked, self.t)));
        div().flex_1().min_w(px(0.0)).overflow_hidden().child(text)
    }
}

/// An empty layer over the rows of tab `tab_id` that takes a wheel's sideways
/// turn before the list does.
fn wheel_layer(tab_id: &str, cx: &Context<RootView>) -> impl IntoElement {
    let (root, tab_id) = (cx.weak_entity(), tab_id.to_owned());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let turned = root.update(cx, |root, cx| root.turn_gate_log(&tab_id, event, cx));
                if let Err(err) = turned {
                    tracing::debug!("a gate log wheel's root view has gone: {err:#}");
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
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
        let cell = self.gate_log_cell(cx);
        let text = self.gate_log_text_width(tab_id, cell);
        // Drawn after the list, which has scrolled by then.
        let probe = bounds_probe(
            move |root, bounds| {
                let column = bounds.size.width / px(1.0) - 2.0 * PAD_X - TIME_WIDTH - TIME_GAP;
                let tab = root.gate_log_tabs_ui.get_mut(&probed);
                let clamped = tab.is_some_and(|tab| tab.sideways.measure(column.max(0.0), text));
                let revealed = root.reveal_gate_log_match(&probed, text, cell);
                let rows = rows_in_view(&handle, height, total);
                root.gate_log_drawn(&probed, rows) || clamped || revealed
            },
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
            .child(wheel_layer(tab_id, cx))
    }

    /// The width of a cell of the lines' font, in pixels: its advance.
    fn gate_log_cell(&self, cx: &App) -> f32 {
        let (size, _) = line_size(cx);
        let text = cx.text_system();
        let drawn_in = text.resolve_font(&Font {
            weight: fonts::mono_weight(),
            ..font(self.log_family())
        });
        text.advance(drawn_in, size, 'm')
            .map_or(size / px(1.0) * 0.6, |advance| advance.width / px(1.0))
    }

    /// The width of the longest line held of gate log tab `tab_id`'s log, in
    /// pixels, its cells `cell` px wide each.
    fn gate_log_text_width(&self, tab_id: &str, cell: f32) -> f32 {
        let longest = self.gate_logs.tab(tab_id).map_or(0, GateLogView::longest);
        cells_width(longest, cell)
    }

    /// Scrolls gate log tab `tab_id`'s text, `text` px wide with cells of
    /// `cell` px, sideways to the match find went to, once its line is held and
    /// the column was drawn; returns whether it did.
    fn reveal_gate_log_match(&mut self, tab_id: &str, text: f32, cell: f32) -> bool {
        let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) else {
            return false;
        };
        let line = self.gate_logs.tab(tab_id).zip(tab.reveal);
        let line = line.and_then(|(view, number)| view.line(number));
        let Some(line) = line.filter(|_| tab.sideways.width > 0.0) else {
            return false;
        };
        tab.reveal = None;
        let places = self
            .gate_logs
            .find(tab_id)
            .map(|find| find.places(&line.text));
        let Some(place) = places.and_then(|places| places.into_iter().next()) else {
            tab.sideways.reset();
            return true;
        };
        let width = |end: usize| {
            let shown = line.text.get(..end).unwrap_or(&line.text);
            cells_width(drawn(shown).1, cell)
        };
        let at = width(place.start)..width(place.end);
        tab.sideways.reveal(&at, width(line.text.len()), text, cell);
        true
    }

    /// Turns the wheel over gate log tab `tab_id`'s rows: with Shift held or
    /// by its sideways part it scrolls their text sideways, and such a turn
    /// with no other part goes no further.
    fn turn_gate_log(&mut self, tab_id: &str, event: &ScrollEvent, cx: &mut Context<Self>) {
        let (_, height) = line_size(cx);
        let text = self.gate_log_text_width(tab_id, self.gate_log_cell(cx));
        let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) else {
            return;
        };
        let view = tab.scroll.0.borrow().base_handle.bounds().size;
        let delta = event.delta.pixel_delta(px(height), view);
        let shift = event.modifiers.shift;
        let by = if shift && delta.x == px(0.0) {
            delta.y
        } else {
            delta.x
        };
        if by != px(0.0) {
            tab.sideways.scroll(-by / px(1.0), text);
            tab.reveal = None;
            cx.notify();
        }
        if shift || delta.y == px(0.0) {
            cx.stop_propagation();
        }
    }

    fn draw_gate_log_rows(
        &self,
        tab_id: &str,
        rows: Range<usize>,
        height: f32,
        t: &UiTheme,
    ) -> Vec<AnyElement> {
        let (Some(view), Some(tab)) = (
            self.gate_logs.tab(tab_id),
            self.gate_log_tabs_ui.get(tab_id),
        ) else {
            return Vec::new();
        };
        let draw = RowDraw {
            view,
            tab_id,
            height,
            sideways: tab.sideways.offset,
            foldered: self.gate_log_foldered(tab_id),
            links: &self.chat.tool_links,
            find: self.gate_logs.find(tab_id),
            t,
        };
        rows.map(|row| draw.row(row as u64).into_any_element())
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
