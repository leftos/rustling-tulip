//! The rows a chat pane or a followed transcript draws: what they are drawn
//! with, the scrolling column that holds them, and each display row's element.

use std::collections::{BTreeSet, HashMap};

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, ScrollHandle, SharedString, div, prelude::*,
    px,
};
use protocol::{ChatEntry, ToolOutcome};

use super::tool_rows::{
    agent_row, answer_row, final_reply_box, muted_line, system_pill, thinking_label, tool_card,
    turn_label, user_row,
};
use super::{
    BODY_PAD_X, BODY_PAD_Y, ROW_GAP, SMALL_TEXT_SIZE, SessionChat, TOGGLE_TO_CHAT_TIP,
    TOGGLE_TO_SUMMARY_TIP, TOGGLE_TO_TERMINAL_TIP,
};
use crate::answer_docs::AnswerDocs;
use crate::chat::{self, ChatLog, ChatMode, DisplayRow, PaneView, RunItem, RunSummary, ScriptRow};
use crate::chat_full_result::FullResults;
use crate::chat_tail::ChatTails;
use crate::driver_id::DriverId as _;
use crate::fonts::ui_px_at;
use crate::scrollbar::Scrollbar;
use crate::text_select::SelectDraw;
use crate::tool_links::ToolLinks;
use crate::ui_theme::{UiTheme, theme};
use crate::viewer_md_view::LinkRoute;
use crate::{RootView, UI_TEXT_SIZE};

/// What every row of one chat pane is drawn with.
pub(crate) struct RowLook<'a> {
    pub(crate) pane_id: &'a str,
    /// Whose rows the look draws.
    pub(crate) owner: RowOwner<'a>,
    pub(crate) mono: SharedString,
    pub(crate) mono_family: Option<&'a str>,
    pub(crate) mono_size: f32,
    /// The whole pixels added to the UI text sizes.
    pub(crate) text_offset: i8,
    pub(crate) theme: UiTheme,
    /// Whether the session's host follows files, so its tool cards offer
    /// Tail buttons.
    pub(crate) can_tail: bool,
    /// Whether the pane draws its session's own chat, the only place a cut
    /// tool card's Show all asks the session's host; a summary pane draws
    /// the session's rows without it.
    pub(crate) session_chat: bool,
    /// Whether the session's host answers for a tool result's whole text, so
    /// its cut tool cards offer Show all.
    pub(crate) can_show_all: bool,
    /// The open Tail boxes, and each one's scroll.
    pub(crate) tails: &'a ChatTails,
    /// The whole tool results fetched so far, by session and tool id.
    pub(crate) full_results: &'a FullResults,
    pub(crate) tail_scrolls: &'a HashMap<(String, String), ScrollHandle>,
    /// How the chat pane draws tool calls.
    pub(crate) mode: ChatMode,
    /// The widest the chat column draws, centred in a wider pane; `None`
    /// draws it at the pane's full width (a summary pane's look).
    pub(crate) max_width: Option<f32>,
    /// The answers that draw as their turn's final reply, in a box; none in
    /// a summary pane's look.
    pub(crate) finals: BTreeSet<String>,
    /// The fewest calls in a row Compact folds into one row; a shorter run
    /// draws each of its rows.
    pub(crate) min_run: usize,
    /// How the rows' selectable texts are drawn and registered; only the
    /// phone's chat has it.
    pub(crate) select: Option<&'a SelectDraw>,
    /// The links an answer follows: web, stretch and file links on the
    /// desktop, web and stretch links on the phone.
    pub(crate) link_route: LinkRoute,
    /// The links already found in the tool cards' texts.
    pub(crate) tool_links: &'a ToolLinks,
}

/// Whose rows a look draws: a session's chat, or the transcript a follow
/// pane holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowOwner<'a> {
    /// Session `0`'s chat.
    Session(&'a str),
    /// The transcript follow pane `0` holds.
    Transcript(&'a str),
}

impl<'a> RowOwner<'a> {
    /// The session whose chat the rows are; `None` for a transcript's.
    pub(crate) fn session(self) -> Option<&'a str> {
        match self {
            Self::Session(session_id) => Some(session_id),
            Self::Transcript(_) => None,
        }
    }

    /// This owner kept past the frame, as a click handler holds it.
    pub(crate) fn key(self) -> RowOwnerKey {
        match self {
            Self::Session(session_id) => RowOwnerKey::Session(session_id.to_owned()),
            Self::Transcript(pane_id) => RowOwnerKey::Transcript(pane_id.to_owned()),
        }
    }
}

