//! The message, tool and system rows of a chat: user, agent and answer rows,
//! tool cards with their results and Tail boxes, and the status rows' labels.

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, ScrollEvent, SharedString, div, prelude::*,
    px, relative,
};
use protocol::ToolOutcome;

use super::rows::{RowLook, RowOwner, ToolRow};
use super::{
    BUBBLE_MAX_SHARE, BUBBLE_PAD_X, BUBBLE_PAD_Y, BUBBLE_RADIUS, CARD_PAD_X, CARD_PAD_Y,
    CARD_RADIUS, CARD_TEXT_SIZE, CURSOR_HEIGHT, CURSOR_WIDTH, LIVE_PAD, PENDING_OPACITY,
    PILL_PAD_X, PILL_PAD_Y, SMALL_TEXT_SIZE, TAG_TEXT_SIZE, TAIL_LINE_RATIO, TAIL_ROWS,
};
use crate::answer_docs::AnswerDoc;
use crate::buttons::{ButtonSize, Layer, outlined_button, primary_button};
use crate::chat;
use crate::chat_full_result::{self, FullResult};
use crate::chat_select::UnitSource;
use crate::chat_tail::{NO_OUTPUT, Tail, TailShows};
use crate::driver_id::DriverId as _;
use crate::fonts::{self, ui_px_at};
use crate::text_select::select_text;
use crate::tool_links::{self, SourceKind};
use crate::ui_theme::UiTheme;
use crate::viewer_md_view::{Painter, clickable_links, link_highlight, render_row};
use crate::{RootView, UI_TEXT_SIZE, shell_lines};

/// Whether a bubble holding `text` draws in the terminal font: any box
/// drawing or block element character (U+2500 to U+259F) does, since the
/// interface font has none and a fallback draws them small and off the
/// baseline.
pub(super) fn wants_terminal_font(text: &str) -> bool {
    text.chars().any(|c| ('\u{2500}'..='\u{259f}').contains(&c))
}

/// A message the user sent: a bubble on the right, dimmed until the
/// transcript has it.
pub(super) fn user_row(look: &RowLook<'_>, id: &str, text: &str, pending: bool) -> Div {
    div().flex().justify_end().child(
        div()
            .max_w(relative(BUBBLE_MAX_SHARE))
            .px(px(BUBBLE_PAD_X))
            .py(px(BUBBLE_PAD_Y))
            .rounded(px(BUBBLE_RADIUS))
            .bg(gpui::rgb(look.theme.chip))
            .when(wants_terminal_font(text), |bubble| {
                bubble.font_family(look.mono.clone())
            })
            .when(pending, |bubble| bubble.opacity(PENDING_OPACITY))
            .child(select_text(
                look.select,
                id,
                UnitSource::User,
                text.to_owned(),
                Vec::new(),
            )),
    )
}

/// A message another agent sent: the user's bubble on the left, tagged
/// `chat-agent-<id>`, its sender on one muted line above the text, tagged
/// `chat-agent-from-<id>`.
pub(super) fn agent_row(look: &RowLook<'_>, id: &str, from: &str, text: &str) -> Div {
    let bubble = format!("chat-agent-{id}");
    let sender = format!("chat-agent-from-{id}");
    div().flex().justify_start().child(
        div()
            .driver_id(|| bubble)
            .max_w(relative(BUBBLE_MAX_SHARE))
            .px(px(BUBBLE_PAD_X))
            .py(px(BUBBLE_PAD_Y))
            .rounded(px(BUBBLE_RADIUS))
            .bg(gpui::rgb(look.theme.chip))
            .when(wants_terminal_font(text), |bubble| {
                bubble.font_family(look.mono.clone())
            })
            .child(
                div()
                    .driver_id(|| sender)
                    .text_size(ui_px_at(look.text_offset, UI_TEXT_SIZE))
                    .text_color(gpui::rgb(look.theme.muted))
                    .child(from.to_owned()),
            )
            .child(select_text(
                look.select,
                id,
                UnitSource::Agent,
                text.to_owned(),
                Vec::new(),
            )),
    )
}

