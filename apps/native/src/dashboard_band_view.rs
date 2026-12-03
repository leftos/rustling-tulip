//! The need-you band: the `Need you` column of the sessions waiting on the
//! user, each with its ask block, and the `Accounts` column of the accounts
//! card while the host's engine sends a fleet verdict. It is washed in the
//! asking colour while the need-you count is above zero, and calm only while
//! nothing waits and the accounts last.
//!
//! The column draws above the Dashboard's By repo lanes; the specs can also
//! switch it on over the root view through [`enable_band_probe`]. The
//! column's texts and numbers come from `dashboard`; this file only lays
//! them out.

use std::cell::Cell;

use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, Styled, StyledText,
    div, prelude::*, px,
};

use crate::RootView;
use crate::UI_TEXT_SIZE;
use crate::accounts::{FleetCard, FleetKind};
use crate::buttons::{ButtonSize, Layer, outlined_button};
use crate::dashboard::{self, BandWait, band as model_band, needs_you_count};
use crate::dashboard_rows::{GO_TO_PANE, RowInput};
use crate::dashboard_view::ask_block_element;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::status_glyph::{GlyphSize, glyph_view};
use crate::ui_theme::theme;

/// The column's heading and the ask block's label capitals.
const CAPS_TEXT: f32 = 10.5;

thread_local! {
    /// Whether this thread draws the band; only a spec switches it on.
    static BAND_PROBE: Cell<bool> = const { Cell::new(false) };
}

/// Switches the band's drawing on for this thread, so the UI specs can read
/// and press it while nothing mounts it yet. Nothing else calls this.
pub fn enable_band_probe() {
    BAND_PROBE.with(|probe| probe.set(true));
}

/// Whether the band draws here.
fn band_probe_on() -> bool {
    BAND_PROBE.with(Cell::get)
}

impl RootView {
    /// The band over the root view while a spec has switched the probe on.
    pub(crate) fn dashboard_band_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !band_probe_on() {
            return None;
        }
        Some(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .child(self.dashboard_need_you(cx))
                .into_any_element(),
        )
    }

    /// The band's Need you column over the sessions waiting now, longest
    /// wait first; the By repo lanes draw it above them.
    pub(crate) fn dashboard_need_you(&self, cx: &mut Context<Self>) -> AnyElement {
        let model = dashboard::model(&self.sidebar, &self.dashboard_facts.facts());
        let inputs: Vec<RowInput<'_>> = model
            .waits()
            .iter()
            .filter_map(|row| {
                Some(RowInput {
                    row,
                    session: self.sidebar.session(&row.session_id)?,
                    facts: self.dashboard_facts.facts_for(&row.session_id),
                    agents: self.sidebar.session_label_agents(&row.session_id),
                    unseen: self.sidebar.is_unseen(&row.session_id),
                    prompt: self.chat.held_prompt(&row.session_id),
                    drawer_open: false,
                })
            })
            .collect();
        let waits = model_band(&inputs, &theme(cx), Utc::now());
        let answers = |id: &str| {
            self.sidebar
                .session(id)
                .is_some_and(|session| self.dashboard_answers.is_out_any_host(session))
        };
        let card = self.fleet_card();
        band(&waits.waits, card.as_ref(), &answers, cx).into_any_element()
    }
}

/// The band's state marker: washed while the need-you count, the accounts'
/// one included, is above zero; calm while nothing waits and the accounts
/// last or send no verdict; due otherwise, a later run-dry with no wait.
fn band_state(waits: usize, card: Option<&FleetCard>) -> (bool, &'static str) {
    let kind = card.map(|card| card.kind);
    if needs_you_count(waits, kind == Some(FleetKind::BlockedNow)) > 0 {
        (true, "dashboard-band-washed")
    } else if kind == Some(FleetKind::RunsDry) {
        (false, "dashboard-band-due")
    } else {
        (false, "dashboard-band-calm")
    }
}

/// The band: the `Need you` column, then the `Accounts` column while
/// `card` is some, washed as [`band_state`] says. `answer_out` says
/// whether an answer is already out for a wait, whose buttons then draw
/// disabled.
pub(crate) fn band(
    waits: &[BandWait],
    card: Option<&FleetCard>,
    answer_out: &dyn Fn(&str) -> bool,
    cx: &mut Context<RootView>,
) -> impl IntoElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let (washed, state) = band_state(waits.len(), card);
    let accounts = card.map(|card| accounts_column(card, cx));
    let rows: Vec<AnyElement> = waits
        .iter()
        .map(|wait| wait_row(wait, answer_out, cx))
        .collect();
    div()
        .flex()
        .gap(px(10.0))
        .p(px(10.0))
        .when(washed, |view| view.bg(gpui::rgba(t.ask_wash)))
        .driver_id(|| "dashboard-band".to_owned())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(8.0))
                .min_w(px(0.0))
                .driver_id(move || state.to_owned())
                .child(
                    div()
                        .flex_none()
                        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                        .text_size(crate::fonts::ui_px_at(offset, CAPS_TEXT))
                        .text_color(gpui::rgb(t.text_2))
                        .child("Need you"),
                )
                .children(rows)
                .when(waits.is_empty(), |column| {
                    column.child(
                        div()
                            .flex_none()
                            .text_size(crate::fonts::ui_px(cx, UI_TEXT_SIZE))
                            .text_color(gpui::rgb(t.text_2))
                            .driver_id(|| "dashboard-band-empty".to_owned())
                            .child("No agent is waiting."),
                    )
                }),
        )
        .children(accounts)
}