/// A row owner kept past the frame, as a click handler holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowOwnerKey {
    /// Session `0`'s chat.
    Session(String),
    /// The transcript follow pane `0` holds.
    Transcript(String),
}

/// The rows a look draws and their answers' parsed documents, borrowed from
/// a session's chat or a followed transcript.
#[derive(Clone, Copy)]
pub(crate) struct ChatRows<'a> {
    pub(crate) log: &'a ChatLog,
    pub(crate) docs: &'a AnswerDocs,
}

impl SessionChat {
    /// The chat's rows and their answers' documents, as the row functions
    /// draw them.
    pub(crate) fn rows(&self) -> ChatRows<'_> {
        ChatRows {
            log: &self.log,
            docs: &self.docs,
        }
    }
}

/// The parts of a tool call a card draws.
pub(super) struct ToolRow<'a> {
    pub(super) id: &'a str,
    pub(super) name: &'a str,
    pub(super) summary: &'a str,
    pub(super) input: &'a str,
    pub(super) result: Option<&'a ToolOutcome>,
    /// The files it offers a Tail of; none where its card draws no Tail.
    pub(super) tail_paths: &'a [String],
}

/// A loaded chat's rows in a column (tagged `chat-column-<pane>`) at most
/// the look's width cap wide and centred in a wider pane, that follows the
/// bottom until scrolled up, with its scrollbar at the pane's edge.
pub(super) fn chat_column(
    look: &RowLook<'_>,
    rows: ChatRows<'_>,
    scroll: Option<&Scrollbar>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let drawn_rows = chat_row_elements(look, rows, cx);
    let name = format!("chat-column-{}", look.pane_id);
    let column_rows = div()
        .driver_id(|| name)
        .w_full()
        .when_some(look.max_width, |rows, cap| rows.max_w(px(cap)))
        .mx_auto()
        .px(px(BODY_PAD_X))
        .py(px(BODY_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .children(drawn_rows);
    let column = div()
        .id(ElementId::Name(SharedString::from(format!(
            "chat-scroll-{}",
            look.pane_id
        ))))
        .size_full()
        .overflow_y_scroll()
        .text_size(ui_px_at(look.text_offset, UI_TEXT_SIZE))
        .text_color(gpui::rgb(look.theme.text))
        .child(column_rows);
    let column = match scroll {
        Some(scroll) => {
            follow_bottom(scroll.handle());
            column.track_scroll(scroll.handle())
        }
        None => column,
    };
    div()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(column)
        .children(scroll.map(Scrollbar::overlay))
        .into_any_element()
}

/// Every row of `rows` as `look` draws it, in order: the hidden-entries row
/// first when entries were dropped, then each row as the look's mode folds
/// them.
pub(crate) fn chat_row_elements(
    look: &RowLook<'_>,
    rows: ChatRows<'_>,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let mut drawn_rows: Vec<AnyElement> = Vec::with_capacity(rows.log.len() + 1);
    if rows.log.hidden() > 0 {
        drawn_rows.push(hidden_row(look, rows.log.hidden()));
    }
    for row in chat::display_rows_folding(rows.log.entries(), look.mode, look.min_run) {
        let drawn = match row {
            DisplayRow::Single(entry) => chat_row(look, rows, entry, CHAT_ROW, cx),
            DisplayRow::Script(script) => script_row(look, rows, &script, cx),
            DisplayRow::Run { entries, summary } => run_row(look, rows, &entries, &summary, cx),
        };
        drawn_rows.push(drawn);
    }
    drawn_rows
}

/// Keeps a chat at its bottom while it was there at its last layout, so new
/// rows scroll into view; a chat scrolled up stays where it is.
pub(crate) fn follow_bottom(handle: &ScrollHandle) {
    let viewport = handle.bounds().size.height / px(1.0);
    let laid_out = (viewport > 0.0).then(|| {
        (
            -handle.offset().y / px(1.0),
            handle.max_offset().y / px(1.0),
        )
    });
    if chat::follows_bottom(laid_out) {
        handle.scroll_to_bottom();
    }
}

/// How far inside the phone chat's top or bottom edge, in pixels, a
/// selection drag's finger scrolls the chat.
const EDGE_BAND: f32 = 48.0;
/// The edge scroll's top speed, in pixels a second, with the finger at the
/// edge or past it.
const EDGE_SPEED: f32 = 600.0;

/// How far, in pixels, the phone chat scrolls over `dt` seconds while a
/// selection drag's finger is at window height `y` over a scroll area from
/// `top` to `bottom`: nothing more than [`EDGE_BAND`] inside both edges;
/// inside a band, [`EDGE_SPEED`] scaled by how deep in the band the finger
/// is (all of it at the edge and past it), negative toward earlier rows
/// near the top and positive toward later rows near the bottom.
pub(crate) fn edge_step(y: f32, top: f32, bottom: f32, dt: f32) -> f32 {
    let into_top = (EDGE_BAND - (y - top)).clamp(0.0, EDGE_BAND);
    let into_bottom = (EDGE_BAND - (bottom - y)).clamp(0.0, EDGE_BAND);
    (into_bottom - into_top) * EDGE_SPEED / EDGE_BAND * dt
}

/// The least step up, in pixels, from a chat at its bottom: one more than
/// the slack within which [`chat::follows_bottom`] keeps a chat at its
/// bottom, so the next layout does not snap the chat back.
const LEAVE_BOTTOM: f32 = 2.0;

/// The edge scroll's `step` from a chat scrolled `scrolled` of its
/// `max_scroll` pixels: a step up from a chat at its bottom is at least
/// [`LEAVE_BOTTOM`]; any other step stands.
pub(super) fn leave_bottom(step: f32, scrolled: f32, max_scroll: f32) -> f32 {
    if step < 0.0 && chat::follows_bottom(Some((scrolled, max_scroll))) {
        step.min(-LEAVE_BOTTOM)
    } else {
        step
    }
}

/// The label and tooltip of a pane header's segment for `view`.
pub(crate) fn view_segment(view: PaneView) -> (&'static str, &'static str) {
    match view {
        PaneView::Terminal => ("Terminal", TOGGLE_TO_TERMINAL_TIP),
        PaneView::Chat => ("Chat", TOGGLE_TO_CHAT_TIP),
        PaneView::Summary => ("Summary", TOGGLE_TO_SUMMARY_TIP),
    }
}

/// The selector prefix of a chat pane's rows.
const CHAT_ROW: &str = "chat-row";

/// The chat pane header's Compact toggle's tooltip.
pub(crate) const COMPACT_TIP: &str =
    "Fold runs of read, search and run calls and Code Mode scripts into one line";

/// The chat pane header's Compact toggle, `base` being the header control it
/// is drawn on (tagged `chat-compact-<pane>`, no hover look of its own):
/// drawn on (accent fill, on-accent text) while Compact is the mode, and
/// still on under the pointer; off, it hovers as the header's buttons do. A
/// click switches the mode and saves it.
pub(crate) fn compact_toggle(
    base: gpui::Stateful<Div>,
    mode: ChatMode,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let on = mode == ChatMode::Compact;
    base.w_auto()
        .px(px(8.0))
        .when(on, |toggle| {
            toggle
                .bg(gpui::rgb(t.accent))
                .text_color(gpui::rgb(t.on_accent))
        })
        .hover(move |style| {
            if on {
                style
                    .bg(gpui::rgb(t.accent))
                    .text_color(gpui::rgb(t.on_accent))
            } else {
                style.bg(gpui::rgb(t.hover)).text_color(gpui::rgb(t.text))
            }
        })
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.toggle_chat_mode(cx);
        }))
        .into_any_element()
}