/// An answer as Markdown; one still `live`, being written, carries a blue
/// left border, a cursor and a "writing" tag, tagged `chat-live-<pane>-<id>`.
pub(super) fn answer_row(
    look: &RowLook<'_>,
    id: &str,
    text: &str,
    live: bool,
    doc: Option<&AnswerDoc>,
) -> Div {
    let body = match doc {
        Some(AnswerDoc { doc, .. }) => {
            let painter = Painter::new(
                look.text_offset,
                format!("chat-{id}"),
                look.link_route,
                (look.mono_family, look.mono_size),
                &look.theme,
            )
            .for_answer(look.owner.key(), id)
            .selectable(id, look.select);
            div()
                .flex()
                .flex_col()
                .children((0..doc.row_count()).map(|ix| render_row(doc, &painter, ix, 0.0, 0.0)))
        }
        None => div().child(select_text(
            look.select,
            id,
            UnitSource::AnswerPlain,
            text.to_owned(),
            Vec::new(),
        )),
    };
    if !live {
        return body;
    }
    let name = format!("chat-live-{}-{id}", look.pane_id);
    let t = &look.theme;
    let cursor = div()
        .w(px(CURSOR_WIDTH))
        .h(ui_px_at(look.text_offset, CURSOR_HEIGHT))
        .bg(gpui::rgb(t.working));
    let tag = div()
        .text_size(ui_px_at(look.text_offset, TAG_TEXT_SIZE))
        .text_color(gpui::rgb(t.faint))
        .child(writing_tag(text.lines().count()));
    div()
        .driver_id(|| name)
        .flex()
        .flex_col()
        .border_l_2()
        .border_color(gpui::rgb(t.working))
        .pl(px(LIVE_PAD))
        .child(body)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(cursor)
                .child(tag),
        )
}

/// A turn's final reply, `answer`, in a box tagged `chat-final-<pane>-<id>`:
/// the theme's strong line for its border, no fill of its own (inline code
/// keeps its `chip` background), rounded as the tool cards are.
pub(super) fn final_reply_box(look: &RowLook<'_>, id: &str, answer: Div) -> Div {
    let name = format!("chat-final-{}-{id}", look.pane_id);
    div()
        .driver_id(|| name)
        .flex()
        .flex_col()
        .px(px(BUBBLE_PAD_X))
        .py(px(BUBBLE_PAD_Y))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(gpui::rgb(look.theme.line_strong))
        .child(answer)
}

