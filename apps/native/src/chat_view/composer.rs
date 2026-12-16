//! The composer's and the card text box's making and events, and the composer's
//! completion popup with its file searches and command catalog.

use gpui::{AnyElement, ClickEvent, Context, ElementId, Focusable, Window, div, prelude::*, px};
use protocol::{
    CatalogEntry, ChatPromptKind, ClientMessage, FEATURE_CHAT_CATALOG, FEATURE_FILE_SEARCH,
    FileMatch,
};

use super::composer_row::phone_composer_configuration;
use super::{
    COMPLETION_TRIGGERS, COMPOSER_MAX_ROWS, COMPOSER_MIN_ROWS, COMPOSER_PLACEHOLDER, CardBox,
    Composer, PHONE_COMPOSER_MAX_ROWS, PHONE_COMPOSER_MIN_ROWS, PHONE_COMPOSER_PLACEHOLDER,
};
use crate::chat::{
    self, COMMAND_TRIGGER, CommandCatalog, FILE_SEARCH_LIMIT, FILE_TRIGGER, FileSearch,
};
use crate::chat_cards::{CardKey, box_placeholder};
use crate::completion::{self, CompletionItem, CompletionState};
use crate::driver_id::DriverId as _;
use crate::fonts;
use crate::session_menu::popover_frame;
use crate::text_input::{CompletionEvent, ImagePasted, TextChanged, TextInput, TextInputEvent};
use crate::ui_theme::theme;
use crate::{RootView, new_request_id};