/// A script's cards under its line: open, the script call's card, then each
/// inner call's card, in order; closed, only the cards of its inner calls
/// that tail files (`ScriptRow::shown_inner`).
fn script_cards(
    look: &RowLook<'_>,
    rows: ChatRows<'_>,
    script: &ScriptRow<'_>,
    open: bool,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    open.then_some(script.call)
        .into_iter()
        .chain(script.shown_inner(open))
        .map(|entry| chat_row(look, rows, entry, CHAT_ROW, cx))
        .collect()
}

/// A Code Mode script as one line (tagged `chat-script-<pane>-<id>`), a
/// failed script's error text under it, and its cards (`script_cards`, all
/// of them while the script call's card is open) under those, all in a
/// column tagged `chat-script-row-<pane>-<id>`. A click on the line opens
/// or closes it.
fn script_row(
    look: &RowLook<'_>,
    rows: ChatRows<'_>,
    script: &ScriptRow<'_>,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let Some(id) = chat::entry_id(script.call) else {
        return div().into_any_element();
    };
    let mut line = chat::script_line(script);
    let error = line.error.take().map(|text| script_error(look, id, text));
    let cards = script_cards(look, rows, script, rows.log.is_expanded(id), cx);
    let name = format!("chat-script-row-{}-{id}", look.pane_id);
    div()
        .driver_id(|| name)
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .child(script_line_row(look, id, line, cx))
        .children(error)
        .children(cards)
        .into_any_element()
}