/// A tool call's card: its name, one-line summary and status mark (tagged
/// `chat-tool-<running|done|error>-<pane>-<id>`); a click opens it to a
/// shell tool's whole command, one statement per line, then its input and
/// result. On a host that follows files it offers a Tail button per file
/// the call names, and draws each file's open Tail box under it.
pub(super) fn tool_card(
    look: &RowLook<'_>,
    tool: &ToolRow<'_>,
    open: bool,
    cx: &mut Context<RootView>,
) -> Div {
    let t = &look.theme;
    let (owner, id) = (look.owner.key(), tool.id.to_owned());
    let click = cx.listener(move |this, event: &ClickEvent, _, cx| {
        this.row_card_clicked(&owner, &id, event, cx);
    });
    // A transcript's card takes the click on its header line alone, so a
    // click in its open body selects rather than closing it.
    let (header_click, card_click) = if matches!(look.owner, RowOwner::Transcript(_)) {
        (Some(click), None)
    } else {
        (None, Some(click))
    };
    let header_name = format!("chat-tool-header-{}-{}", look.pane_id, tool.id);
    let header = tool_header(look, tool)
        .id(ElementId::Name(SharedString::from(header_name.clone())))
        .driver_id(|| header_name)
        .when_some(header_click, |header, click| {
            header.cursor_pointer().on_click(click)
        });
    let card_id = format!("chat-card-{}-{}", look.pane_id, tool.id);
    let card = div()
        .id(ElementId::Name(SharedString::from(card_id)))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .px(px(CARD_PAD_X))
        .py(px(CARD_PAD_Y))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(gpui::rgb(t.line_strong))
        .font_family(look.mono.clone())
        .font_weight(crate::fonts::mono_weight())
        .text_size(ui_px_at(look.text_offset, CARD_TEXT_SIZE))
        .text_color(gpui::rgb(t.text_2))
        .when_some(card_click, |card, click| {
            card.cursor_pointer().on_click(click)
        })
        .child(header)
        .when_some(
            look.owner
                .session()
                .filter(|_| look.can_tail && !tool.tail_paths.is_empty()),
            |card, session| card.child(tail_buttons(look, session, tool, cx)),
        )
        .when(open, |card| {
            let statements = shell_lines::tool_statements(tool.name, tool.summary, tool.input);
            let folder = tool_links::cd_folder(tool.name, tool.summary, tool.input);
            card.when(!statements.is_empty(), |card| {
                card.child(command_lines(look, tool.id, statements, folder.as_deref()))
            })
            .child(tool_detail(
                look,
                "Input",
                tool.input,
                (tool.id, CardText::INPUT),
            ))
            .when_some(drawn_outcome(tool.result), |card, outcome| {
                let written = CardText::result(folder.as_deref());
                let label = if outcome.is_error { "Error" } else { "Result" };
                let full = look
                    .owner
                    .session()
                    .and_then(|session| look.full_results.get(session, tool.id));
                let text = drawn_tool_result(full, outcome);
                let selector = format!("chat-tool-result-section-{}", tool.id);
                card.child(
                    tool_detail(look, label, text, (tool.id, written)).debug_selector(|| selector),
                )
                .children(show_all_control(look, tool, outcome, cx))
            })
        });
    let boxes: Vec<AnyElement> = tool
        .tail_paths
        .iter()
        .enumerate()
        .filter_map(|(index, path)| {
            let session = look.owner.session()?;
            let tail = look.tails.get(session, path)?;
            let card = tail.card()?;
            (card.tool_id == tool.id && card.index == index).then(|| {
                tail_box(
                    look,
                    &TailPlace {
                        session,
                        tool: tool.id,
                        index,
                        path,
                    },
                    tail,
                    cx,
                )
            })
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(card)
        .children(boxes)
}

/// The outcome a tool card draws a Result or Error section for (tagged
/// `chat-tool-result-section-<id>`): none for a result with no text, unless
/// it is an error.
fn drawn_outcome(result: Option<&ToolOutcome>) -> Option<&ToolOutcome> {
    result.filter(|outcome| outcome.is_error || !outcome.text.is_empty())
}

/// What a cut tool result's card says when the transcript holds no whole
/// text for it.
const MISSING_RESULT: &str = "The rest is not in the transcript";

/// The text a tool card draws for `outcome`'s result: `full`'s whole text
/// once it arrived, else the entry's own, cut.
pub(super) fn drawn_tool_result<'a>(
    full: Option<&'a FullResult>,
    outcome: &'a ToolOutcome,
) -> &'a str {
    match full {
        Some(FullResult::Ready { text }) => text,
        _ => &outcome.text,
    }
}

/// The Show all a cut tool result offers on a host that answers for whole
/// results: a press asks for the rest, the button reading "Loading…" while
/// the answer is awaited, and a result the transcript does not hold says
/// [`MISSING_RESULT`] instead. A result whose whole text is here offers
/// nothing more.
fn show_all_control(
    look: &RowLook<'_>,
    tool: &ToolRow<'_>,
    outcome: &ToolOutcome,
    cx: &mut Context<RootView>,
) -> Option<AnyElement> {
    if !look.session_chat || !look.can_show_all || !chat_full_result::is_cut(&outcome.text) {
        return None;
    }
    let session = look.owner.session()?;
    match look.full_results.get(session, tool.id) {
        Some(FullResult::Ready { .. }) => None,
        Some(FullResult::Missing) => Some(missing_result_line(look, tool.id)),
        Some(FullResult::Pending { .. }) => {
            Some(show_all_button(look, session, tool.id, false, cx))
        }
        None => Some(show_all_button(look, session, tool.id, true, cx)),
    }
}

