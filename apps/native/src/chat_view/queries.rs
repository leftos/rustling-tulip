//! What a chat says about itself to the views and the specs: its composer,
//! card, rows and links, and the toggles that fold and unfold its rows.

use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable as _, Stateful, Window,
    prelude::*,
};
use protocol::{ChatEntry, ClientMessage, FEATURE_CHAT_CLEAR_DRAFT, FEATURE_CHAT_DRAFT};

use super::composer_row::composer_line_disables;
use super::rows::RowOwnerKey;
use super::{ATTACH_FILTER, GENERIC_AGENT, SessionChat};
use crate::buttons::{ButtonSize, Layer, primary_button};
use crate::chat::{
    self, ChatMode, ComposerLine, ComposerNote, DisplayRow, RowShape, SuggestionChip,
};
use crate::chat_cards::{button_label, card_buttons};
use crate::chat_waiting::WaitingCard;
use crate::fonts;
use crate::links::IssueContext;
use crate::target::HostKey;
use crate::text_input::TextInput;
use crate::ui_theme::UiTheme;
use crate::viewer_md_view::MdDoc;
use crate::{RootView, shell_lines};

impl RootView {
    /// The waiting card session `session_id`'s `chat` shows now: what its
    /// session waits on, while the chat holds no card read off the screen.
    pub(super) fn waiting_card_of(
        &self,
        session_id: &str,
        chat: &SessionChat,
    ) -> Option<WaitingCard> {
        chat.waiting.card(chat.waiting_now(), (self.now)(), || {
            self.phone_ask(&self.chat.host_of(session_id), session_id)
        })
    }

    /// Whether session `session_id`'s `chat` shows its waiting card.
    pub(super) fn waiting_up(&self, session_id: &str, chat: &SessionChat) -> bool {
        self.waiting_card_of(session_id, chat).is_some()
    }

    /// The id of the waiting card session `session_id`'s chat shows, if any.
    #[must_use]
    pub fn chat_waiting_card(&self, session_id: &str) -> Option<String> {
        let chat = self.chat.sessions.get(session_id)?;
        self.waiting_card_of(session_id, chat).map(|card| card.id)
    }

    /// Whether `chat`'s composer may send `text` now: not blank, no note
    /// that disables, no send in flight and no card up, the waiting card
    /// included.
    pub(super) fn send_enabled(&self, session_id: &str, chat: &SessionChat, text: &str) -> bool {
        let disabled = self
            .composer_note_of(session_id, chat)
            .as_ref()
            .is_some_and(ComposerNote::disables);
        !text.trim().is_empty()
            && !disabled
            && !chat.sends.in_flight((self.now)())
            && chat.stack.current().is_none()
            && !self.waiting_up(session_id, chat)
    }

    /// The note `chat`'s composer shows: why it cannot send.
    fn composer_note_of(&self, session_id: &str, chat: &SessionChat) -> Option<ComposerNote> {
        let open = self
            .conn_of(&self.chat.host_of(session_id))
            .is_some_and(crate::connection::Connection::is_open);
        if open && chat.stale {
            return Some(ComposerNote::Reconnecting);
        }
        chat::composer_note(
            open,
            chat.composer_state.as_ref(),
            chat.sends.in_flight((self.now)()),
            chat.sends.owns_draft((self.now)()),
            chat.stack.current(),
        )
    }

    /// The note row `chat`'s composer draws: its note, with the draft's
    /// Pull and Send, and Clear, on a host that offers them.
    pub(super) fn composer_line_of(
        &self,
        session_id: &str,
        chat: &SessionChat,
    ) -> Option<ComposerLine> {
        let conn = self.conn_of(&self.chat.host_of(session_id));
        let draft_actions = conn.is_some_and(|conn| conn.supports(FEATURE_CHAT_DRAFT));
        let clear = conn.is_some_and(|conn| conn.supports(FEATURE_CHAT_CLEAR_DRAFT));
        chat::composer_line(
            self.composer_note_of(session_id, chat),
            draft_actions,
            chat.pull.is_pending(),
        )
        .map(|line| line.with_clear(clear))
    }