/// A script's line: the λ mark, its state mark (tagged
/// `chat-script-<running|done|failed>-<pane>-<id>`), its description, its
/// number and time (tagged `chat-script-meta-<pane>-<id>`) and its chips,
/// wrapping onto further lines (the meta and each chip whole) when the row
/// is too narrow; a click toggles the script call's card open.
fn script_line_row(
    look: &RowLook<'_>,
    id: &str,
    line: chat::ScriptLine,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = &look.theme;
    let pane = look.pane_id;
    let hover_text = t.text;
    let (state, mark, color) = match line.state {
        chat::ScriptState::Running => ("running", "\u{2026}", t.working),
        chat::ScriptState::Done => ("done", "\u{2713}", t.waiting),
        chat::ScriptState::Failed => ("failed", "\u{2715}", t.danger),
    };
    let name = format!("chat-script-{pane}-{id}");
    let mark_name = format!("chat-script-{state}-{pane}-{id}");
    let meta = line.meta.map(|text| {
        let meta_name = format!("chat-script-meta-{pane}-{id}");
        div().driver_id(|| meta_name).flex_none().child(text)
    });
    let chips: Vec<Div> = line
        .chips
        .into_iter()
        .enumerate()
        .map(|(n, chip)| script_chip(look, id, n, chip))
        .collect();
    let (owner, call_id) = (look.owner.key(), id.to_owned());
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(8.0))
        .gap_y(px(2.0))
        .text_color(gpui::rgb(t.muted))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(hover_text)))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.row_card_clicked(&owner, &call_id, event, cx);
        }))
        .child(
            div()
                .flex_none()
                .text_color(gpui::rgb(t.lilac))
                .child("\u{3bb}"),
        )
        .child(
            div()
                .driver_id(|| mark_name)
                .flex_none()
                .text_color(gpui::rgb(color))
                .child(mark),
        )
        .child(
            div()
                .min_w(px(0.0))
                .text_color(gpui::rgb(t.text))
                .child(line.description),
        )
        .children(meta)
        .children(chips)
        .into_any_element()
}

/// Chip `n` of a script's line (tagged `chat-script-chip-<pane>-<id>-<n>`):
/// its count on the chip background, in danger when its calls failed.
fn script_chip(look: &RowLook<'_>, id: &str, n: usize, chip: chat::ScriptChip) -> Div {
    let t = &look.theme;
    let name = format!("chat-script-chip-{}-{id}-{n}", look.pane_id);
    div()
        .driver_id(|| name)
        .flex_none()
        .px(px(6.0))
        .rounded(px(4.0))
        .bg(gpui::rgb(t.chip))
        .when(chip.failed, |chip_box| {
            chip_box.text_color(gpui::rgb(t.danger))
        })
        .child(chip.text)
}

/// A failed script's error text under its line (tagged
/// `chat-script-error-<pane>-<id>`), indented and wrapping, in danger.
fn script_error(look: &RowLook<'_>, id: &str, text: String) -> Div {
    let name = format!("chat-script-error-{}-{id}", look.pane_id);
    div()
        .driver_id(|| name)
        .pl(px(16.0))
        .min_w(px(0.0))
        .text_color(gpui::rgb(look.theme.danger))
        .child(text)
}