/// A tool card's Show all button, tagged `chat-show-all-<id>`: a press asks
/// the session's host for the whole result without opening or closing the
/// card; `enabled` false draws it loading and takes no press.
fn show_all_button(
    look: &RowLook<'_>,
    session_id: &str,
    tool_id: &str,
    enabled: bool,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let shift = fonts::ui_weight_shift(cx);
    let selector = format!("chat-show-all-{tool_id}");
    let (session_id, tool_id) = (session_id.to_owned(), tool_id.to_owned());
    let button = outlined_button(
        look.text_offset,
        shift,
        &selector,
        ButtonSize::Compact,
        enabled,
        Layer::Base,
        &look.theme,
    )
    .self_start()
    .child(if enabled { "Show all" } else { "Loading…" });
    let button = if enabled {
        button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.show_full_tool_result(&session_id, &tool_id, cx);
        }))
    } else {
        button
    };
    button.into_any_element()
}

/// The muted line a cut tool result's card draws instead of Show all when
/// the transcript holds no whole text (tagged `chat-show-all-missing-<id>`).
fn missing_result_line(look: &RowLook<'_>, tool_id: &str) -> AnyElement {
    let id = format!("chat-show-all-missing-{tool_id}");
    div()
        .driver_id(move || id.clone())
        .text_color(gpui::rgb(look.theme.muted))
        .child(MISSING_RESULT)
        .into_any_element()
}

/// A tool card's header line: the tool's name, its one-liner and its status
/// mark (tagged `chat-tool-<running|done|error>-<pane>-<id>`).
fn tool_header(look: &RowLook<'_>, tool: &ToolRow<'_>) -> Div {
    let t = &look.theme;
    let (state, mark, color) = match tool.result {
        None => ("running", "running", t.working),
        Some(outcome) if outcome.is_error => ("error", "failed", t.danger),
        Some(_) => ("done", "done", t.waiting),
    };
    let mark_name = format!("chat-tool-{state}-{}-{}", look.pane_id, tool.id);
    let one_liner = chat::tool_one_liner(tool.summary, tool.name);
    let summary_slot = div()
        .flex_1()
        .min_w(px(0.0))
        .when(!one_liner.is_empty(), |slot| {
            slot.child(select_text(
                look.select,
                tool.id,
                UnitSource::ToolSummary,
                one_liner,
                Vec::new(),
            ))
        });
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_none()
                .text_color(gpui::rgb(t.text))
                .child(tool.name.to_owned()),
        )
        .child(summary_slot)
        .child(
            div()
                .driver_id(|| mark_name)
                .flex_none()
                .text_color(gpui::rgb(color))
                .child(mark),
        )
}

/// The last component of `path`, which a Tail button names.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

/// A tool card's Tail buttons, one per file it names (each tagged
/// `chat-tail-<id>-<n>`), each drawn selected while its box is open; a press
/// opens or closes the box without opening the card.
fn tail_buttons(
    look: &RowLook<'_>,
    session_id: &str,
    tool: &ToolRow<'_>,
    cx: &mut Context<RootView>,
) -> Div {
    let shift = fonts::ui_weight_shift(cx);
    let buttons: Vec<AnyElement> = tool
        .tail_paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let selector = format!("chat-tail-{}-{index}", tool.id);
            let open = look.tails.is_open(session_id, path);
            let draw = if open {
                primary_button
            } else {
                outlined_button
            };
            let (session_id, tool_id, path) =
                (session_id.to_owned(), tool.id.to_owned(), path.clone());
            draw(
                look.text_offset,
                shift,
                &selector,
                ButtonSize::Compact,
                true,
                Layer::Base,
                &look.theme,
            )
            .child(format!("Tail {}", file_name(&path)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_chat_tail(&session_id, &tool_id, index, &path, cx);
            }))
            .into_any_element()
        })
        .collect();
    div().flex().flex_wrap().gap(px(6.0)).children(buttons)
}

/// Where a Tail box sits: under tool call `tool`'s card, for the `index`th
/// file it names, `path`.
struct TailPlace<'a> {
    /// The session whose chat the card is in.
    session: &'a str,
    tool: &'a str,
    index: usize,
    path: &'a str,
}

