//! The Needs You panel: a header counting the sessions waiting on the user,
//! then one two-line row each, in the order `needs_you::rows` lists them. A
//! click shows the session; a right-click opens its menu. While the panel
//! shows a wait, a timer repaints it so the waits keep counting, and a list
//! change re-arms that timer so the cycle follows the youngest wait.

use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use gpui::{
    ClickEvent, Context, Div, FontWeight, MouseButton, MouseDownEvent, SharedString, Stateful,
    StyledText, div, prelude::*, px,
};
use protocol::{DaemonMessage, SessionMode, SessionStatus};

use crate::accounts::{self, FleetCard, FleetKind};
use crate::activity_bar::badge_text;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{ui_px, ui_px_at};
use crate::needs_you::{self, NeedsYouRow, Reason};
use crate::sidebar::Activity;
use crate::sidebar_view::{ROW_HEIGHT, ROW_PADDING};
use crate::status_glyph::{Glyph, GlyphSize, glyph, glyph_view, marker_mode};
use crate::ui_theme::{UiTheme, theme};
use crate::{RootView, UI_TEXT_SIZE, tooltip};

const HEADER_HEIGHT: f32 = 26.0;
const TITLE: &str = "NEEDS YOU";
/// The repaint interval while some wait is under a minute, so its seconds
/// count up.
const FAST_REPAINT: Duration = Duration::from_secs(1);
/// The repaint interval once every wait reads in minutes or more.
const SLOW_REPAINT: Duration = Duration::from_secs(30);
/// A wait younger than this reads in seconds.
const SECONDS_SHOWN_BELOW: i64 = 60;

/// One listed session as the panel draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsYouEntry {
    pub session_id: String,
    /// The session ended rather than waiting to be answered.
    pub ended: bool,
    /// The sidebar container it sits in.
    pub container: String,
    pub label: String,
    /// Line two: what the session wants.
    pub detail: String,
    /// How long it has waited, or since it ended; empty when unknown.
    pub waited: String,
}

/// The time slot's text for `since`; empty when the daemon sent no stamp.
fn waited_text(now: DateTime<Utc>, since: Option<DateTime<Utc>>) -> String {
    since.map_or_else(String::new, |since| needs_you::waited(now, since))
}

/// The header's text for `count` listed sessions.
fn header_text(count: usize) -> String {
    format!("{TITLE} · {count}")
}

/// Whether `msg` can change which sessions the panel lists, their order or
/// their waits: the messages the sidebar model folds in.
pub(crate) fn moves_needs_you(msg: &DaemonMessage) -> bool {
    matches!(
        msg,
        DaemonMessage::Repos { .. }
            | DaemonMessage::Workspaces { .. }
            | DaemonMessage::ContainersReordered { .. }
            | DaemonMessage::SessionsReordered { .. }
            | DaemonMessage::Sessions { .. }
            | DaemonMessage::SessionUpdated { .. }
            | DaemonMessage::SessionRemoved { .. }
            | DaemonMessage::Attention { .. }
    )
}

impl RootView {
    /// The rows the panel draws, in list order.
    pub(crate) fn needs_you_list(&self) -> Vec<NeedsYouRow> {
        needs_you::rows(&self.sidebar)
    }

    /// How many sessions the list holds, plus one while every account is
    /// blocked now: the count the rail's badge, the Dashboard tab's and
    /// header's `need you` pills, the footer and the taskbar badge share.
    pub(crate) fn needs_you_count(&self) -> usize {
        crate::dashboard::needs_you_count(self.needs_you_list().len(), self.fleet_blocked_now())
    }

    /// The accounts card for the host the footer's accounts chip shows,
    /// while that host's engine sends a fleet verdict.
    pub(crate) fn fleet_card(&self) -> Option<FleetCard> {
        let host = self.accounts_chip_host()?;
        let verdict = self.accounts.auto(&host)?.fleet_verdict.as_ref();
        accounts::fleet_card(verdict, self.wall_now(), &Local)
    }

    /// Whether every account of that host is blocked now.
    pub(crate) fn fleet_blocked_now(&self) -> bool {
        self.fleet_card()
            .is_some_and(|card| card.kind == FleetKind::BlockedNow)
    }