/// The `Accounts` column: the card's title, in the danger colour while every
/// account is blocked now and the warning one while they run dry later, its
/// when and how-long lines, the forecast line, and `Open accounts`, which
/// opens the footer's accounts popover.
fn accounts_column(card: &FleetCard, cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let tone = match card.kind {
        FleetKind::BlockedNow => t.danger,
        FleetKind::RunsDry => t.warning,
        FleetKind::Lasts => t.text,
    };
    let text = |line: &str| {
        div()
            .flex_none()
            .text_size(crate::fonts::ui_px_at(offset, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text_2))
            .child(line.to_owned())
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(280.0))
        .gap(px(6.0))
        .driver_id(|| "dashboard-band-accounts".to_owned())
        .child(
            div()
                .flex_none()
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .text_size(crate::fonts::ui_px_at(offset, CAPS_TEXT))
                .text_color(gpui::rgb(t.text_2))
                .child("Accounts"),
        )
        .child(
            div()
                .flex_none()
                .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                .text_size(crate::fonts::ui_px_at(offset, UI_TEXT_SIZE))
                .text_color(gpui::rgb(tone))
                .child(card.title.clone()),
        )
        .children(card.lines.iter().map(|line| text(line)))
        .child(text(&card.detail))
        .child(
            outlined_button(
                offset,
                shift,
                "dashboard-band-accounts-open",
                ButtonSize::Compact,
                true,
                Layer::Base,
                &t,
            )
            .text_color(gpui::rgb(t.text_2))
            .child("Open accounts")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.open_accounts();
                cx.notify();
            })),
        )
        .into_any_element()
}

/// One wait's row: its glyph, label, repo, state and age, then the ask block
/// that answers it, or `Go to pane` for a wait that reported no prompt. The
/// ask block's own selectors are the Dashboard rows'.
fn wait_row(
    wait: &BandWait,
    answer_out: &dyn Fn(&str) -> bool,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let id = wait.session_id.clone();
    let selector = format!("dashboard-band-wait={id}");
    let glyph_id = format!("dashboard-band-glyph-{id}");
    let answer = if let Some(ask) = wait.ask.as_ref() {
        ask_block_element(ask, answer_out(&ask.session_id), cx)
    } else {
        go_to_pane_button(&id, cx)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .driver_id(move || selector)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .child(glyph_view(wait.glyph, GlyphSize::Leaf, &glyph_id, &t))
                // One line: the band is a row of columns, so every row's cells line up.
                .child(
                    truncating(
                        &format!("dashboard-band-label-{id}"),
                        StyledText::new(wait.label.clone()),
                    )
                    .flex_1()
                    .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
                    .text_size(crate::fonts::ui_px_at(offset, UI_TEXT_SIZE)),
                )
                .child(
                    truncating(
                        &format!("dashboard-band-repo-{id}"),
                        StyledText::new(wait.repo.clone()),
                    )
                    .flex_1()
                    .text_size(crate::fonts::ui_px_at(offset, UI_TEXT_SIZE))
                    .text_color(gpui::rgb(t.text_2)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::fonts::ui_px_at(offset, UI_TEXT_SIZE))
                        .text_color(gpui::rgb(t.asking))
                        .child(wait.state.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::fonts::ui_px_at(offset, UI_TEXT_SIZE))
                        .text_color(gpui::rgb(t.text_2))
                        .child(wait.age.clone()),
                ),
        )
        .child(answer)
        .into_any_element()
}

/// The band's `Go to pane` button for a wait that reported no prompt: the
/// same label and action as the ask block's own last button.
fn go_to_pane_button(id: &str, cx: &mut Context<RootView>) -> AnyElement {
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let selector = format!("dashboard-band-go={id}");
    let session = id.to_owned();
    outlined_button(
        offset,
        shift,
        &selector,
        ButtonSize::Compact,
        true,
        Layer::Base,
        &t,
    )
    .text_color(gpui::rgb(t.text_2))
    .child(GO_TO_PANE)
    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
        this.select_session(&session, window, cx);
    }))
    .into_any_element()
}