/// An open Tail box (tagged `chat-tail-box-<id>-<n>`): the file's lines in
/// the terminal font at the chat's text size, twelve lines tall and
/// scrolling, following its bottom until scrolled up; "No output yet"
/// before any data, or the daemon's refusal in the error colour.
fn tail_box(
    look: &RowLook<'_>,
    place: &TailPlace<'_>,
    tail: &Tail,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = &look.theme;
    let size = ui_px_at(look.text_offset, UI_TEXT_SIZE);
    let line = (size / px(1.0) * TAIL_LINE_RATIO).round();
    let lines: Vec<Div> = match tail.shows() {
        TailShows::Nothing => vec![div().text_color(gpui::rgb(t.muted)).child(NO_OUTPUT)],
        TailShows::Error(message) => {
            vec![
                div()
                    .text_color(gpui::rgb(t.danger))
                    .child(message.to_owned()),
            ]
        }
        TailShows::Lines(lines) => lines
            .into_iter()
            .map(|text| div().child(text.to_owned()))
            .collect(),
    };
    let name = format!("chat-tail-box-{}-{}", place.tool, place.index);
    let column = div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .debug_selector(|| name)
        .h(px(line * TAIL_ROWS + 2.0 * CARD_PAD_Y + 2.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .px(px(CARD_PAD_X))
        .py(px(CARD_PAD_Y))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(gpui::rgb(t.line_strong))
        .bg(gpui::rgb(t.sunken))
        .font_family(look.mono.clone())
        .font_weight(crate::fonts::mono_weight())
        .text_size(size)
        .line_height(px(line))
        .text_color(gpui::rgb(t.text_2))
        .children(lines);
    let key = (place.session.to_owned(), place.path.to_owned());
    let Some(handle) = look.tail_scrolls.get(&key).cloned() else {
        return column.into_any_element();
    };
    if tail.following() {
        handle.scroll_to_bottom();
    }
    column
        .track_scroll(&handle)
        .on_scroll(cx.listener(move |_, _: &ScrollEvent, _, cx| {
            // The box has scrolled by now; the chat around it stays put.
            cx.stop_propagation();
            let (key, handle) = (key.clone(), handle.clone());
            // Read once the wheel has moved the box.
            let root = cx.weak_entity();
            cx.defer(move |cx| {
                let scrolled = -handle.offset().y / px(1.0);
                let max_scroll = handle.max_offset().y / px(1.0);
                let read = root.update(cx, |this, cx| {
                    this.chat
                        .tails
                        .on_scrolled(&key.0, &key.1, scrolled, max_scroll);
                    cx.notify();
                });
                if let Err(err) = read {
                    tracing::debug!("a chat scroll's root view has gone: {err:#}");
                }
            });
        }))
        .into_any_element()
}

/// An open shell tool card's command, one statement per line on the code
/// background (each tagged `chat-tool-line-<pane>-<id>-<n>`); a statement
/// longer than the card wraps.
fn command_lines(
    look: &RowLook<'_>,
    id: &str,
    statements: Vec<String>,
    folder: Option<&str>,
) -> Div {
    let t = &look.theme;
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .px(px(CARD_PAD_X))
        .py(px(CARD_PAD_Y))
        .rounded(px(CARD_RADIUS / 2.0))
        .bg(gpui::rgb(t.sunken))
        .text_color(gpui::rgb(t.text))
        .children(statements.into_iter().enumerate().map(|(n, statement)| {
            let name = format!("chat-tool-line-{}-{id}-{n}", look.pane_id);
            let source = UnitSource::ToolStatement { line: n };
            let links_id = format!("chat-tool-links-{}-{id}-line-{n}", look.pane_id);
            let written = CardText { source, folder };
            let text = linked_select_text(look, id, written, statement, links_id);
            div().driver_id(|| name).child(text)
        }))
}

/// One of a card's texts: where it is from, and the folder its relative
/// paths are read from when the command changed into one.
#[derive(Clone, Copy)]
struct CardText<'a> {
    source: UnitSource,
    folder: Option<&'a str>,
}

impl<'a> CardText<'a> {
    /// The card's Result, read from `folder`.
    fn result(folder: Option<&'a str>) -> Self {
        Self {
            source: UnitSource::ToolResult,
            folder,
        }
    }

    /// The card's Input, whose paths are as written.
    const INPUT: Self = Self {
        source: UnitSource::ToolInput,
        folder: None,
    };
}

/// One labelled block of an open tool card, its text the `source` text of
/// entry `entry`.
fn tool_detail(
    look: &RowLook<'_>,
    label: &'static str,
    text: &str,
    (entry, written): (&str, CardText<'_>),
) -> Div {
    let t = &look.theme;
    let section = if written.source == UnitSource::ToolInput {
        "input"
    } else {
        "result"
    };
    let links_id = format!("chat-tool-links-{}-{entry}-{section}", look.pane_id);
    let body = linked_select_text(look, entry, written, text.to_owned(), links_id);
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().text_color(gpui::rgb(t.faint)).child(label))
        .child(div().child(body))
}

/// `text`, entry `entry`'s `written` text, selectable as the pane draws it,
/// with the paths and web addresses a session card's route follows drawn as
/// links that open on a click (the text then tagged `id`). A transcript's
/// card and a text without links draw as plain text.
fn linked_select_text(
    look: &RowLook<'_>,
    entry: &str,
    written: CardText<'_>,
    text: String,
    id: String,
) -> AnyElement {
    let CardText { source, folder } = written;
    let links: Vec<_> = match look.owner {
        RowOwner::Session(_) => {
            let kind = if source == UnitSource::ToolInput {
                SourceKind::Json
            } else {
                SourceKind::Plain
            };
            look.tool_links
                .find(&text, kind)
                .iter()
                .filter(|(_, target)| look.link_route.follows(target))
                .map(|(range, target)| {
                    (range.clone(), tool_links::in_folder(target.clone(), folder))
                })
                .collect()
        }
        RowOwner::Transcript(_) => Vec::new(),
    };
    if links.is_empty() {
        return select_text(look.select, entry, source, text, Vec::new()).into_any_element();
    }
    let highlights = links
        .iter()
        .map(|(range, target)| {
            let style = link_highlight(target, look.link_route, &look.theme);
            (range.clone(), style)
        })
        .collect();
    let styled = select_text(look.select, entry, source, text, highlights);
    let owner = look.owner.key();
    let clickable = clickable_links(styled, links, &id, look.link_route, Some(&owner));
    div().driver_id(|| id).child(clickable).into_any_element()
}

/// A row the daemon wrote: a muted pill centred in the column.
pub(super) fn system_pill(look: &RowLook<'_>, text: &str) -> Div {
    div().flex().justify_center().child(
        div()
            .px(px(PILL_PAD_X))
            .py(px(PILL_PAD_Y))
            .rounded_full()
            .border_1()
            .border_dashed()
            .border_color(gpui::rgb(look.theme.line_strong))
            .text_size(ui_px_at(look.text_offset, SMALL_TEXT_SIZE))
            .text_color(gpui::rgb(look.theme.subtle))
            .child(text.to_owned()),
    )
}

/// One small muted line.
pub(crate) fn muted_line(offset: i8, text: String, t: &UiTheme) -> Div {
    div()
        .text_size(ui_px_at(offset, SMALL_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .child(text)
}

/// "writing · N lines" under a live answer.
fn writing_tag(lines: usize) -> String {
    let noun = if lines == 1 { "line" } else { "lines" };
    format!("writing \u{b7} {lines} {noun}")
}

/// "Thought for 14s", or "Thought" while its length is unknown.
pub(super) fn thinking_label(secs: Option<u32>) -> String {
    secs.map_or_else(
        || "Thought".to_owned(),
        |secs| format!("Thought for {}", span(u64::from(secs))),
    )
}

/// "Worked for 12s" under a turn's last answer, or "Worked" without a
/// duration.
pub(super) fn turn_label(duration_ms: Option<u64>) -> String {
    duration_ms.map_or_else(
        || "Worked".to_owned(),
        |ms| format!("Worked for {}", span(ms / 1000)),
    )
}

/// A length of time as "14s", "2m 5s" or "1h 3m".
fn span(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}
