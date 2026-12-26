//! What the owner does in a chat: its keys, card answers, interrupting a turn,
//! and sending, pulling and clearing text.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use gpui::{Context, Focusable, Window};
use protocol::{ChatAnswerKind, ChatPrompt, ClientMessage, ComposerState};

use crate::chat;
use crate::chat_cards::{
    ButtonAnswer, CardKey, KeyAction, card_answer_message, key_action, needs_confirm, typed_option,
};
use crate::{RootView, new_request_id};

impl RootView {
    /// A card key pressed in a pane showing session `session_id`'s chat,
    /// before any input there reads it. A digit while the card box has the
    /// keyboard is typed into it; the digit of the option that takes typed
    /// text presses that option, as its button does; any other key goes
    /// through [`Self::chat_key`]. Returns whether the key was taken.
    pub(crate) fn chat_pane_key(
        &mut self,
        session_id: &str,
        key: CardKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return false;
        };
        let CardKey::Digit(digit) = key else {
            return self.chat_key(session_id, key, cx);
        };
        if chat.card_box_has_keyboard(window, cx) {
            return false;
        }
        let typed = chat
            .stack
            .current()
            .filter(|prompt| typed_option(prompt) == Some(digit))
            .cloned();
        if let Some(prompt) = typed {
            let now = (self.now)();
            let working = chat.composer_state.as_ref() == Some(&ComposerState::Working);
            let text = chat.composer_text(cx);
            let action = key_action(&chat.stack, chat.card_busy(), key, &text, working, now);
            if matches!(action, KeyAction::Answer(_)) {
                self.press_card(session_id, &prompt, &ButtonAnswer::TypedText, window, cx);
                cx.stop_propagation();
                return true;
            }
        }
        self.chat_key(session_id, key, cx)
    }

    /// A key the chat of session `session_id` reads before its composer:
    /// it answers the current card, sends the composer's text, interrupts a
    /// running turn (dropping an armed one-click Stop first), or is
    /// swallowed; Ctrl+Enter does nothing while a send is in flight, and Esc
    /// interrupts once per screen reading. While the waiting card is up
    /// neither reaches the session ([`Self::key_over_waiting`]). An Esc the chat would pass on
    /// drops a one-click arm (an armed Stop or draft Clear) when there is
    /// one, since the composer's own Esc binding keeps it from the window.
    /// Returns whether the key was taken.
    pub(crate) fn chat_key(
        &mut self,
        session_id: &str,
        key: CardKey,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = (self.now)();
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return false;
        };
        if key == CardKey::CtrlEnter && chat.sends.in_flight(now) {
            return true;
        }
        if matches!(key, CardKey::CtrlEnter | CardKey::Escape) && self.waiting_up(session_id, chat)
        {
            self.key_over_waiting(key, cx);
            return true;
        }
        let text = chat.composer_text(cx);
        let current = chat.stack.current().cloned();
        let working = chat.composer_state.as_ref() == Some(&ComposerState::Working);
        let held = chat.interrupt_sent;
        match key_action(&chat.stack, chat.card_busy(), key, &text, working, now) {
            KeyAction::Answer(answer) => {
                if let Some(prompt) = current {
                    self.answer_card(session_id, &prompt, answer, None, cx);
                }
            }
            KeyAction::Send => self.send_composer(session_id, cx),
            KeyAction::Interrupt => {
                if self.disarm_escape_arms() {
                    cx.notify();
                } else if !held {
                    self.interrupt_turn(session_id);
                }
            }
            KeyAction::Swallow => {}
            // The composer binds Esc to its own action, so the window's Esc
            // never sees it: a one-click arm is dropped here instead.
            KeyAction::Pass => {
                if key != CardKey::Escape || !self.disarm_escape_arms() {
                    return false;
                }
                cx.notify();
            }
        }
        cx.stop_propagation();
        true
    }

    /// Ctrl+Enter or Esc over the waiting card is swallowed, since an Esc
    /// typed into the session would cancel a prompt the chat cannot read; Esc
    /// still drops a one-click arm.
    fn key_over_waiting(&mut self, key: CardKey, cx: &mut Context<Self>) {
        if key == CardKey::Escape && self.disarm_escape_arms() {
            cx.notify();
        }
        cx.stop_propagation();
    }

    /// Sends Esc to the running turn of session `session_id` through its
    /// host, and holds Esc until the next screen reading so the agent's
    /// Rewind never opens on a second press.
    fn interrupt_turn(&mut self, session_id: &str) {
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        chat.interrupt_sent = true;
        let host = self.chat.host_of(session_id);
        self.send_to(
            &host,
            ClientMessage::SendInput {
                session_id: session_id.to_owned(),
                data_b64: B64.encode(b"\x1b"),
                automatic: false,
            },
        );
    }

    /// Sends `answer` to `prompt`, the card it was drawn or keyed for, under
    /// a new request id, unless that card is busy; a card gone since is
    /// answered all the same and the daemon refuses it. A toggle leaves the
    /// card free; any other answer makes it busy. A Rewind restore choice
    /// screen's option that restores or summarizes sends nothing on its first
    /// press, which only arms it; any other answer arms nothing. `taken`, the
    /// card box's text the answer carries, is cleared from the box and kept
    /// by its request id to give back on a refusal.
    pub(super) fn answer_card(
        &mut self,
        session_id: &str,
        prompt: &ChatPrompt,
        answer: ChatAnswerKind,
        taken: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        if chat.cards.is_busy(&prompt.id) {
            return;
        }
        let overlay = match chat.composer_state.as_ref() {
            Some(ComposerState::Overlay { name }) => Some(name.as_str()),
            _ => None,
        };
        if needs_confirm(prompt, &answer, overlay).is_some()
            && let ChatAnswerKind::Option { number } = &answer
            && !chat.cards.is_armed(&prompt.id, *number)
        {
            chat.cards.arm(&prompt.id, *number);
            cx.notify();
            return;
        }
        chat.cards.disarm();
        let request_id = new_request_id();
        let current = chat.stack.current().map(|current| current.id.clone());
        chat.cards
            .clicked(prompt, current.as_deref(), request_id.clone(), &answer);
        if let Some(text) = taken {
            chat.boxes.took(request_id.clone(), &prompt.id, text);
            chat.set_card_box_text("", cx);
        }
        let host = self.chat.host_of(session_id);
        self.send_to(
            &host,
            card_answer_message(session_id, &prompt.id, answer, Some(request_id)),
        );
        cx.notify();
    }

    /// A button of session `session_id`'s card for `prompt` was pressed in
    /// `window`: a button that takes typed text sends the card box's text,
    /// waits while a chat send is in flight, and with the box blank gives it
    /// the keyboard instead.
    pub(super) fn press_card(
        &mut self,
        session_id: &str,
        prompt: &ChatPrompt,
        answer: &ButtonAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.sessions.get(session_id) else {
            return;
        };
        let text = chat.card_box_text(cx);
        let Some(resolved) = answer.resolve(prompt, &text) else {
            if let Some(card_box) = chat.card_box.as_ref().filter(|_| answer.takes_text()) {
                card_box.input.read(cx).focus_handle(cx).focus(window, cx);
            }
            return;
        };
        if answer.takes_text() && chat.sends.in_flight((self.now)()) {
            return;
        }
        let taken = answer.takes_text().then_some(text);
        self.answer_card(session_id, prompt, resolved, taken, cx);
    }

    /// Sends `text` as session `session_id`'s chat message, tracked as the
    /// composer's Send is: its pending entry, a refusal giving it back. The
    /// composer's own text is left alone. A blank `text` and a send already
    /// in flight send nothing. Says whether the message went out.
    pub(crate) fn send_text(
        &mut self,
        session_id: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = (self.now)();
        let request_id = new_request_id();
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return false;
        };
        if chat.sends.in_flight(now) {
            return false;
        }
        let Some(msg) = chat::send_message(session_id, text, request_id.clone()) else {
            return false;
        };
        chat.sends.sent(request_id, text.to_owned(), now);
        chat.clear_armed = false;
        chat.send_error = None;
        let host = self.chat.host_of(session_id);
        self.send_to(&host, msg);
        cx.notify();
        true
    }

    /// Sends session `session_id`'s composer text, clearing the composer;
    /// a refusal puts it back. Nothing happens while a send is in flight.
    pub(crate) fn send_composer(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(text) = self
            .chat
            .sessions
            .get(session_id)
            .map(|chat| chat.composer_text(cx))
        else {
            return;
        };
        if !self.send_text(session_id, &text, cx) {
            return;
        }
        if let Some(chat) = self.chat.sessions.get(session_id) {
            chat.set_composer_text("", cx);
        }
    }

    /// Asks session `session_id`'s host for the terminal prompt box's draft,
    /// which lands in the composer when it answers. Nothing happens while
    /// a pull is awaited.
    pub(crate) fn pull_draft(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let request_id = new_request_id();
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        if chat.pull.is_pending() {
            return;
        }
        chat.pull.sent(request_id.clone());
        chat.clear_armed = false;
        chat.send_error = None;
        let host = self.chat.host_of(session_id);
        self.send_to(&host, chat::pull_draft_message(session_id, request_id));
        cx.notify();
    }

    /// Sends session `session_id`'s terminal prompt-box draft as it stands,
    /// tracked as a send with no text of ours. Nothing happens while a
    /// send is in flight.
    pub(crate) fn send_draft(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let now = (self.now)();
        let request_id = new_request_id();
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        if chat.sends.in_flight(now) {
            return;
        }
        chat.sends.sent_draft(request_id.clone(), now);
        chat.clear_armed = false;
        chat.send_error = None;
        let host = self.chat.host_of(session_id);
        self.send_to(&host, chat::send_draft_message(session_id, request_id));
        cx.notify();
    }

    /// Asks session `session_id`'s host to clear the terminal prompt box's
    /// draft, tracked so a refusal shows under the composer; a clear that
    /// emptied the box is not answered.
    pub(crate) fn clear_draft(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let request_id = new_request_id();
        let Some(chat) = self.chat.sessions.get_mut(session_id) else {
            return;
        };
        chat.clear.sent(request_id.clone());
        chat.clear_armed = false;
        chat.send_error = None;
        let host = self.chat.host_of(session_id);
        self.send_to(&host, chat::clear_draft_message(session_id, request_id));
        cx.notify();
    }

    /// Arms session `session_id`'s draft Clear, dropping any other
    /// session's, as pressing its Clear does.
    pub fn arm_draft_clear(&mut self, session_id: &str) {
        self.disarm_draft_clear();
        if let Some(chat) = self.chat.sessions.get_mut(session_id) {
            chat.clear_armed = true;
        }
    }

    /// Whether session `session_id`'s draft Clear is armed, its Confirm
    /// clear and Cancel showing.
    #[must_use]
    pub fn draft_clear_armed(&self, session_id: &str) -> bool {
        self.chat
            .sessions
            .get(session_id)
            .is_some_and(|chat| chat.clear_armed)
    }

    /// Drops an armed draft Clear whose composer line no longer offers
    /// Clear: the draft went, a pull or send took the row, or the host's
    /// connection dropped. Run after every network event, so the arm never
    /// shows again once its Clear went away.
    pub(crate) fn keep_draft_clear_arms(&mut self) {
        let gone: Vec<String> = self
            .chat
            .sessions
            .iter()
            .filter(|(session_id, chat)| {
                chat.clear_armed
                    && !self
                        .composer_line_of(session_id, chat)
                        .is_some_and(|line| line.offers_clear())
            })
            .map(|(session_id, _)| session_id.clone())
            .collect();
        for session_id in gone {
            if let Some(chat) = self.chat.sessions.get_mut(&session_id) {
                chat.clear_armed = false;
            }
        }
    }

    /// Drops every armed draft Clear; returns whether one was armed.
    pub(crate) fn disarm_draft_clear(&mut self) -> bool {
        let mut armed = false;
        for chat in self.chat.sessions.values_mut() {
            armed |= std::mem::take(&mut chat.clear_armed);
        }
        armed
    }

    /// Sends the agent's suggested next prompt `text` for session
    /// `session_id`, as the composer sends its own text but leaving that
    /// text alone. Nothing happens while a send is in flight.
    pub(crate) fn send_suggestion(&mut self, session_id: &str, text: &str, cx: &mut Context<Self>) {
        self.send_text(session_id, text, cx);
    }

    /// Puts the agent's suggested next prompt `text` into session
    /// `session_id`'s composer ahead of what is typed there, to edit; the
    /// daemon is not told.
    pub(crate) fn pull_suggestion(&mut self, session_id: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chat.sessions.get(session_id) {
            chat.give_back(text, cx);
            cx.notify();
        }
    }

    /// Types `bytes` into session `session_id` through its host, as the
    /// phone's Keys buttons and prompt sheet do.
    pub(crate) fn send_phone_input(&mut self, session_id: &str, bytes: &[u8]) {
        let host = self.chat.host_of(session_id);
        self.send_to(
            &host,
            ClientMessage::SendInput {
                session_id: session_id.to_owned(),
                data_b64: B64.encode(bytes),
                automatic: false,
            },
        );
    }
}
