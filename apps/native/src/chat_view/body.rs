//! The body of a chat pane on the desktop and the phone: its rows, running-work
//! strip, current card, and the phone's selection layer.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Hsla, KeyDownEvent, MouseUpEvent,
    Pixels, SharedString, Window, div, prelude::*, px,
};
use protocol::{FEATURE_CHAT_TOOL_RESULT, FEATURE_FILE_TAIL};

use super::composer_row::{CardPlace, card_key};
use super::handles::{
    HandleAreas, HandleEnd, HandleSpots, PHONE_MIN_RUN, PHONE_PANE, clamped, copy_button,
    copy_button_origin, copy_button_size, copy_spots, handle_element, handle_measure, phone_units,
};
use super::rows::{RowLook, RowOwner, chat_column, chat_note};
use super::{BODY_PAD_X, EMPTY_NOTE, LOADING_NOTE, SMALL_TEXT_SIZE, SessionChat};
use crate::RootView;
use crate::chat::{self, ChatMode, PaneView};
use crate::chat_select::TextPos;
use crate::driver_id::DriverId as _;
use crate::fonts::{self, DEFAULT_FAMILY};
use crate::text_select::{SelectDraw, painted_mark};
use crate::ui_theme::{UiTheme, theme};
use crate::viewer_md_view::LinkRoute;
use crate::work_strip::strip_row;

impl RootView {
    /// What pane `pane_id`, showing `session_id` with its terminal
    /// attached, draws: its chat when switched to it, else `terminal`, under
    /// the note a refused chat left.
    pub(crate) fn attached_body(
        &self,
        pane_id: &str,
        session_id: &str,
        terminal: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.view_shown(pane_id, Some(session_id)) {
            PaneView::Chat => return self.chat_body(pane_id, session_id, cx),
            PaneView::Summary => return self.summary_body(pane_id, session_id, cx),
            PaneView::Terminal => {}
        }
        let Some(note) = self.chat.notes.get(pane_id).cloned() else {
            return terminal.into_any_element();
        };
        let name = format!("pane-chat-note-{pane_id}");
        let muted = theme(cx).muted;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .size_full()
            .child(
                div()
                    .driver_id(|| name)
                    .flex_none()
                    .px(px(BODY_PAD_X))
                    .py(px(4.0))
                    .text_size(fonts::ui_px(cx, SMALL_TEXT_SIZE))
                    .text_color(gpui::rgb(muted))
                    .child(note),
            )
            .child(terminal)
            .into_any_element()
    }

