//! Gate log tabs: the header of a tab that follows a gate run's log, which
//! names the tab, the slot the run held, how it stands, the log's path and
//! the host when that is not This PC, and carries Follow while the tab is
//! scrolled up and the buttons that copy the path and, on This PC, open it in
//! the default app; the banner of a failed run under it; and what the tab
//! says in place of lines. Where the host's daemon offers a view of the log,
//! the tab draws it: its numbered lines ([`rows`]) and their links
//! ([`links`]), with the run's outline
//! beside them ([`side`]), or over them behind the header's Outline button in
//! a narrow tab, and finds text in them ([`find_bar`]).

mod find_bar;
mod links;
mod rows;
mod side;

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, MouseDownEvent, Pixels, ScrollStrategy, Stateful,
    StyledText, UniformListScrollHandle, Window, WindowId, canvas, div, prelude::*, px,
};
use protocol::{ClientMessage, GateClaim, GateHistoryRun, GateState};

use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::follow_tab_view::{Followed, FollowedSource, PAD_X, followed};
use crate::fonts::{self, ui_px_at};
use crate::gate_log::SentTo;
use crate::gates::{self, GateTabStatus, RunKey, RunResult};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, UI_TEXT_SIZE};

/// What a gate log tab says when the daemon of its host, named `host`,
/// cannot follow gate logs.
pub(crate) fn gate_cannot_follow(host: &str) -> String {
    format!("{host}'s daemon does not follow gate logs")
}

/// What a gate log tab says before its log sent any data.
pub(crate) const GATE_WAITING: &str = "Waiting for the gate's log\u{2026}";

/// What a gate log tab says when the daemon of its host, named `host`,
/// refuses its run as not found.
pub(crate) fn gate_run_gone(host: &str) -> String {
    format!("{host}'s daemon no longer knows this gate run, so its log cannot be followed.")
}

/// What a gate log tab says in place of lines once a later run has written
/// over its run's log.
pub(crate) const GATE_LOG_OVERWRITTEN: &str = "A later run has overwritten this log.";

/// The muted first line of a gate log tab whose log is not shown from its
/// start.
pub(crate) const GATE_CUT_NOTE: &str = "Earlier lines are not shown";

/// The claim with gate `pid` and slot start `started` in `state`, while it
/// holds that claim.
fn live_claim(state: Option<&GateState>, (pid, started): RunKey) -> Option<&GateClaim> {
    gates::every_slot(state?)
        .filter_map(|slot| slot.claim.as_ref())
        .find(|claim| claim.pid == Some(pid) && claim.started == Some(started))
}

/// A held time of the seconds between `since` and `now`.
fn elapsed_text(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = i32::try_from((now - since).num_seconds()).unwrap_or(i32::MAX);
    gates::held_text(Some(f64::from(seconds)))
}

/// `word`, then ` · ` and the held time when it is known.
fn with_held(word: &str, held_seconds: Option<f64>) -> String {
    let held = gates::held_text(held_seconds);
    if held.is_empty() {
        word.to_owned()
    } else {
        format!("{word} \u{b7} {held}")
    }
}

/// What a gate log tab's state chip says at `now`; none for a run
/// neither the gate state, the claim memory nor the history knows.
fn chip_text(status: GateTabStatus, now: DateTime<Utc>) -> Option<String> {
    let (result, held_seconds) = match status {
        GateTabStatus::Running { since } => {
            return Some(format!("Running \u{b7} {}", elapsed_text(since, now)));
        }
        GateTabStatus::Queued => return Some("Queued".to_owned()),
        GateTabStatus::Unknown => return None,
        GateTabStatus::Ended {
            result,
            held_seconds,
            ..
        } => (result, held_seconds),
    };
    Some(match result {
        Some(RunResult::Ok) => with_held("Passed", held_seconds),
        Some(RunResult::Failed) => with_held("Failed", held_seconds),
        Some(RunResult::TimedOut) => with_held("Timed out", held_seconds),
        Some(RunResult::Abandoned) => "Abandoned".to_owned(),
        _ => "Ended".to_owned(),
    })
}