/// A Compact run of read, search, run and script calls: one line tagged
/// `chat-run-<pane>-<first id>` saying what they did, with the running mark
/// (tagged `chat-run-running-<pane>-<first id>`) while one runs, and each of
/// its scripts' lines under it; a click opens it to the calls' cards as
/// Comfortable draws them (scripts as their lines), under the line.
fn run_row(
    look: &RowLook<'_>,
    rows: ChatRows<'_>,
    entries: &[RunItem<'_>],
    summary: &RunSummary,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let Some(first) = entries.first().and_then(RunItem::id) else {
        return div().into_any_element();
    };
    let t = &look.theme;
    let hover_text = t.text;
    let open = rows.log.is_run_open(first);
    let name = format!("chat-run-{}-{first}", look.pane_id);
    let running = summary.running.then(|| {
        let mark = format!("chat-run-running-{}-{first}", look.pane_id);
        div()
            .driver_id(|| mark)
            .flex_none()
            .text_color(gpui::rgb(t.working))
            .child("running")
    });
    let (owner, id) = (look.owner.key(), first.to_owned());
    let line = div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_color(gpui::rgb(t.muted))
        .cursor_pointer()
        .hover(move |style| style.text_color(gpui::rgb(hover_text)))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.row_run_clicked(&owner, &id, event, cx);
        }))
        .child(
            div()
                .flex_none()
                .child(if open { "\u{25be}" } else { "\u{25b8}" }),
        )
        .child(div().flex_1().min_w(px(0.0)).child(summary.text()))
        .children(running);
    // Closed, the run draws only its scripts' lines under its own; open,
    // every item in place.
    let mut cards: Vec<AnyElement> = Vec::new();
    for item in entries {
        match item {
            RunItem::Entry(entry) if open => cards.push(chat_row(look, rows, entry, CHAT_ROW, cx)),
            RunItem::Entry(_) => {}
            RunItem::Script(script) => cards.push(script_row(look, rows, script, cx)),
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .child(line)
        .children(cards)
        .into_any_element()
}

/// One muted line centred in the chat pane.
pub(crate) fn chat_note(offset: i8, text: impl Into<SharedString>, t: &UiTheme) -> Div {
    div()
        .flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .text_size(ui_px_at(offset, UI_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .child(text.into())
}

/// One row of the chat, tagged `<prefix>-<pane>-<id>`: `chat-row` in a
/// chat pane, `summary-row` in a summary pane.
pub(crate) fn chat_row(
    look: &RowLook<'_>,
    rows: ChatRows<'_>,
    entry: &ChatEntry,
    prefix: &str,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let Some(id) = chat::entry_id(entry) else {
        return div().into_any_element();
    };
    let muted = |text: String| muted_line(look.text_offset, text, &look.theme);
    let row = match entry {
        ChatEntry::User { text, pending, .. } => user_row(look, id, text, *pending),
        ChatEntry::Answer { text, live, .. } => {
            let writing = *live && rows.log.is_being_written(id);
            let answer = answer_row(look, id, text, writing, rows.docs.get(id));
            if look.finals.contains(id) {
                final_reply_box(look, id, answer)
            } else {
                answer
            }
        }
        ChatEntry::Thinking { secs, .. } => muted(thinking_label(*secs)),
        ChatEntry::Tool {
            name,
            summary,
            input,
            result,
            tail_paths,
            ..
        } => {
            let tool = ToolRow {
                id,
                name,
                summary,
                input,
                result: result.as_ref(),
                tail_paths: if prefix == CHAT_ROW { tail_paths } else { &[] },
            };
            tool_card(look, &tool, rows.log.is_expanded(id), cx)
        }
        ChatEntry::System { text, .. } => system_pill(look, text),
        ChatEntry::Agent { from, text, .. } => agent_row(look, id, from, text),
        ChatEntry::Receipt {
            question, answer, ..
        } => receipt_row(look, id, &format!("{question} \u{2014} {answer}")),
        ChatEntry::TurnEnd { duration_ms, .. } => muted(turn_label(*duration_ms)),
        ChatEntry::Unknown => div(),
    };
    let name = format!("{prefix}-{}-{id}", look.pane_id);
    div()
        .driver_id(|| name)
        .flex()
        .flex_col()
        .child(row)
        .into_any_element()
}

/// An answered question's receipt, `text`, as a muted line whose paths and
/// web addresses are links the row's route follows.
fn receipt_row(look: &RowLook<'_>, id: &str, text: &str) -> Div {
    let name = format!("chat-receipt-{}-{id}", look.pane_id);
    let line = crate::viewer_md_view::linked_text(
        &name,
        text,
        look.link_route,
        &look.owner.key(),
        &look.theme,
    );
    div()
        .text_size(ui_px_at(look.text_offset, SMALL_TEXT_SIZE))
        .text_color(gpui::rgb(look.theme.muted))
        .child(line)
}

/// The muted first row of a chat whose older rows were left out.
fn hidden_row(look: &RowLook<'_>, hidden: u32) -> AnyElement {
    let noun = if hidden == 1 { "message" } else { "messages" };
    div()
        .flex()
        .justify_center()
        .child(muted_line(
            look.text_offset,
            format!("{hidden} earlier {noun}"),
            &look.theme,
        ))
        .into_any_element()
}