impl RootView {
    /// Makes session `session_id`'s composer once its chat has loaded:
    /// Ctrl+Enter and Esc in it go through [`Self::chat_key`], and every edit
    /// repaints the buttons beside it. The phone's sessions build it with the
    /// phone's values: its own placeholder, one to five rows and a plain
    /// Return as the soft keyboard's action key.
    pub(super) fn ensure_composer(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let wanted = self
            .chat
            .sessions
            .get(session_id)
            .is_some_and(|chat| !chat.is_loading() && chat.composer.is_none());
        if !wanted {
            return;
        }
        let draft = self.chat.drafts.remove(session_id).unwrap_or_default();
        let phone = self
            .chat
            .phone
            .as_ref()
            .is_some_and(|(_, id)| id == session_id);
        let input = cx.new(|cx| {
            let mut input = if phone {
                let mut input = TextInput::multi_line("", PHONE_COMPOSER_PLACEHOLDER, cx)
                    .with_rows(PHONE_COMPOSER_MIN_ROWS, PHONE_COMPOSER_MAX_ROWS)
                    .with_completion_triggers(COMPLETION_TRIGGERS)
                    .with_touch_editing();
                input.set_text_input_configuration(phone_composer_configuration(), cx);
                input
            } else {
                TextInput::multi_line("", COMPOSER_PLACEHOLDER, cx)
                    .with_rows(COMPOSER_MIN_ROWS, COMPOSER_MAX_ROWS)
                    .with_completion_triggers(COMPLETION_TRIGGERS)
                    .with_image_paste()
            };
            input.set_text(draft, cx);
            input
        });
        let id = session_id.to_owned();
        let keys = cx.subscribe(&input, move |this, _, event: &TextInputEvent, cx| {
            let key = match event {
                TextInputEvent::Submit => CardKey::CtrlEnter,
                TextInputEvent::Cancel => CardKey::Escape,
            };
            this.chat_key(&id, key, cx);
        });
        let edits = cx.subscribe(&input, |_, _, _: &TextChanged, cx| cx.notify());
        let id = session_id.to_owned();
        let completions = cx.subscribe(&input, move |this, _, event: &CompletionEvent, cx| {
            this.on_completion_event(&id, event, cx);
        });
        let id = session_id.to_owned();
        let images = cx.subscribe(&input, move |this, _, event: &ImagePasted, cx| {
            this.on_chat_paste_image(&id, &event.name, &event.bytes, cx);
        });
        // The draft's set_text told its token before these subscriptions
        // were active, so the input's own token is folded as if it had just
        // changed.
        let token = input.read(cx).completion_token().cloned();
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.composer = Some(Composer {
                input,
                completion: CompletionState::default(),
                tap_only: phone,
                files: FileSearch::default(),
                file_timer: None,
                commands: CommandCatalog::default(),
                _subscriptions: [keys, edits, completions, images],
            });
        }
        if let Some(token) = token {
            self.on_completion_event(session_id, &CompletionEvent::TokenChanged(token), cx);
        }
    }

    /// Whether session `session_id`'s host offers file search.
    fn file_searchable(&self, session_id: &str) -> bool {
        self.conn_of(&self.chat.host_of(session_id))
            .is_some_and(|conn| conn.supports(FEATURE_FILE_SEARCH))
    }

    /// Folds a token change or clear from session `session_id`'s composer
    /// into its file search; any other event leaves it alone.
    fn fold_file_token(
        &mut self,
        session_id: &str,
        event: &CompletionEvent,
        cx: &mut Context<Self>,
    ) {
        let token = match event {
            CompletionEvent::TokenChanged(token) => Some(token),
            CompletionEvent::TokenCleared => None,
            _ => return,
        };
        let searchable = self.file_searchable(session_id);
        if let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        {
            composer.follow_file_token(session_id, token, searchable, cx);
        }
    }

    /// Whether session `session_id`'s host offers its command catalog.
    fn catalog_offered(&self, session_id: &str) -> bool {
        self.conn_of(&self.chat.host_of(session_id))
            .is_some_and(|conn| conn.supports(FEATURE_CHAT_CATALOG))
    }

    /// Folds a token change or clear from session `session_id`'s composer
    /// into its command catalog, sending the one `ListCatalog` a first `/`
    /// token on a host that offers it asks for; any other event leaves it
    /// alone.
    fn fold_command_token(&mut self, session_id: &str, event: &CompletionEvent) {
        let token = match event {
            CompletionEvent::TokenChanged(token) => Some(token),
            CompletionEvent::TokenCleared => None,
            _ => return,
        };
        let offered = self.catalog_offered(session_id);
        let Some(request_id) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
            .and_then(|composer| composer.follow_command_token(token, offered))
        else {
            return;
        };
        let host = self.chat.host_of(session_id);
        self.send_to(
            &host,
            ClientMessage::ListCatalog {
                session_id: session_id.to_owned(),
                request_id: Some(request_id),
            },
        );
    }

    /// Folds what session `session_id`'s composer told of its completion
    /// token or the popup's keys into its [`CompletionState`]: Up and Down
    /// move the selection, Tab and Enter (`Accept`) put the pick in place of
    /// the token, Esc (`Close`) shuts the popup for this token.
    fn on_completion_event(
        &mut self,
        session_id: &str,
        event: &CompletionEvent,
        cx: &mut Context<Self>,
    ) {
        self.fold_file_token(session_id, event, cx);
        self.fold_command_token(session_id, event);
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        else {
            return;
        };
        let state = &mut composer.completion;
        match event {
            CompletionEvent::TokenChanged(token) => state.token_changed(token.clone()),
            CompletionEvent::TokenCleared => state.token_cleared(),
            CompletionEvent::Up => state.select_previous(),
            CompletionEvent::Down => state.select_next(),
            CompletionEvent::Close => state.dismiss(),
            CompletionEvent::Accept => {
                if let Some((range, insert)) = state.pick() {
                    composer
                        .input
                        .update(cx, |input, cx| input.accept_completion(&range, &insert, cx));
                }
            }
        }
        composer.sync_completion(cx);
        cx.notify();
    }

    /// A click on row `index` of session `session_id`'s completion popup:
    /// it accepts that row and gives the composer the keyboard back.
    fn click_completion(
        &mut self,
        session_id: &str,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        else {
            return;
        };
        composer.completion.select(index);
        let input = composer.input.clone();
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.on_completion_event(session_id, &CompletionEvent::Accept, cx);
    }

    /// A tap on row `index` of session `session_id`'s completion strip: it
    /// accepts that row and leaves the keyboard as it is, so the phone's
    /// field keeps its focus and the keyboard neither rises nor lowers.
    pub(crate) fn tap_completion(
        &mut self,
        session_id: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        else {
            return;
        };
        composer.completion.select(index);
        self.on_completion_event(session_id, &CompletionEvent::Accept, cx);
    }

    /// Offers `items` in session `session_id`'s completion popup, the first
    /// selected; the popup shows them while the composer's caret sits in a
    /// `/` or `@` token. The specs give it a fixed list; the session's
    /// commands and files feed it from their own answers. Nothing happens
    /// before the composer is made.
    pub fn set_chat_completion_items(
        &mut self,
        session_id: &str,
        items: Vec<CompletionItem>,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        else {
            return;
        };
        composer.completion.set_items(items);
        composer.files.items_given();
        composer.commands.items_given();
        composer.sync_completion(cx);
        cx.notify();
    }

    /// The debounce timer of session `session_id`'s file search fired: while
    /// its `generation` is current, the caret sits in an `@` token and the
    /// session's host still offers file search, the token's query goes to
    /// that host, and its request id is the one an answer must carry.
    pub(super) fn send_file_search(&mut self, session_id: &str, generation: u64) {
        if !self.file_searchable(session_id) {
            return;
        }
        let host = self.chat.host_of(session_id);
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
            .filter(|composer| composer.files.is_current(generation))
        else {
            return;
        };
        let Some(query) = composer
            .completion
            .token()
            .filter(|token| token.trigger == FILE_TRIGGER)
            .map(|token| token.query.clone())
        else {
            return;
        };
        let request_id = new_request_id();
        composer.files.sent(request_id.clone());
        self.send_to(
            &host,
            ClientMessage::SearchFiles {
                session_id: session_id.to_owned(),
                query,
                limit: Some(FILE_SEARCH_LIMIT),
                request_id: Some(request_id),
            },
        );
    }

    /// A `FileMatches` answering session `session_id`'s pending file search
    /// while the caret is still in its `@` token: its matches, in the
    /// daemon's order, become the popup's rows. Any other is dropped.
    pub(super) fn on_file_matches(
        &mut self,
        session_id: &str,
        matches: Vec<FileMatch>,
        request_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        else {
            tracing::debug!(%session_id, "file matches for a chat with no composer: dropped");
            return;
        };
        if !composer.files.answered(request_id) {
            tracing::debug!(%session_id, "file matches for no pending search: dropped");
            return;
        }
        let items = matches
            .into_iter()
            .map(|file| CompletionItem::new(file.path, file.reference))
            .collect();
        composer.completion.set_items(items);
        composer.sync_completion(cx);
        cx.notify();
    }

    /// A `Catalog` answering session `session_id`'s pending catalog request:
    /// its entries are cached for the composer's `/` tokens, and while the
    /// caret sits in one, those matching its query become the popup's rows.
    /// Any other is dropped.
    pub(super) fn on_catalog(
        &mut self,
        session_id: &str,
        entries: Vec<CatalogEntry>,
        request_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self
            .chat
            .sessions
            .get_mut(session_id)
            .and_then(|chat| chat.composer.as_mut())
        else {
            tracing::debug!(%session_id, "command catalog for a chat with no composer: dropped");
            return;
        };
        let count = entries.len();
        if !composer.commands.answered(request_id, entries) {
            tracing::debug!(%session_id, "command catalog for no pending request: dropped");
            return;
        }
        tracing::debug!(%session_id, count, "command catalog cached for the composer");
        let query = composer
            .completion
            .token()
            .filter(|token| token.trigger == COMMAND_TRIGGER)
            .map(|token| token.query.clone());
        let Some(rows) = query.and_then(|query| composer.commands.rows_for(&query)) else {
            return;
        };
        composer.completion.set_items(rows);
        composer.sync_completion(cx);
        cx.notify();
    }

    /// Session `session_id`'s completion popup while it shows: its rows'
    /// labels and the selected row.
    #[must_use]
    pub fn chat_completion(&self, session_id: &str) -> Option<(Vec<String>, usize)> {
        let composer = self.chat.sessions.get(session_id)?.composer.as_ref()?;
        let state = &composer.completion;
        state.is_open().then(|| {
            let labels = state.items().iter().map(|item| item.label.clone());
            (labels.collect(), state.selected())
        })
    }

    /// Session `session_id`'s completion while it shows, as the phone's strip
    /// lists it: each item's short chip text, in the popup's order.
    #[must_use]
    pub fn chat_completion_chips(&self, session_id: &str) -> Option<Vec<String>> {
        let composer = self.chat.sessions.get(session_id)?.composer.as_ref()?;
        let state = &composer.completion;
        state
            .is_open()
            .then(|| state.items().iter().map(CompletionItem::chip).collect())
    }

    /// Session `session_id`'s completion popup above the composer field
    /// (`chat-completion`), while it is open: at most
    /// [`completion::MAX_ROWS`] rows (`chat-completion-{i}`), the selected
    /// one filled, a click accepting its row.
    pub(super) fn completion_popup(
        session_id: &str,
        composer: &Composer,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = &composer.completion;
        if !state.is_open() {
            return None;
        }
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        let mut popup = popover_frame(offset, "chat-completion", &t)
            .flex()
            .flex_col()
            .py(px(4.0));
        for index in completion::visible_rows(state.items().len(), state.selected()) {
            let Some(item) = state.items().get(index) else {
                continue;
            };
            let selected = index == state.selected();
            let id = session_id.to_owned();
            let hover = t.popover_hover;
            popup = popup.child(
                div()
                    .id(ElementId::Name(format!("chat-completion-{index}").into()))
                    .driver_id(move || format!("chat-completion-{index}"))
                    .px(px(10.0))
                    .py(px(3.0))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(gpui::rgb(t.selected_bg)))
                    .when(!selected, |row| {
                        row.hover(move |style| style.bg(gpui::rgb(hover)))
                    })
                    .child(item.label.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.click_completion(&id, index, window, cx);
                    })),
            );
        }
        Some(popup.into_any_element())
    }

    /// Gives session `session_id`'s current card its own empty text box
    /// when the card changed and has an option that takes typed text: the
    /// same card shown again keeps its box, a card without such an option
    /// has none. Enter in the box sends it through
    /// [`Self::submit_card_box`]; Esc gives the keyboard to the composer.
    pub(super) fn ensure_card_box(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let agent = self.agent_label(session_id);
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        if chat.is_loading() {
            return;
        }
        let prompt = chat.stack.current();
        if !chat.boxes.show_card(prompt) {
            return;
        }
        chat.card_box = None;
        let Some(placeholder) = prompt.and_then(|prompt| box_placeholder(prompt, &agent)) else {
            return;
        };
        let input = cx.new(|cx| TextInput::new("", placeholder, cx));
        let id = session_id.to_owned();
        let keys = cx.subscribe(
            &input,
            move |this, _, event: &TextInputEvent, cx| match event {
                TextInputEvent::Submit => this.submit_card_box(&id, cx),
                TextInputEvent::Cancel => this.leave_card_box(&id, cx),
            },
        );
        let edits = cx.subscribe(&input, |_, _, _: &TextChanged, cx| cx.notify());
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.card_box = Some(CardBox {
                input,
                _subscriptions: [keys, edits],
            });
        }
    }

    /// Enter in session `session_id`'s card box: its text denies a
    /// permission card with the text alongside, and answers any other card
    /// as the user's own answer; a blank box sends nothing, and nothing is
    /// sent while a chat send is in flight.
    fn submit_card_box(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return;
        };
        if chat.sends.in_flight((self.now)()) {
            return;
        }
        let Some(prompt) = chat.stack.current().cloned() else {
            return;
        };
        let text = chat.card_box_text(cx);
        let answer = if prompt.kind == ChatPromptKind::Permission {
            chat::deny_with_text(&prompt, &text)
        } else {
            chat::type_something_answer(&text)
        };
        if let Some(answer) = answer {
            self.answer_card(session_id, &prompt, answer, Some(text), cx);
        }
    }

    /// Esc in session `session_id`'s card box: the composer takes the
    /// keyboard in the window the box had it in, and nothing is sent.
    fn leave_card_box(&self, session_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return;
        };
        let (Some(card_box), Some(composer)) = (&chat.card_box, &chat.composer) else {
            return;
        };
        let from = card_box.input.read(cx).focus_handle(cx);
        let to = composer.input.read(cx).focus_handle(cx);
        cx.defer(move |cx| {
            for handle in cx.windows() {
                let moved = handle.update(cx, |_, window, cx| {
                    if from.is_focused(window) {
                        to.focus(window, cx);
                    }
                });
                if let Err(err) = moved {
                    tracing::debug!("moving the keyboard from a card box: {err:#}");
                }
            }
        });
    }
}