/// The colour of a gate log tab's state chip: the accent while running,
/// the queue rows' ochre while queued, the Gates panel's ok glyph colour for
/// a pass, danger for a bad end, muted otherwise.
fn chip_color(status: GateTabStatus, t: &UiTheme) -> u32 {
    match status {
        GateTabStatus::Running { .. } => t.accent,
        GateTabStatus::Queued => t.ochre,
        GateTabStatus::Ended {
            result: Some(RunResult::Ok),
            ..
        } => t.waiting,
        GateTabStatus::Ended {
            result: Some(result),
            ..
        } if result.bad() => t.danger,
        _ => t.muted,
    }
}

/// The banner under a failed, timed out or abandoned run's header.
fn banner_text(status: GateTabStatus) -> Option<String> {
    let GateTabStatus::Ended {
        result: Some(result),
        status,
        ..
    } = status
    else {
        return None;
    };
    match (result, status) {
        (RunResult::Failed, Some(code)) => Some(format!("The gate failed with exit {code}.")),
        (RunResult::Failed, None) => Some("The gate failed.".to_owned()),
        (RunResult::TimedOut, _) => Some("The gate timed out.".to_owned()),
        (RunResult::Abandoned, _) => Some("The gate was abandoned.".to_owned()),
        _ => None,
    }
}

/// A gate log tab's state chip (tagged `follow-tab-state-<id>`).
fn status_chip(
    tab_id: &str,
    status: GateTabStatus,
    now: DateTime<Utc>,
    t: &UiTheme,
) -> Option<Div> {
    let text = chip_text(status, now)?;
    let name = format!("follow-tab-state-{tab_id}");
    Some(
        div()
            .driver_id(move || name)
            .flex_none()
            .whitespace_nowrap()
            .text_color(gpui::rgb(chip_color(status, t)))
            .child(text),
    )
}

/// A failed run's banner (tagged `follow-tab-banner-<id>`): one line
/// washed and barred in the danger colour, as the Gates panel's bad rows.
fn status_banner(tab_id: &str, status: GateTabStatus, offset: i8, t: &UiTheme) -> Option<Div> {
    let text = banner_text(status)?;
    let name = format!("follow-tab-banner-{tab_id}");
    Some(
        div()
            .driver_id(move || name)
            .relative()
            .flex_none()
            .px(px(PAD_X))
            .py(px(4.0))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_size(ui_px_at(offset, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.danger_text))
            .bg(gpui::rgba(t.danger_wash))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.0))
                    .bg(gpui::rgb(t.danger)),
            )
            .child(text),
    )
}

/// The muted note over a gate log's lines (tagged `follow-tab-cut-<id>`)
/// when earlier lines are not shown.
pub(crate) fn cut_note(tab_id: &str, t: &UiTheme) -> Div {
    let name = format!("follow-tab-cut-{tab_id}");
    div()
        .driver_id(move || name)
        .text_color(gpui::rgb(t.muted))
        .child(GATE_CUT_NOTE)
}

/// A gate log tab's header buttons.
#[derive(Debug, Clone, Copy)]
enum GateHeaderAction {
    CopyPath,
    OpenDefault,
}

impl GateHeaderAction {
    fn label(self) -> &'static str {
        match self {
            Self::CopyPath => "Copy path",
            Self::OpenDefault => "Open in default app",
        }
    }

    fn selector(self, tab_id: &str) -> String {
        match self {
            Self::CopyPath => format!("follow-tab-copy-path-{tab_id}"),
            Self::OpenDefault => format!("follow-tab-open-{tab_id}"),
        }
    }
}