    /// The accounts card as the Dashboard's band draws it, when it shows.
    #[must_use]
    pub fn dashboard_accounts_card(&self) -> Option<FleetCard> {
        self.fleet_card()
    }

    /// Opens the footer's accounts popover, leaving it open when it is.
    pub(crate) fn open_accounts(&mut self) {
        if !self.accounts_open {
            self.toggle_accounts();
        }
    }

    /// The listed sessions, in list order, as the panel draws them.
    #[must_use]
    pub fn needs_you_rows(&self) -> Vec<NeedsYouEntry> {
        let now = Utc::now();
        self.needs_you_list()
            .into_iter()
            .map(|row| NeedsYouEntry {
                waited: waited_text(now, row.since),
                ended: row.reason == Reason::Ended,
                session_id: row.session_id,
                container: row.container_name,
                label: row.label,
                detail: row.detail,
            })
            .collect()
    }

    /// The Needs You item's badge as drawn, when it shows.
    #[must_use]
    pub fn needs_you_badge(&self) -> Option<String> {
        badge_text(self.needs_you_count())
    }

    /// The panel header's text.
    #[must_use]
    pub fn needs_you_header(&self) -> String {
        header_text(self.needs_you_count())
    }

    /// How many times the panel's timer has repainted it, so the specs can
    /// watch the cycle.
    #[must_use]
    pub fn needs_you_repaints(&self) -> usize {
        self.needs_you_repaints
    }

    /// The panel, `width` wide.
    pub(crate) fn needs_you_view(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let rows = self.needs_you_list();
        let blocked = self
            .fleet_card()
            .filter(|card| card.kind == FleetKind::BlockedNow);
        let count = crate::dashboard::needs_you_count(rows.len(), blocked.is_some());
        let now = Utc::now();
        let body = div()
            .id("needs-you-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll();
        let body = if count == 0 {
            body.child(empty_state(&t))
        } else {
            body.children(rows.iter().map(|row| {
                let mark = self.sidebar.session(&row.session_id).map_or_else(
                    || {
                        glyph(
                            SessionStatus::AwaitingInput,
                            false,
                            SessionMode::Interactive,
                            false,
                            &theme(cx),
                        )
                    },
                    |s| {
                        glyph(
                            s.status,
                            s.background,
                            marker_mode(s.mode, self.sidebar.session_agent_up(s)),
                            self.sidebar.is_unseen(&s.id),
                            &theme(cx),
                        )
                    },
                );
                needs_you_row(row, mark, now, cx)
            }))
            .children(blocked.map(|card| accounts_row(&card, cx)))
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .driver_id(|| "needs-you-panel".to_owned())
            .track_focus(&self.sidebar_focus)
            .bg(gpui::rgb(t.panel_bg))
            .text_size(ui_px(cx, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text))
            .child(header(
                crate::fonts::ui_text_size(cx),
                crate::fonts::ui_weight_shift(cx),
                header_text(count),
                &t,
            ))
            .child(body)
    }

    /// Whether the Needs You panel is the one showing.
    pub(crate) fn needs_you_shown(&self) -> bool {
        self.sidebar.activity() == Activity::NeedsYou && !self.sidebar.is_collapsed()
    }

    /// Starts the panel's repaint timer when the panel shows a wait, and
    /// drops it when the panel is hidden or empty: an empty panel has no wait
    /// to count, and the list change that adds a row re-arms it.
    pub(crate) fn arm_needs_you_repaint(&mut self, cx: &mut Context<Self>) {
        if !self.needs_you_shown() || self.needs_you_count() == 0 {
            self.needs_you_timer = None;
            return;
        }
        let delay = self.needs_you_repaint_delay();
        self.needs_you_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Fails only when the view is gone, and the panel with it.
            this.update(cx, Self::repaint_needs_you).ok();
        }));
    }

    /// The timer fired: repaint the waits and go again while the panel
    /// still shows.
    fn repaint_needs_you(&mut self, cx: &mut Context<Self>) {
        if !self.needs_you_shown() {
            self.needs_you_timer = None;
            return;
        }
        self.needs_you_repaints += 1;
        cx.notify();
        self.arm_needs_you_repaint(cx);
    }

    /// Every second while a wait still reads in seconds, else every 30.
    fn needs_you_repaint_delay(&self) -> Duration {
        let now = Utc::now();
        let fresh = self
            .needs_you_list()
            .iter()
            .filter_map(|row| row.since)
            .any(|since| (now - since).num_seconds() < SECONDS_SHOWN_BELOW);
        if fresh { FAST_REPAINT } else { SLOW_REPAINT }
    }
}