    /// Session `session_id`'s chat as pane `pane_id` draws it: a muted line
    /// while it loads or has no rows, else its rows in a column that follows
    /// the bottom until scrolled up; under either, the running-work strip
    /// while work runs.
    fn chat_body(&self, pane_id: &str, session_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = format!("pane-chat-{pane_id}");
        let chat = self.chat.sessions.get(session_id);
        let look = RowLook {
            session_chat: true,
            max_width: self.chat_column_cap(),
            finals: chat.map_or_default(|chat| chat::final_replies(chat.log.entries())),
            ..self.row_look(pane_id, session_id, cx)
        };
        let (main, strip) = self.rows_and_strip(&look, cx);
        let loaded = chat.filter(|chat| !chat.is_loading());
        let cards = loaded.and_then(|chat| self.card_area(pane_id, session_id, chat, cx));
        let composer = loaded.and_then(|chat| self.composer_row(session_id, chat, cx));
        let keys_for = session_id.to_owned();
        let drop_for = session_id.to_owned();
        div()
            .driver_id(|| name)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .size_full()
            // A pop-out's chat takes its own drops; in the main window the
            // grid's drop layer takes them first and `drop_files` sends a
            // chat pane's to the composer.
            .on_drop(
                cx.listener(move |this, paths: &gpui::ExternalPaths, _, cx| {
                    this.drop_files_on_chat(&drop_for, paths.paths(), cx);
                }),
            )
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if let Some(key) = card_key(&event.keystroke)
                    && this.chat_pane_key(&keys_for, key, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(main)
            .children(cards)
            .children(strip)
            .children(composer)
            .into_any_element()
    }

    /// The look's session's chat as `look` draws it: a muted line while it
    /// loads or has no rows, else its rows in a column that follows the
    /// bottom until scrolled up (with the look's pane's scroll); and the
    /// running-work strip while work runs.
    fn rows_and_strip(
        &self,
        look: &RowLook<'_>,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let chat = look
            .owner
            .session()
            .and_then(|session_id| self.chat.sessions.get(session_id));
        let strip = chat
            .and_then(|chat| chat.work.strip(self.wall_now()))
            .map(|strip| {
                strip_row(look.text_offset, &strip, &look.mono, &look.theme).into_any_element()
            });
        let rows = chat.filter(|chat| !chat.log.is_empty() || chat.log.hidden() > 0);
        let main = if let Some(chat) = rows {
            chat_column(look, chat.rows(), self.chat.scrolls.get(look.pane_id), cx)
        } else {
            let loading = chat.is_none_or(SessionChat::is_loading);
            let note = if loading { LOADING_NOTE } else { EMPTY_NOTE };
            chat_note(look.text_offset, note, &look.theme).into_any_element()
        };
        (main, strip)
    }

    /// Session `session_id`'s chat as the phone's session page draws it,
    /// tagged `phone-chat`: its rows (Compact, at the page's full width,
    /// with no final-reply box, folding only runs of four or more calls) or
    /// the loading or empty note, over the running-work strip while work
    /// runs. A release anywhere in it reaches `on_up` first, in the capture
    /// phase, before the row, link or button the tap hit acts, which is how
    /// the phone puts the keyboard away whatever a child does with the click.
    /// `hold`, an area over the rows (not the strip), takes their long
    /// presses; `handles` are the selection handles' drag areas, drawn over
    /// the rows while the chat has a selection
    /// ([`Self::phone_handle_layer`]).
    pub(crate) fn phone_chat_body(
        &self,
        session_id: &str,
        on_up: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
        hold: impl IntoElement,
        handles: HandleAreas,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let renders = &self.chat.phone_chat_renders;
        renders.set(renders.get() + 1);
        let select = self.phone_select_draw(session_id, cx);
        let ends = select.as_ref().and_then(|select| select.ends.clone());
        let look = RowLook {
            session_chat: true,
            mode: ChatMode::Compact,
            max_width: None,
            finals: BTreeSet::new(),
            min_run: PHONE_MIN_RUN,
            select: select.as_ref(),
            link_route: LinkRoute::Phone,
            ..self.row_look(PHONE_PANE, session_id, cx)
        };
        let (main, strip) = match &self.chat.phone_refused {
            Some(note) => {
                let note = chat_note(look.text_offset, note.clone(), &look.theme)
                    .driver_id(|| "phone-chat-note".to_owned())
                    .into_any_element();
                (note, None)
            }
            None => self.rows_and_strip(&look, cx),
        };
        div()
            .id(ElementId::Name(SharedString::from("phone-chat")))
            .driver_id(|| "phone-chat".to_owned())
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .size_full()
            .capture_any_mouse_up(on_up)
            .child(
                // The hold covers the rows only: the strip below keeps its
                // own long press, which shows a segment's tooltip.
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .child(main)
                    .child(hold)
                    .child(self.phone_handle_layer(session_id, ends, handles, cx)),
            )
            .children(strip)
            .child(painted_mark(self.chat.phone_text.clone()))
            .into_any_element()
    }

    /// The selection handles over the phone chat's rows: one at each of
    /// the selection's ordered `ends` whose caret the previous frame drew
    /// inside the chat's scroll area, and the handle a finger drags wherever
    /// its caret is (so its drag goes on), each holding its drag area from
    /// `areas`, then the canvas that measures where they go this frame
    /// ([`handle_measure`]). While a handle draws, so does the Copy button
    /// beside them ([`copy_button_origin`]), which copies session
    /// `session_id`'s selection. No selection draws no handle. The layer is
    /// clipped to the rows' box, so no handle reaches over the work strip,
    /// the composer or the header, nor takes a touch there.
    fn phone_handle_layer(
        &self,
        session_id: &str,
        ends: Option<(TextPos, TextPos)>,
        areas: HandleAreas,
        cx: &mut Context<Self>,
    ) -> Div {
        let drawn = ends
            .as_ref()
            .and_then(|_| self.chat.phone_text.borrow().handles);
        let color: Hsla = gpui::rgb(theme(cx).accent).into();
        let mut layer = Vec::new();
        for (end, area) in [(HandleEnd::Start, areas.start), (HandleEnd::End, areas.end)] {
            if let Some(spot) = drawn.and_then(|spots| spots.of(end)) {
                layer.push(handle_element(end, spot, color, area));
            }
        }
        // An empty selection keeps its handles but has nothing to copy.
        if ends.as_ref().is_some_and(|(start, end)| start != end) {
            let view = self.phone_viewport();
            layer.extend(Self::phone_copy_button(session_id, drawn, view, cx));
        }
        let viewport = self
            .chat
            .scrolls
            .get(PHONE_PANE)
            .map(|scroll| scroll.handle().clone());
        let registry = self.chat.phone_text.clone();
        let dragged = self
            .chat
            .sessions
            .get(session_id)
            .and_then(|chat| chat.handle_drag.as_ref())
            .map(|drag| drag.end);
        let measure = handle_measure(registry, ends, viewport, drawn, dragged);
        layer.push(measure.into_any_element());
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden()
            .children(layer)
    }

    /// The Copy button of session `session_id`'s phone chat, placed from
    /// the handles `drawn`; none while no handle draws. With one end's
    /// handle off the chat, the button sits by the other's.
    fn phone_copy_button(
        session_id: &str,
        drawn: Option<HandleSpots>,
        view: Option<Bounds<Pixels>>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let spots = drawn?;
        let (start, end) = copy_spots(spots, view)?;
        let measured = copy_button_size(cx);
        let origin = copy_button_origin(start, end, spots.layer, measured.0);
        let root = cx.entity().downgrade();
        let id = session_id.to_owned();
        let on_copy = move |_: &mut Window, cx: &mut App| {
            // Fails only when the app's root is gone.
            root.update(cx, |root, cx| root.phone_copy_selection(&id, cx))
                .ok();
        };
        Some(copy_button(origin, measured, &theme(cx), on_copy))
    }

    /// What the phone draws session `session_id`'s selectable texts with,
    /// while its chat is loaded: its selection moved into the texts it now
    /// holds, in order; the registry is emptied first, for this frame's
    /// texts.
    fn phone_select_draw(&self, session_id: &str, cx: &App) -> Option<SelectDraw> {
        self.chat.phone_text.borrow_mut().forget();
        let chat = self.chat.sessions.get(session_id)?;
        let units = phone_units(chat, &self.chat.full_results, session_id);
        let ends = chat
            .selection
            .as_ref()
            .and_then(|selection| clamped(&units, selection))
            .and_then(|selection| selection.ordered(&units));
        let selected = ends.as_ref().and_then(|ordered| units.resolve(ordered));
        Some(SelectDraw {
            units: Rc::new(units),
            selected,
            ends,
            background: gpui::rgba(theme(cx).input_selection).into(),
            registry: self.chat.phone_text.clone(),
            underline: None,
        })
    }

    /// Session `session_id`'s prompt card area as the desktop draws it
    /// ([`Self::card_area`]), while its chat is loaded; the phone's prompt
    /// sheet holds it. The waiting card's button runs `to_terminal`.
    pub(crate) fn phone_card_area(
        &self,
        session_id: &str,
        to_terminal: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let chat = self
            .chat
            .sessions
            .get(session_id)
            .filter(|chat| !chat.is_loading())?;
        let place = CardPlace {
            pane_id: PHONE_PANE,
            route: LinkRoute::Phone,
        };
        self.card_area_on(session_id, chat, place, to_terminal, cx)
    }

    /// The id of session `session_id`'s current prompt card, else of its
    /// waiting card, only while its chat is loaded: the card
    /// [`Self::phone_card_area`] draws.
    pub(crate) fn phone_current_prompt(&self, session_id: &str) -> Option<String> {
        let chat = self
            .chat
            .sessions
            .get(session_id)
            .filter(|chat| !chat.is_loading())?;
        match chat.stack.current() {
            Some(prompt) => Some(prompt.id.clone()),
            None => self.waiting_card_of(session_id, chat).map(|card| card.id),
        }
    }

    /// What every row pane `pane_id` draws for session `session_id` is
    /// drawn with: the terminal's font for code, the UI text size and the
    /// theme, with no width cap and no final replies (the chat pane adds
    /// both).
    pub(crate) fn row_look<'a>(
        &'a self,
        pane_id: &'a str,
        session_id: &'a str,
        cx: &App,
    ) -> RowLook<'a> {
        let font = &self.sidebar.ui_state().terminal_font;
        let family = font.family.as_deref();
        RowLook {
            pane_id,
            owner: RowOwner::Session(session_id),
            mono: SharedString::from(family.unwrap_or(DEFAULT_FAMILY).to_owned()),
            mono_family: family,
            mono_size: font.size,
            text_offset: fonts::ui_text_size(cx),
            theme: theme(cx),
            can_tail: self
                .conn_of(&self.chat.host_of(session_id))
                .is_some_and(|conn| conn.supports(FEATURE_FILE_TAIL)),
            session_chat: false,
            can_show_all: self
                .conn_of(&self.chat.host_of(session_id))
                .is_some_and(|conn| conn.supports(FEATURE_CHAT_TOOL_RESULT)),
            tails: &self.chat.tails,
            full_results: &self.chat.full_results,
            tail_scrolls: &self.chat.tail_scrolls,
            mode: self.sidebar.chat_mode(),
            max_width: None,
            finals: BTreeSet::new(),
            min_run: 1,
            select: None,
            link_route: LinkRoute::Chat,
            tool_links: &self.chat.tool_links,
        }
    }

    /// The widest a chat pane's column draws, from the chat width setting;
    /// `None` while the setting caps nothing.
    pub(crate) fn chat_column_cap(&self) -> Option<f32> {
        let cap = self.sidebar.chat_max_width();
        (cap > 0).then(|| u16::try_from(cap).map_or(f32::from(u16::MAX), f32::from))
    }

    /// What pane `pane_id` draws the rows of the transcript it follows with
    /// in Chat: the chat pane's look, read-only (no Tail, no Show all, not a
    /// session's chat), under the global chat mode, its final replies boxed,
    /// each run of calls folded from one call, its texts drawn and
    /// registered through `select`.
    pub(crate) fn transcript_row_look<'a>(
        &'a self,
        pane_id: &'a str,
        select: Option<&'a SelectDraw>,
        cx: &App,
    ) -> RowLook<'a> {
        let font = &self.sidebar.ui_state().terminal_font;
        let family = font.family.as_deref();
        let finals = self
            .pane_transcript(pane_id)
            .map_or_default(|transcript| chat::final_replies(transcript.log.entries()));
        RowLook {
            pane_id,
            owner: RowOwner::Transcript(pane_id),
            mono: SharedString::from(family.unwrap_or(DEFAULT_FAMILY).to_owned()),
            mono_family: family,
            mono_size: font.size,
            text_offset: fonts::ui_text_size(cx),
            theme: theme(cx),
            can_tail: false,
            session_chat: false,
            can_show_all: false,
            tails: &self.chat.tails,
            full_results: &self.chat.full_results,
            tail_scrolls: &self.chat.tail_scrolls,
            mode: self.sidebar.chat_mode(),
            max_width: self.chat_column_cap(),
            finals,
            min_run: 1,
            select,
            link_route: LinkRoute::Chat,
            tool_links: &self.chat.tool_links,
        }
    }

    /// The theme pane `pane_id` draws session `session_id`'s rows in.
    #[must_use]
    pub fn chat_row_theme(&self, pane_id: &str, session_id: &str, cx: &App) -> UiTheme {
        self.row_look(pane_id, session_id, cx).theme
    }

    /// Session `session_id`'s card and the cards behind it, under an
    /// "Answered elsewhere" line while one shows, or its waiting card, whose
    /// button switches pane `pane_id` to its terminal; none while none does.
    pub(crate) fn card_area(
        &self,
        pane_id: &str,
        session_id: &str,
        chat: &SessionChat,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pane = pane_id.to_owned();
        let to_terminal = cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.set_pane_view(&pane, PaneView::Terminal, window, cx);
        });
        let place = CardPlace {
            pane_id,
            route: LinkRoute::Chat,
        };
        self.card_area_on(session_id, chat, place, to_terminal, cx)
    }
}