/// A gate log tab's header button `action` (tagged as
/// [`GateHeaderAction::selector`] names it), styled as a viewer tab's header
/// buttons; disabled while the run's `log` is not known.
fn gate_header_button(
    tab_id: &str,
    action: GateHeaderAction,
    log: Option<String>,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let button = outlined_button(
        fonts::ui_text_size(cx),
        fonts::ui_weight_shift(cx),
        &action.selector(tab_id),
        ButtonSize::Compact,
        log.is_some(),
        Layer::Base,
        &theme(cx),
    )
    .flex_none()
    .child(action.label());
    let Some(log) = log else {
        return button;
    };
    button.on_click(
        cx.listener(move |this, _: &ClickEvent, window, cx| match action {
            GateHeaderAction::CopyPath => this.copy_to_clipboard(&log, cx),
            GateHeaderAction::OpenDefault => this.open_gate_log(Some(log.clone()), window, cx),
        }),
    )
}

/// How much more of a header's missing width the tab's name gives up than the
/// slot does, so that the name goes first.
const NAME_SHRINK: f32 = 10_000.0;

/// The space between the parts of a gate log tab's header, in pixels.
const PART_GAP: f32 = 8.0;

/// The log's path in a gate log tab's header, in the room the other parts
/// leave.
fn header_path(log: Option<String>, t: &UiTheme) -> Div {
    let path = div()
        .pl(px(PART_GAP))
        .whitespace_nowrap()
        .overflow_hidden()
        .text_ellipsis()
        .text_color(gpui::rgb(t.muted))
        .children(log);
    div().flex_1().min_w(px(0.0)).overflow_hidden().child(path)
}

/// `words` of a gate log tab's header on one line (tagged `tag`), which ends
/// in `…` where the header is too narrow for it, giving up width by `shrink`.
fn header_words(tag: String, words: String, shrink: f32) -> Div {
    let words = truncating(&tag, StyledText::new(words)).pr(px(PART_GAP));
    div()
        .driver_id(move || tag)
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_shrink(shrink)
        .child(words)
}

/// The tab width under which the outline is not beside the log.
const NARROW_BELOW: f32 = 720.0;

/// How many rows lead up to the line a tab is sent to.
const LEAD_ROWS: u64 = 2;

/// What a gate log tab's window holds of it.
#[derive(Debug, Default)]
pub(crate) struct GateLogTab {
    scroll: UniformListScrollHandle,
    /// How far its text is scrolled sideways.
    sideways: rows::Sideways,
    /// The body's width as last drawn.
    width: Option<Pixels>,
    /// The Outline button's bounds as last drawn.
    button: Option<Bounds<Pixels>>,
    /// Whether the Outline button opened the outline over the log.
    outline_open: bool,
    /// The find bar's field, once the bar was opened.
    find: Option<find_bar::FindField>,
    /// The line of the match find went to, until its text is scrolled sideways
    /// to it.
    reveal: Option<u64>,
}

/// Each gate log tab's part of the window, by tab id, while the tab is in the
/// layout.
pub(crate) type GateLogTabs = HashMap<String, GateLogTab>;

/// The list's top row with line `line` under the rows that lead to it.
fn lead_row(line: u64) -> usize {
    usize::try_from(line.saturating_sub(LEAD_ROWS)).unwrap_or(usize::MAX - 1)
}

impl GateLogTab {
    fn narrow(&self) -> bool {
        self.width.is_some_and(|width| width < px(NARROW_BELOW))
    }
}

