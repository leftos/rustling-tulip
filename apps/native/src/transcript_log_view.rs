//! A followed run's or subagent's transcript drawn as a log: each tool call
//! on a line after a `●` coloured by where it stands, its name bold and a
//! leading `cd` folded into a faint short directory, its output in a ruled
//! block cut to its first lines with a `+N lines` or `show less` line under
//! it; each answer after a `●` in the UI font, drawn from its Markdown as
//! the chat draws an answer; notes muted. Every text is drawn through the
//! pane's [`SelectDraw`], so it selects, copies and underlines a hovered
//! link. A pane switched to Chat draws the same transcript with the chat
//! pane's rows instead, read-only, in a column as the chat pane draws it.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Font, FontFeatures, FontStyle, FontWeight,
    HighlightStyle, Hsla, SharedString, Stateful, div, prelude::*, px,
};

use crate::answer_docs::AnswerDocs;
use crate::chat_select::UnitSource;
use crate::chat_view::{BODY_PAD_Y, ROW_GAP, RowLook, RowOwner, chat_row_elements};
use crate::dispatch_view::TranscriptFont;
use crate::driver_id::DriverId as _;
use crate::fonts::{self, ui_px_at};
use crate::text_select::{SelectDraw, select_text};
use crate::transcript_view::{
    CallStatus, LogCall, LogRow, Transcript, TranscriptView, call_cwd_range, call_text, log_rows,
    more_text,
};
use crate::ui_theme::{UiTheme, theme};
use crate::viewer_md_view::{LinkRoute, Painter, render_row};
use crate::{RootView, UI_TEXT_SIZE};

/// The gap between two entries of the log.
const ENTRY_GAP: f32 = 8.0;
/// The gap between a row's `●` and its text.
const DOT_GAP: f32 = 6.0;
/// How far a call's output block sits in from the call's `●`.
const OUTPUT_INDENT: f32 = 14.0;
/// The space above a call's output block.
const OUTPUT_TOP: f32 = 3.0;
/// The space between an output block's rule and its text.
const OUTPUT_PAD: f32 = 8.0;
/// How far the line under a call's output sits in.
const MORE_INDENT: f32 = 24.0;

/// What one transcript's log is drawn from: its rows, its answers' parsed
/// documents, the pane's selection drawing, and the terminal font family
/// and size a Markdown answer's code takes.
pub(crate) struct TranscriptLog<'a> {
    pub rows: &'a [LogRow<'a>],
    pub docs: &'a AnswerDocs,
    pub select: Option<&'a SelectDraw>,
    pub mono: (Option<&'a str>, f32),
}

impl RootView {
    /// Pane `pane_id`'s rows of `transcript` as the pane's view draws them,
    /// through the pane's selection over this frame's units: in Log the log,
    /// its code at `font`; in Chat the chat's rows in their column.
    pub(crate) fn transcript_log(
        &self,
        pane_id: &str,
        transcript: &Transcript,
        font: &TranscriptFont,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let units = self.transcript_units(pane_id, transcript);
        let select = self.transcript_select_draw(pane_id, &units, cx);
        if self.pane_transcript_view(pane_id) == TranscriptView::Chat {
            let look = self.transcript_row_look(pane_id, select.as_ref(), cx);
            return vec![transcript_chat_column(&look, transcript, cx)];
        }
        let rows = log_rows(transcript);
        let log = TranscriptLog {
            rows: &rows,
            docs: &transcript.docs,
            select: select.as_ref(),
            mono: (Some(font.font.family.as_ref()), font.size),
        };
        Self::transcript_log_rows(pane_id, &log, cx)
    }

    /// The rows of `log` in pane `pane_id`, in one column with a gap
    /// between entries.
    pub(crate) fn transcript_log_rows(
        pane_id: &str,
        log: &TranscriptLog<'_>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let t = theme(cx);
        let ui = (ui_font(cx), fonts::ui_text_size(cx));
        let entries = log.rows.iter().map(|row| match row {
            LogRow::Note { key, text } => note_row(pane_id, (key, text), log.select, &t),
            LogRow::Answer { id, text } => {
                answer_row(pane_id, (id, text), log, (ui.0.clone(), ui.1, &t))
            }
            LogRow::Call(call) => call_entry(pane_id, call, log.select, &t),
        });
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(ENTRY_GAP))
                .children(entries)
                .into_any_element(),
        ]
    }

    /// The colour pane `pane_id` draws tool call `call_id`'s output in,
    /// while the transcript it follows holds that call.
    #[must_use]
    pub fn transcript_output_colour(&self, pane_id: &str, call_id: &str, cx: &App) -> Option<u32> {
        let transcript = self.pane_transcript(pane_id)?;
        let t = theme(cx);
        log_rows(transcript).into_iter().find_map(|row| match row {
            LogRow::Call(call) if call.id == call_id => Some(output_colours(call.status, &t).0),
            _ => None,
        })
    }
}