    /// The name people read for session `session_id`'s agent, for the
    /// labels that name it.
    pub(super) fn agent_label(&self, session_id: &str) -> String {
        let agent = self
            .sidebar
            .session(session_id)
            .and_then(|session| session.agent.as_ref());
        self.sidebar
            .session_label_agents(session_id)
            .iter()
            .find(|descriptor| Some(&descriptor.id) == agent)
            .map_or_else(
                || GENERIC_AGENT.to_owned(),
                |descriptor| descriptor.label.clone(),
            )
    }

    /// Session `session_id`'s composer input, while its chat has one.
    #[must_use]
    pub(crate) fn phone_composer_input(&self, session_id: &str) -> Option<Entity<TextInput>> {
        let chat = self.chat.sessions.get(session_id)?;
        Some(chat.composer.as_ref()?.input.clone())
    }

    /// Whether session `session_id`'s composer may send now: not blank, no
    /// note that disables, no send in flight and no card up.
    #[must_use]
    pub fn phone_composer_send_enabled(&self, session_id: &str, cx: &App) -> bool {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return false;
        };
        let Some(composer) = chat.composer.as_ref() else {
            return false;
        };
        let text = composer.input.read(cx).text().to_owned();
        self.send_enabled(session_id, chat, &text)
    }

    /// Whether session `session_id`'s chat could send `text` now, as the
    /// composer's Send judges its own text: not blank, the host connected,
    /// no disabling note, no send in flight and no card up. A Quick reply is
    /// drawn live only while this holds for its own text.
    #[must_use]
    pub fn chat_send_enabled(&self, session_id: &str, text: &str) -> bool {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return false;
        };
        self.send_enabled(session_id, chat, text)
    }

    /// The text of session `session_id`'s composer; none before its chat
    /// has loaded.
    #[must_use]
    pub fn chat_composer_text(&self, session_id: &str, cx: &App) -> Option<String> {
        let chat = self.chat.sessions.get(session_id)?;
        chat.composer
            .as_ref()
            .map(|composer| composer.input.read(cx).text().to_owned())
    }

    /// The text in session `session_id`'s card box; none while its card
    /// has no box.
    #[must_use]
    pub fn chat_card_box_text(&self, session_id: &str, cx: &App) -> Option<String> {
        let chat = self.chat.sessions.get(session_id)?;
        chat.card_box.as_ref().map(|_| chat.card_box_text(cx))
    }

    /// The note session `session_id`'s composer shows, if any.
    #[must_use]
    pub fn chat_composer_note(&self, session_id: &str) -> Option<String> {
        self.chat_composer_line(session_id).map(|line| line.text())
    }

    /// The note row session `session_id`'s composer draws, with the
    /// draft's Pull and Send where the host offers them; none without a
    /// note.
    #[must_use]
    pub(crate) fn chat_composer_line(&self, session_id: &str) -> Option<ComposerLine> {
        let chat = self.chat.sessions.get(session_id)?;
        self.composer_line_of(session_id, chat)
    }

    /// The suggestion chip session `session_id`'s composer draws above its
    /// field, if any.
    #[must_use]
    pub(crate) fn chat_suggestion_chip(&self, session_id: &str) -> Option<SuggestionChip<'_>> {
        let chat = self.chat.sessions.get(session_id)?;
        self.suggestion_chip_of(session_id, chat)
    }

    /// The suggestion chip `chat`'s composer draws: one for the agent's
    /// suggested next prompt, while no card is up, the waiting card
    /// included, and no send is in flight.
    pub(super) fn suggestion_chip_of<'a>(
        &self,
        session_id: &str,
        chat: &'a SessionChat,
    ) -> Option<SuggestionChip<'a>> {
        chat::suggestion_chip(
            chat.composer_state.as_ref(),
            chat.stack.current().is_some() || self.waiting_up(session_id, chat),
            chat.sends.in_flight((self.now)()),
        )
    }

    /// The daemon's reason for refusing session `session_id`'s last send.
    #[must_use]
    pub fn chat_composer_error(&self, session_id: &str) -> Option<String> {
        self.chat.sessions.get(session_id)?.send_error.clone()
    }

    /// Session `session_id`'s card: its prompt id and whether it is busy.
    #[must_use]
    pub fn chat_card(&self, session_id: &str) -> Option<(String, bool)> {
        let chat = self.chat.sessions.get(session_id)?;
        let prompt = chat.stack.current()?;
        Some((prompt.id.clone(), chat.cards.is_busy(&prompt.id)))
    }

    /// The label session `session_id`'s card draws on its button `id`, as the
    /// card draws it: the confirm label while a Rewind row waits for a second
    /// press, else the button's own label.
    #[must_use]
    pub fn chat_card_button_label(&self, session_id: &str, id: &str) -> Option<String> {
        let chat = self.chat.sessions.get(session_id)?;
        let prompt = chat.stack.current()?;
        let agent = self.agent_label(session_id);
        let button = card_buttons(prompt, &agent)
            .into_iter()
            .find(|button| button.id == id)?;
        Some(button_label(
            prompt,
            &button,
            chat.cards.armed_for(&prompt.id),
        ))
    }

    /// The daemon's reason for refusing the last answer to session
    /// `session_id`'s card.
    #[must_use]
    pub fn chat_card_refusal(&self, session_id: &str) -> Option<String> {
        let chat = self.chat.sessions.get(session_id)?;
        let prompt = chat.stack.current()?;
        chat.cards.refusal(&prompt.id).map(ToOwned::to_owned)
    }

    /// The host session `session_id`'s chat is loaded from; none while it
    /// is not loaded (still loading or gone).
    pub(crate) fn loaded_chat_host(&self, session_id: &str) -> Option<HostKey> {
        let chat = self.chat.sessions.get(session_id)?;
        if chat.is_loading() {
            return None;
        }
        self.chat.hosts.get(session_id).cloned()
    }

    /// Session `session_id`'s composer input, while its chat is loaded with
    /// one.
    pub(crate) fn chat_composer_input(&self, session_id: &str) -> Option<Entity<TextInput>> {
        let chat = self.chat.sessions.get(session_id)?;
        chat.composer
            .as_ref()
            .map(|composer| composer.input.clone())
    }

    /// Session `session_id`'s composer input, while its chat draws one that
    /// takes text: not one a note disables.
    pub(crate) fn chat_composer_taking_text(&self, session_id: &str) -> Option<Entity<TextInput>> {
        let chat = self.chat.sessions.get(session_id)?;
        let line = self.composer_line_of(session_id, chat);
        self.chat_composer_input(session_id)
            .filter(|_| !composer_line_disables(line.as_ref()))
    }

    /// Whether `focus` is session `session_id`'s composer or card box.
    pub(crate) fn is_chat_input(&self, session_id: &str, focus: &FocusHandle, cx: &App) -> bool {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return false;
        };
        let composer = chat.composer.as_ref().map(|composer| &composer.input);
        let card_box = chat.card_box.as_ref().map(|card_box| &card_box.input);
        composer
            .into_iter()
            .chain(card_box)
            .any(|input| input.read(cx).focus_handle(cx) == *focus)
    }

    /// Session `session_id`'s Attach button (`chat-attach`), beside Send:
    /// it asks this PC's file picker for a file to upload.
    pub(super) fn attach_button(
        session_id: &str,
        enabled: bool,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = session_id.to_owned();
        primary_button(
            fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            "chat-attach",
            ButtonSize::Compact,
            enabled,
            Layer::Base,
            t,
        )
        .child("Attach")
        .when(enabled, |attach| {
            attach.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.attach_to_chat(&id, cx);
            }))
        })
    }

    /// Attach: the file this PC's file picker returns uploads to session
    /// `session_id`'s host as a drop on its chat does. A cancelled pick does
    /// nothing.
    fn attach_to_chat(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let picked = (self.pick_file)(cx, None, crate::FileFilter::new(ATTACH_FILTER, &[]));
        let id = session_id.to_owned();
        cx.spawn(async move |this, cx| {
            let Some(path) = picked.await else {
                tracing::debug!(session = %id, "chat attach: the pick was cancelled");
                return;
            };
            // Fails only when the root view is gone, and the chat with it.
            this.update(cx, |this, cx| this.drop_files_on_chat(&id, &[path], cx))
                .ok();
        })
        .detach();
    }

    /// The selectors of the buttons beside session `session_id`'s
    /// composer that send: Send. Attach (`chat-attach`) is not listed.
    #[must_use]
    pub fn chat_composer_actions(&self, session_id: &str) -> Vec<&'static str> {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return Vec::new();
        };
        if chat.composer.is_none() {
            return Vec::new();
        }
        vec!["chat-send"]
    }

    /// Whether session `session_id`'s chat shows "Answered elsewhere".
    #[must_use]
    pub fn chat_answered_elsewhere(&self, session_id: &str) -> bool {
        self.chat
            .sessions
            .get(session_id)
            .is_some_and(|chat| chat.cards.answered_elsewhere())
    }

    /// A click on a tool card of session `session_id`'s chat opens or
    /// closes it.
    pub fn toggle_chat_card(&mut self, session_id: &str, id: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.log.toggle_expanded(id);
            cx.notify();
        }
    }

    /// A press on a cut tool card's Show all in session `session_id`'s chat:
    /// asks the session's host for tool call `tool_id`'s whole result, once
    /// the card holds none and no request for it is awaited.
    pub(super) fn show_full_tool_result(
        &mut self,
        session_id: &str,
        tool_id: &str,
        cx: &mut Context<Self>,
    ) {
        let host = self.chat.host_of(session_id);
        let Some(request_id) = self.chat.full_results.request(session_id, tool_id, &host) else {
            return;
        };
        self.send_to(
            &host,
            ClientMessage::GetToolResult {
                session_id: session_id.to_owned(),
                tool_id: tool_id.to_owned(),
                request_id: Some(request_id),
            },
        );
        cx.notify();
    }

    /// How chat panes draw tool calls.
    #[must_use]
    pub fn chat_mode(&self) -> ChatMode {
        self.sidebar.chat_mode()
    }

    /// The header's Compact toggle: switches every chat pane between
    /// Compact and Comfortable and saves the choice at once.
    pub fn toggle_chat_mode(&mut self, cx: &mut Context<Self>) {
        let mode = self.sidebar.chat_mode().toggled();
        if self.sidebar.set_chat_mode(mode) {
            self.save_ui();
        }
        cx.notify();
    }

    /// The rows a chat pane draws for session `session_id`'s chat in the
    /// current mode, as plain data; none while it is not loaded.
    #[must_use]
    pub fn chat_display_rows(&self, session_id: &str) -> Vec<RowShape> {
        self.chat.sessions.get(session_id).map_or_default(|chat| {
            chat::display_rows(chat.log.entries(), self.sidebar.chat_mode())
                .iter()
                .map(DisplayRow::shape)
                .collect()
        })
    }

    /// The ids of the answers in session `session_id`'s chat that draw as
    /// their turn's final reply, in id order; none while it is not loaded.
    #[must_use]
    pub fn chat_final_replies(&self, session_id: &str) -> Vec<String> {
        self.chat.sessions.get(session_id).map_or_default(|chat| {
            chat::final_replies(chat.log.entries())
                .into_iter()
                .collect()
        })
    }

    /// Whether the Compact run that starts at call `first_id` of session
    /// `session_id`'s chat is open.
    #[must_use]
    pub fn chat_run_open(&self, session_id: &str, first_id: &str) -> bool {
        self.chat
            .sessions
            .get(session_id)
            .is_some_and(|chat| chat.log.is_run_open(first_id))
    }

    /// A click on a Compact run's line opens it to its cards, or closes it;
    /// every pane on the session draws it so.
    pub fn toggle_chat_run(&mut self, session_id: &str, first_id: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.log.toggle_run(first_id);
            cx.notify();
        }
    }

    /// The command statements tool card `tool_id` of session `session_id`'s
    /// chat lists, one per line, while it is open; none while it is folded
    /// or its tool runs no shell command.
    #[must_use]
    pub fn chat_tool_lines(&self, session_id: &str, tool_id: &str) -> Vec<String> {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return Vec::new();
        };
        if !chat.log.is_expanded(tool_id) {
            return Vec::new();
        }
        match chat.log.get(tool_id) {
            Some(ChatEntry::Tool {
                name,
                summary,
                input,
                ..
            }) => shell_lines::tool_statements(name, summary, input),
            _ => Vec::new(),
        }
    }

    /// A click on a stretch's short form or closer in answer `answer_id` of
    /// session `session_id`'s chat opens it, or closes it and the stretches
    /// nested in it; every pane on the session draws it so.
    pub fn toggle_stretchtext(
        &mut self,
        session_id: &str,
        answer_id: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.log.toggle_stretchtext(answer_id, key);
            chat.refresh_docs();
            cx.notify();
        }
    }

    /// A click on a tool card or a script's line among `owner`'s rows opens
    /// or closes it.
    pub(crate) fn toggle_row_card(
        &mut self,
        owner: &RowOwnerKey,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        match owner {
            RowOwnerKey::Session(session_id) => self.toggle_chat_card(session_id, id, cx),
            RowOwnerKey::Transcript(pane_id) => {
                if let Some(transcript) = self.pane_transcript_mut(pane_id) {
                    transcript.log.toggle_expanded(id);
                    cx.notify();
                }
            }
        }
    }

    /// A click on the line of the Compact run that starts at call
    /// `first_id` among `owner`'s rows opens or closes it.
    pub(crate) fn toggle_row_run(
        &mut self,
        owner: &RowOwnerKey,
        first_id: &str,
        cx: &mut Context<Self>,
    ) {
        match owner {
            RowOwnerKey::Session(session_id) => self.toggle_chat_run(session_id, first_id, cx),
            RowOwnerKey::Transcript(pane_id) => {
                if let Some(transcript) = self.pane_transcript_mut(pane_id) {
                    transcript.log.toggle_run(first_id);
                    cx.notify();
                }
            }
        }
    }

    /// A click on a stretch's short form or closer in answer `answer_id`
    /// among `owner`'s rows opens it, or closes it and the stretches nested
    /// in it.
    pub(crate) fn toggle_row_stretch(
        &mut self,
        owner: &RowOwnerKey,
        answer_id: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        match owner {
            RowOwnerKey::Session(session_id) => {
                self.toggle_stretchtext(session_id, answer_id, key, cx);
            }
            RowOwnerKey::Transcript(pane_id) => {
                if let Some(transcript) = self.pane_transcript_mut(pane_id) {
                    transcript.log.toggle_stretchtext(answer_id, key);
                    transcript
                        .docs
                        .refresh(&transcript.log, &IssueContext::default());
                    cx.notify();
                }
            }
        }
    }

    /// The text answer `answer_id` of session `session_id`'s chat draws, a
    /// line per drawn row; none while its chat is not loaded.
    #[must_use]
    pub fn chat_answer_text(&self, session_id: &str, answer_id: &str) -> Option<String> {
        self.answer_doc(session_id, answer_id)
            .map(MdDoc::drawn_text)
    }

    /// The stretchtext links answer `answer_id` of session `session_id`'s
    /// chat draws, in order: each one's drawn text (a short form, or `‹` for
    /// a closer) and its stretch's key.
    #[must_use]
    pub fn chat_answer_stretchtext(
        &self,
        session_id: &str,
        answer_id: &str,
    ) -> Vec<(String, String)> {
        self.answer_doc(session_id, answer_id)
            .map_or_default(MdDoc::stretchtext_links)
    }

    /// The file links answer `answer_id` of session `session_id`'s desktop
    /// chat draws as links, in order: each one's path as the answer wrote it
    /// and its `#fragment` (lowercased, as a click passes it).
    #[must_use]
    pub fn chat_answer_file_links(
        &self,
        session_id: &str,
        answer_id: &str,
    ) -> Vec<(String, Option<String>)> {
        self.answer_doc(session_id, answer_id)
            .map_or_default(MdDoc::file_links)
    }

    /// Opens a file link tapped in session `session_id`'s phone chat as a
    /// tapped path: resolved as the desktop chat resolves it, then the host
    /// says whether it names a file, which the viewer opens, or a folder,
    /// which the browser opens. A `#fragment` is not passed.
    pub fn phone_chat_file_link(
        &mut self,
        session_id: &str,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = crate::link_menu_view::ChatFileLink {
            path,
            anchor: None,
            menu: false,
        };
        self.chat_file_link(session_id, link, window, cx);
    }

    /// Raises issue `identifier`, whose web address is `web_url`, tapped in
    /// session `session_id`'s phone chat: its host is asked for the issue
    /// once and its card shows as the phone's sheet, or, on a host that
    /// cannot answer, the link opens.
    pub fn phone_chat_issue_link(
        &mut self,
        session_id: &str,
        identifier: &str,
        web_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = self.chat.host_of(session_id);
        self.phone_raise_card(&host, identifier, web_url, window, cx);
    }

    fn answer_doc(&self, session_id: &str, answer_id: &str) -> Option<&MdDoc> {
        let chat = self.chat.sessions.get(session_id)?;
        chat.docs.get(answer_id).map(|answer| answer.doc.as_ref())
    }
}