fn header(offset: i8, shift: i8, text: String, t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(ui_px_at(offset, HEADER_HEIGHT))
        .px(px(ROW_PADDING))
        .border_b_1()
        .border_color(gpui::rgb(t.border))
        .text_color(gpui::rgb(t.muted))
        .driver_id(|| "needs-you-header".to_owned())
        .child(
            div()
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .child(text),
        )
}

fn empty_state(t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .px(px(ROW_PADDING))
        .py(px(6.0))
        .text_color(gpui::rgb(t.muted))
        .driver_id(|| "needs-you-empty".to_owned())
        .child("Nothing needs you")
        .child(div().child("Sessions waiting on an answer, a permission or a look show here."))
}

/// A listed session: its status glyph, container, label and wait on line
/// one, what it wants on line two.
fn needs_you_row(
    row: &NeedsYouRow,
    mark: Glyph,
    now: DateTime<Utc>,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let id = row.session_id.clone();
    let host = row.host.clone();
    let menu_id = row.session_id.clone();
    let menu_host = row.host.clone();
    let name = format!("needs-you-row-{}", row.session_id);
    let waited = row.since.map(|since| needs_you::waited(now, since));
    let first = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(ui_px(cx, ROW_HEIGHT))
        .child(glyph_view(
            mark,
            GlyphSize::Leaf,
            &format!("needs-you-glyph-{}", row.session_id),
            &theme(cx),
        ))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .gap(px(4.0))
                .child(
                    div()
                        .flex_none()
                        .text_color(gpui::rgb(row.accent))
                        .child(row.container_name.clone()),
                )
                .child(div().flex_none().text_color(gpui::rgb(t.muted)).child("·"))
                // One line: the label is identity, in a pane the user can widen.
                .child(
                    truncating(&format!("{name}-label"), StyledText::new(row.label.clone()))
                        .debug_selector({
                            let selector = format!("{name}-label");
                            move || selector
                        })
                        .flex_1(),
                ),
        )
        .when_some(waited, |line, waited| {
            line.child(
                div()
                    .flex_none()
                    .text_color(gpui::rgb(t.muted))
                    .child(waited),
            )
        });
    let second = div()
        .relative()
        .min_w(px(0.0))
        .text_color(gpui::rgb(t.muted))
        .debug_selector({
            let selector = format!("{name}-detail");
            move || selector
        })
        .child(StyledText::new(row.detail.clone()));
    div()
        .id(SharedString::from(name.clone()))
        .driver_id(|| name)
        .flex()
        .flex_col()
        .w_full()
        .px(px(ROW_PADDING))
        .pb(px(4.0))
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .tooltip(tooltip(row.detail.clone()))
        .child(first)
        .child(second)
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.open_session_menu(&menu_host, &menu_id, None, event.position, window, cx);
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.select_session_on(&host, &id, window, cx);
        }))
}

/// The row a fleet blocked now adds after the waiting sessions: the card's
/// title in the danger colour, then when the accounts come back. A click
/// opens the footer's accounts popover.
fn accounts_row(card: &FleetCard, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    let detail = if card.lines.is_empty() {
        card.detail.clone()
    } else {
        card.lines.join(" · ")
    };
    div()
        .id("needs-you-accounts")
        .driver_id(|| "needs-you-accounts".to_owned())
        .flex()
        .flex_col()
        .w_full()
        .px(px(ROW_PADDING))
        .pb(px(4.0))
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .child(
            div()
                .flex()
                .items_center()
                .h(ui_px(cx, ROW_HEIGHT))
                .text_color(gpui::rgb(t.danger))
                .child(card.title.clone()),
        )
        .child(
            div()
                .min_w(px(0.0))
                .text_color(gpui::rgb(t.muted))
                .child(detail),
        )
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.open_accounts();
            cx.notify();
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_you_header_counts_rows() {
        assert_eq!(header_text(0), "NEEDS YOU · 0");
        assert_eq!(header_text(3), "NEEDS YOU · 3");
    }
}