/// The UI font as the root's text takes it: the UI family at the UI
/// weight, with none of the features of the terminal face the log column
/// around it sets.
fn ui_font(cx: &App) -> Font {
    Font {
        family: fonts::ui_family(cx),
        features: FontFeatures::default(),
        fallbacks: None,
        weight: fonts::ui_weight(cx, FontWeight::NORMAL),
        style: FontStyle::Normal,
    }
}

/// `transcript`'s rows as `look` draws a chat's, in a column tagged
/// `chat-column-<pane>` laid out as the chat pane's, in the UI font
/// ([`ui_font`]) at the UI text size with the chat's line height and text
/// colour, since the log column around it sets the terminal's.
fn transcript_chat_column(
    look: &RowLook<'_>,
    transcript: &Transcript,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let rows = chat_row_elements(look, transcript.rows(), cx);
    let name = format!("chat-column-{}", look.pane_id);
    div()
        .driver_id(|| name)
        .w_full()
        .when_some(look.max_width, |column, cap| column.max_w(px(cap)))
        .mx_auto()
        .py(px(BODY_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .font(ui_font(cx))
        .text_size(ui_px_at(look.text_offset, UI_TEXT_SIZE))
        .line_height(gpui::phi())
        .text_color(gpui::rgb(look.theme.text))
        .children(rows)
        .into_any_element()
}

/// An element's id and driver id, `name`.
fn named(name: String) -> Stateful<Div> {
    div()
        .id(ElementId::Name(SharedString::from(name.clone())))
        .driver_id(|| name)
}

/// A row's `●`, in `colour`, in a cell of its own.
fn dot(colour: u32) -> Div {
    div().flex_none().text_color(gpui::rgb(colour)).child("●")
}

/// A muted note, the hidden-entries note or a system row, keyed `key`.
fn note_row(
    pane_id: &str,
    (key, text): (&str, &str),
    select: Option<&SelectDraw>,
    t: &UiTheme,
) -> AnyElement {
    named(format!("transcript-note-{pane_id}-{key}"))
        .text_color(gpui::rgb(t.muted))
        .child(select_text(
            select,
            key,
            UnitSource::LogNote,
            text.to_owned(),
            Vec::new(),
        ))
        .into_any_element()
}

/// Answer `id` as a row: a `●` in the text colour, then the answer in the
/// UI `font` at UI text `offset`, drawn from its Markdown document as the
/// chat draws an answer, its file links resolved as pane `pane_id`'s; its
/// raw text without a document.
fn answer_row(
    pane_id: &str,
    (id, text): (&str, &str),
    log: &TranscriptLog<'_>,
    (font, offset, t): (Font, i8, &UiTheme),
) -> AnyElement {
    let body = match log.docs.get(id) {
        Some(answer) => {
            let doc = answer.doc.as_ref();
            let painter = Painter::new(
                offset,
                format!("transcript-{id}"),
                LinkRoute::Chat,
                log.mono,
                t,
            )
            .for_answer(RowOwner::Transcript(pane_id).key(), id)
            .selectable(id, log.select);
            div()
                .flex()
                .flex_col()
                .children((0..doc.row_count()).map(|ix| render_row(doc, &painter, ix, 0.0, 0.0)))
        }
        None => div().child(select_text(
            log.select,
            id,
            UnitSource::AnswerPlain,
            text.to_owned(),
            Vec::new(),
        )),
    };
    let text_cell = div()
        .flex_1()
        .min_w(px(0.0))
        .font(font)
        .text_size(ui_px_at(offset, UI_TEXT_SIZE))
        .line_height(gpui::phi())
        .text_color(gpui::rgb(t.text))
        .child(body);
    named(format!("transcript-answer-{pane_id}-{id}"))
        .flex()
        .gap(px(DOT_GAP))
        .child(dot(t.text))
        .child(text_cell)
        .into_any_element()
}

/// Tool call `call` as an entry: its line, its output block and the line
/// under it.
fn call_entry(
    pane_id: &str,
    call: &LogCall<'_>,
    select: Option<&SelectDraw>,
    t: &UiTheme,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(call_line(pane_id, call, select, t))
        .children(output_block(pane_id, call, select, t))
        .children(more_line(pane_id, call, select, t))
        .into_any_element()
}

/// The colour of a call's `●` for its `status`.
fn dot_colour(status: CallStatus, t: &UiTheme) -> u32 {
    match status {
        CallStatus::Done => t.waiting,
        CallStatus::Failed => t.danger,
        CallStatus::Running => t.working,
    }
}

/// The colours of a call's output text and of its rule: muted on the
/// strong line, both in the danger colour for a failed call.
fn output_colours(status: CallStatus, t: &UiTheme) -> (u32, u32) {
    if status == CallStatus::Failed {
        (t.danger, t.danger)
    } else {
        (t.muted, t.line_strong)
    }
}

/// A call's line: its `●`, then its text, which wraps under itself rather
/// than under the `●`.
fn call_line(
    pane_id: &str,
    call: &LogCall<'_>,
    select: Option<&SelectDraw>,
    t: &UiTheme,
) -> Stateful<Div> {
    let text = select_text(
        select,
        call.id,
        UnitSource::LogCall,
        call_text(call),
        call_highlights(call, t),
    );
    named(format!("transcript-call-{pane_id}-{}", call.id))
        .flex()
        .gap(px(DOT_GAP))
        .cursor_pointer()
        .child(dot(dot_colour(call.status, t)))
        .child(div().flex_1().min_w(px(0.0)).child(text))
}

/// The styles of a call's text: its name bold in the text colour, a folded
/// directory and the ` › ` after it faint; the rest keeps the log's colour.
fn call_highlights(call: &LogCall<'_>, t: &UiTheme) -> Vec<(Range<usize>, HighlightStyle)> {
    let name_end = call.name.len();
    let mut highlights = vec![(
        0..name_end,
        HighlightStyle {
            color: Some(Hsla::from(gpui::rgb(t.text))),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        },
    )];
    if let Some(cwd) = call_cwd_range(call) {
        highlights.push((
            cwd,
            HighlightStyle {
                color: Some(Hsla::from(gpui::rgb(t.faint))),
                ..HighlightStyle::default()
            },
        ));
    }
    highlights
}

/// A call's output block beside its rule: each shown line, wrapping; one
/// `Running…` line while the call runs; none for a call with no output.
fn output_block(
    pane_id: &str,
    call: &LogCall<'_>,
    select: Option<&SelectDraw>,
    t: &UiTheme,
) -> Option<Stateful<Div>> {
    let lines: Vec<AnyElement> = if call.status == CallStatus::Running {
        vec![div().child("Running…").into_any_element()]
    } else {
        call.output
            .iter()
            .enumerate()
            .map(|(line, text)| {
                let source = UnitSource::LogOutput { line };
                let text = select_text(select, call.id, source, (*text).to_owned(), Vec::new());
                div().child(text).into_any_element()
            })
            .collect()
    };
    if lines.is_empty() {
        return None;
    }
    let (colour, rule) = output_colours(call.status, t);
    let block = named(format!("transcript-out-{pane_id}-{}", call.id))
        .flex()
        .flex_col()
        .ml(px(OUTPUT_INDENT))
        .mt(px(OUTPUT_TOP))
        .pl(px(OUTPUT_PAD))
        .border_l_2()
        .border_color(gpui::rgb(rule))
        .text_color(gpui::rgb(colour))
        .cursor_pointer()
        .children(lines);
    Some(block)
}

/// The `+N lines` or `show less` line under a call's output, when it has
/// one.
fn more_line(
    pane_id: &str,
    call: &LogCall<'_>,
    select: Option<&SelectDraw>,
    t: &UiTheme,
) -> Option<Stateful<Div>> {
    let text = more_text(call.more)?;
    let line = named(format!("transcript-more-{pane_id}-{}", call.id))
        .ml(px(MORE_INDENT))
        .text_color(gpui::rgb(t.faint))
        .cursor_pointer()
        .child(select_text(
            select,
            call.id,
            UnitSource::LogMore,
            text,
            Vec::new(),
        ));
    Some(line)
}