/// An empty layer over its parent that hands its bounds to `record` each time
/// it is drawn; when that returns true the window is drawn again after the
/// frame, since gpui drops a notify made while it draws.
fn bounds_probe(
    record: impl FnOnce(&mut RootView, Bounds<Pixels>) -> bool + 'static,
    cx: &Context<RootView>,
) -> impl IntoElement {
    let root = cx.weak_entity();
    canvas(
        move |bounds, _, cx| {
            // Fails only when the root view is gone, and the tab with it.
            let moved = root.update(cx, |root, _| record(root, bounds));
            if moved.unwrap_or(false) {
                cx.defer(move |cx| {
                    root.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl RootView {
    /// Gate log tab `tab_id` reads the view of `run`'s log on `host`: the
    /// message to send under `request_id`, when one is owed.
    pub(crate) fn open_gate_log_view(
        &mut self,
        tab_id: &str,
        host: &HostKey,
        run: RunKey,
        request_id: String,
    ) -> Option<ClientMessage> {
        self.gate_log_tabs_ui.entry(tab_id.to_owned()).or_default();
        let (ask, line) = self.gate_logs.open_tab(host, run, tab_id, request_id);
        self.scroll_gate_logs(line.map(|line| (tab_id.to_owned(), line)));
        ask
    }

    /// Scrolls each tab of `jumps` to its line, under the rows that lead to
    /// it, its text back at its start.
    pub(crate) fn scroll_gate_logs(&mut self, jumps: impl IntoIterator<Item = (String, u64)>) {
        for (tab_id, line) in jumps {
            let tab = self.gate_log_tabs_ui.entry(tab_id).or_default();
            tab.scroll
                .scroll_to_item_strict(lead_row(line), ScrollStrategy::Top);
            tab.sideways.reset();
            tab.reveal = None;
        }
    }

    /// Sends gate log tab `tab_id` to the line of `to`, and closes the outline
    /// over its log.
    fn go_to_gate_line(&mut self, tab_id: &str, to: SentTo, cx: &mut Context<Self>) {
        let (SentTo::Stage(line) | SentTo::Failure(line)) = to;
        self.gate_logs.sent(tab_id, to);
        self.scroll_gate_logs([(tab_id.to_owned(), line)]);
        if let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) {
            tab.outline_open = false;
        }
        cx.notify();
    }

    /// The texts of the held lines gate log tab `tab_id` shows.
    pub(crate) fn gate_log_lines_in_view(&self, tab_id: &str) -> Vec<String> {
        let Some(view) = self.gate_logs.tab(tab_id) else {
            return Vec::new();
        };
        view.rows(tab_id)
            .filter_map(|number| view.line(number))
            .map(|line| line.text.clone())
            .collect()
    }

    /// Whether the outline lies over the log window `here` draws, which Esc
    /// pressed there closes.
    pub(crate) fn gate_log_outline_open(&self, here: WindowId) -> bool {
        self.window_tab(here)
            .and_then(|tab| self.gate_log_tabs_ui.get(&tab.id))
            .is_some_and(|tab| tab.outline_open && tab.narrow())
    }

    /// Opens the outline over tab `tab_id`'s log, drawn in `window`, or closes
    /// it. The tab takes the keyboard, so Esc there closes it.
    fn toggle_gate_log_outline(
        &mut self,
        tab_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id) else {
            return;
        };
        tab.outline_open = !tab.outline_open;
        self.gate_log_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the outline over the log window `here` draws.
    pub(crate) fn close_gate_log_outline(&mut self, here: WindowId, cx: &mut Context<Self>) {
        let Some(tab_id) = self.window_tab(here).map(|tab| tab.id.clone()) else {
            return;
        };
        if let Some(tab) = self.gate_log_tabs_ui.get_mut(&tab_id) {
            tab.outline_open = false;
            cx.notify();
        }
    }

    /// A press outside the outline over tab `tab_id`'s log closes it; one on
    /// the Outline button is left to the button.
    fn press_outside_outline(
        &mut self,
        tab_id: &str,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.gate_log_tabs_ui.get_mut(tab_id)
            && !tab.button.is_some_and(|at| at.contains(&event.position))
        {
            tab.outline_open = false;
            cx.notify();
        }
    }

    /// The Outline button (tagged `gate-log-outline-<id>`) of a narrow gate
    /// log tab: a click opens the outline over the log, or closes it.
    fn outline_button(&self, tab_id: &str, cx: &mut Context<Self>) -> Option<Div> {
        self.gate_logs.tab(tab_id)?.outline()?;
        if !self.gate_log_tabs_ui.get(tab_id)?.narrow() {
            return None;
        }
        let (tab, probed) = (tab_id.to_owned(), tab_id.to_owned());
        let button = outlined_button(
            fonts::ui_text_size(cx),
            fonts::ui_weight_shift(cx),
            &format!("gate-log-outline-{tab_id}"),
            ButtonSize::Compact,
            true,
            Layer::Base,
            &theme(cx),
        )
        .child("Outline")
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.toggle_gate_log_outline(&tab, window, cx);
        }));
        let probe = bounds_probe(
            move |root, bounds| {
                if let Some(tab) = root.gate_log_tabs_ui.get_mut(&probed) {
                    tab.button = Some(bounds);
                }
                false
            },
            cx,
        );
        Some(div().relative().flex_none().child(button).child(probe))
    }

    /// The body of gate log tab `tab_id` reading a view: the outline beside
    /// the log, or over it once opened in a narrow tab.
    pub(crate) fn gate_log_body(&self, tab_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let (Some(view), Some(tab)) = (
            self.gate_logs.tab(tab_id),
            self.gate_log_tabs_ui.get(tab_id),
        ) else {
            return div().into_any_element();
        };
        let t = theme(cx);
        let outline = view.outline();
        let beside = outline
            .filter(|_| !tab.narrow())
            .map(|outline| self.gate_log_side(tab_id, view, outline, cx));
        let over = outline
            .filter(|_| tab.narrow() && tab.outline_open)
            .map(|outline| {
                let pressed = tab_id.to_owned();
                self.gate_log_side(tab_id, view, outline, cx)
                    .absolute()
                    .top_0()
                    .left_0()
                    .bg(gpui::rgb(t.panel_bg))
                    .occlude()
                    .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.press_outside_outline(&pressed, event, cx);
                    }))
            });
        let probed = tab_id.to_owned();
        let probe = bounds_probe(
            move |root, bounds| {
                let Some(tab) = root.gate_log_tabs_ui.get_mut(&probed) else {
                    return false;
                };
                let moved = tab.width.replace(bounds.size.width) != Some(bounds.size.width);
                tab.outline_open &= tab.narrow();
                moved
            },
            cx,
        );
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .bg(gpui::rgb(t.sunken))
            .child(probe)
            .children(beside)
            .child(self.gate_log_rows(tab_id, view.total(), &tab.scroll, cx))
            .children(over)
            .into_any_element()
    }

    /// The gate run gate log tab `tab_id` follows, with its host.
    fn gate_run_of(&self, tab_id: &str) -> Option<(HostKey, RunKey)> {
        let tab = followed(self.tabs.tab(tab_id)?)?;
        match tab.source {
            FollowedSource::GateLog { pid, started } => Some((tab.host, (pid, started))),
            FollowedSource::File { .. } => None,
        }
    }

    /// How the run gate log tab `tab_id` follows stands; none for another
    /// tab.
    fn gate_status_of(&self, tab_id: &str) -> Option<GateTabStatus> {
        let (host, key) = self.gate_run_of(tab_id)?;
        Some(self.gate_tab_status(&host, key))
    }

    /// Every gate log tab in the layout, with the host and the run it
    /// follows.
    pub(crate) fn gate_log_tabs(&self) -> Vec<(&str, HostKey, RunKey)> {
        self.follow_tabs()
            .into_iter()
            .filter_map(|tab| match tab.source {
                FollowedSource::GateLog { pid, started } => {
                    Some((tab.tab_id, tab.host, (pid, started)))
                }
                FollowedSource::File { .. } => None,
            })
            .collect()
    }

    /// What gate log tab `tab_id`'s state chip says; none for another tab
    /// or a run nothing knows.
    #[must_use]
    pub fn follow_tab_chip(&self, tab_id: &str) -> Option<String> {
        chip_text(self.gate_status_of(tab_id)?, self.wall_now())
    }

    /// The slot gate log tab `tab_id`'s run held, as its header names it.
    #[must_use]
    pub fn follow_tab_slot(&self, tab_id: &str) -> Option<String> {
        let (host, key) = self.gate_run_of(tab_id)?;
        self.gate_run_slot(&host, key)
    }

    /// The banner under gate log tab `tab_id`'s header, for a failed,
    /// timed out or abandoned run.
    #[must_use]
    pub fn follow_tab_banner(&self, tab_id: &str) -> Option<String> {
        banner_text(self.gate_status_of(tab_id)?)
    }

    /// The log of gate run `key` of `host`, a path on that host: the
    /// remembered claim's, else the live one's, else the history's.
    fn gate_run_log(&self, host: &HostKey, key: RunKey) -> Option<String> {
        self.gate_run_says(host, key, |claim| claim.log.clone(), |run| run.log.clone())
    }

    /// What the remembered claim of gate run `key` of `host` says, as
    /// `of_claim` reads it, else the live one, else the history's row, as
    /// `of_run` reads it.
    fn gate_run_says(
        &self,
        host: &HostKey,
        key: RunKey,
        of_claim: fn(&GateClaim) -> Option<String>,
        of_run: fn(&GateHistoryRun) -> Option<String>,
    ) -> Option<String> {
        self.gate_claim_seen(host, key)
            .and_then(|seen| of_claim(&seen.claim))
            .or_else(|| live_claim(self.gates_ui.state(host), key).and_then(of_claim))
            .or_else(|| of_run(self.gate_history_run(host, key)?.run))
    }

    /// A gate log tab's header: a row with the tab's name, the slot the run
    /// held (muted), its state chip, the log's path (muted, ellipsized), its
    /// host's name when that is not This PC, Find on a tab that reads a view,
    /// Outline in a narrow tab, Follow while the tab is scrolled up, and Copy
    /// path and Open in default app, which need the path; under it a failed
    /// run's banner and the open find bar. The slot and the path come from the
    /// client's claim memory, so they stay once the run ends, and for a run it never saw
    /// busy from the history. A remote host's path is no path here, so its tab
    /// has no Open in default app.
    pub(crate) fn gate_log_header(
        &self,
        followed: &Followed<'_>,
        key: RunKey,
        cx: &mut Context<Self>,
    ) -> Div {
        let (tab_id, host) = (followed.tab_id, &followed.host);
        let t = theme(cx);
        let offset = fonts::ui_text_size(cx);
        let name = self.tabs.tab(tab_id).map_or_default(|tab| tab.name.clone());
        let slot = self.gate_run_slot(host, key);
        let log = self.gate_run_log(host, key);
        let status = self.gate_tab_status(host, key);
        // What gives way, apart from the buttons: the row's gap beside a part
        // of no width would push them out, so the parts carry their own.
        let words = div()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .items_center()
            .child(
                header_words(format!("gate-log-name-{tab_id}"), name, NAME_SHRINK)
                    .text_color(gpui::rgb(t.text)),
            )
            .children(slot.map(|slot| {
                header_words(format!("gate-log-slot-{tab_id}"), slot, 1.0)
                    .text_color(gpui::rgb(t.muted))
            }))
            .children(status_chip(tab_id, status, self.wall_now(), &t))
            .child(header_path(log.clone(), &t))
            .children(
                self.header_host(followed, &t)
                    .map(|host| host.ml(px(PART_GAP))),
            );
        let row = Self::follow_header_row(tab_id, offset, &t)
            .child(words)
            .children(self.find_button(tab_id, cx))
            .children(self.outline_button(tab_id, cx))
            .children(self.follow_button(tab_id, cx))
            .child(gate_header_button(
                tab_id,
                GateHeaderAction::CopyPath,
                log.clone(),
                cx,
            ))
            .children(
                (*host == HostKey::Local)
                    .then(|| gate_header_button(tab_id, GateHeaderAction::OpenDefault, log, cx)),
            );
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(row)
            .children(status_banner(tab_id, status, offset, &t))
            .children(self.gate_log_find_bar(tab_id, cx))
    }
}
