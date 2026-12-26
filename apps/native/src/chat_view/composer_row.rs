//! The composer's row under a chat: its input and buttons, the quick replies,
//! the note and suggestion rows, and the model pill.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Autocapitalize, ClickEvent, Context, KeyboardKind, Keystroke, SharedString,
    TextInputAction, TextInputConfiguration, Window, div, prelude::*, px,
};

use super::tool_rows::muted_line;
use super::{BODY_PAD_X, BODY_PAD_Y, SMALL_TEXT_SIZE, SessionChat};
use crate::buttons::{ButtonSize, Layer, field_frame, outlined_button, primary_button};
use crate::chat::{ComposerLine, SuggestionChip};
use crate::chat_cards::{
    ANSWERED_ELSEWHERE, ButtonAnswer, CardKey, CardLinks, CardView, OnPress, TrayLook, WaitingView,
    prompt_card, waiting_card,
};
use crate::chat_waiting::WaitingCard;
use crate::driver_id::DriverId as _;
use crate::fonts::{self, DEFAULT_FAMILY, ui_px_at};
use crate::phone::quick_replies::{self, ReplySet};
use crate::session_menu::on_press;
use crate::ui_theme::{UiTheme, theme};
use crate::viewer_md_view::LinkRoute;
use crate::{RootView, UI_TEXT_SIZE};

/// How tall the desktop's waiting card lets its questions grow before they
/// scroll.
const WAITING_BODY_MAX: f32 = 200.0;
/// The least height of the waiting card's rows and button on the phone.
const PHONE_TOUCH_TARGET: f32 = 44.0;

/// Where a card area is drawn: its pane, the phone's own on the phone, and
/// the route its links follow.
#[derive(Clone, Copy)]
pub(super) struct CardPlace<'a> {
    pub(super) pane_id: &'a str,
    pub(super) route: LinkRoute,
}

impl RootView {
    /// The font family code is drawn in: the terminal's.
    fn mono_family(&self) -> SharedString {
        let family = self.sidebar.ui_state().terminal_font.family.as_deref();
        SharedString::from(family.unwrap_or(DEFAULT_FAMILY).to_owned())
    }

    /// `waiting` drawn for the desktop chat, its questions scrolling past
    /// [`WAITING_BODY_MAX`] so its button stays in the pane, or for the
    /// phone, whose sheet scrolls the whole card. Its button runs
    /// `to_terminal`.
    fn waiting_card_element(
        &self,
        waiting: &WaitingCard,
        place: CardPlace<'_>,
        to_terminal: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let on_phone = place.route == LinkRoute::Phone;
        let t = theme(cx);
        let view = WaitingView {
            look: TrayLook {
                offset: fonts::ui_text_size(cx),
                shift: fonts::ui_weight_shift(cx),
                prefix: "chat-waiting",
                min_height: if on_phone { PHONE_TOUCH_TARGET } else { 0.0 },
                theme: &t,
            },
            ask: &waiting.ask,
            mono: self.mono_family(),
            body_id: format!(
                "chat-waiting-body-{}-{}",
                place.pane_id, waiting.ask.session_id
            ),
            max_body: (!on_phone).then_some(WAITING_BODY_MAX),
        };
        waiting_card(&view, to_terminal)
    }

    /// [`Self::card_area`] drawn at `place`: a desktop chat's, or the
    /// phone's. The waiting card's button runs `to_terminal`;
    /// while that card is up no "Answered elsewhere" line shows, since the
    /// session still waits.
    pub(super) fn card_area_on(
        &self,
        session_id: &str,
        chat: &SessionChat,
        place: CardPlace<'_>,
        to_terminal: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        let waiting = self
            .waiting_card_of(session_id, chat)
            .map(|waiting| self.waiting_card_element(&waiting, place, to_terminal, cx));
        let elsewhere = (waiting.is_none() && chat.cards.answered_elsewhere()).then(|| {
            muted_line(offset, ANSWERED_ELSEWHERE.to_owned(), &t)
                .driver_id(|| "chat-answered-elsewhere".to_owned())
        });
        let agent = self.agent_label(session_id);
        let card = chat.stack.current().map(|prompt| {
            let view = CardView {
                prompt,
                agent: &agent,
                busy: chat.cards.is_busy(&prompt.id),
                refusal: chat.cards.refusal(&prompt.id),
                ghosts: chat.stack.ghosts().len(),
                text_box: chat.card_box.as_ref().map(|card_box| &card_box.input),
                armed: chat.cards.armed_for(&prompt.id),
                links: CardLinks {
                    session_id,
                    route: place.route,
                },
                mono: self.mono_family(),
            };
            let id = session_id.to_owned();
            let drawn = prompt.clone();
            let on_press: OnPress =
                Rc::new(cx.listener(move |this, answer: &ButtonAnswer, window, cx| {
                    this.press_card(&id, &drawn, answer, window, cx);
                }));
            prompt_card(
                offset,
                crate::fonts::ui_weight_shift(cx),
                &view,
                &on_press,
                &t,
            )
        });
        let card = card.or(waiting);
        if elsewhere.is_none() && card.is_none() {
            return None;
        }
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .px(px(BODY_PAD_X))
                .pb(px(6.0))
                .children(elsewhere)
                .children(card)
                .into_any_element(),
        )
    }

    /// Session `session_id`'s composer row: the note saying why it cannot
    /// send (with the draft's Pull and Send where the host offers them),
    /// the agent's suggested next prompt as a chip, the input (tagged
    /// `chat-composer`) with Send (`chat-send`), disabled while a card is
    /// up since a card's typed answers go in its own box, the Quick replies
    /// under it (`chat-quick`), and the daemon's reason for refusing the
    /// last send (`chat-composer-error`). Without a connection the input is
    /// disabled.
    pub(crate) fn composer_row(
        &self,
        session_id: &str,
        chat: &SessionChat,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let composer = chat.composer.as_ref()?;
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        let line = self.composer_line_of(session_id, chat);
        let disabled = composer_line_disables(line.as_ref());
        let armed = chat.clear_armed;
        let note = line.map(|line| Self::composer_note_row(session_id, &line, armed, cx));
        let chip = self
            .suggestion_chip_of(session_id, chat)
            .map(|chip| Self::suggestion_chip_row(session_id, &chip, !disabled, cx));
        let text = composer.input.read(cx).text().to_owned();
        let field = field_frame(false, Layer::Base, &t)
            .driver_id(|| "chat-composer".to_owned())
            .flex_1()
            .min_w(px(0.0))
            .py(px(6.0))
            .when(disabled, |field| field.opacity(DISABLED_OPACITY))
            .when(!disabled, |field| field.child(composer.input.clone()));
        let enabled = self.send_enabled(session_id, chat, &text);
        let quick = self.quick_row(session_id, chat, cx);
        let popup = (!disabled)
            .then(|| Self::completion_popup(session_id, composer, cx))
            .flatten();
        let id = session_id.to_owned();
        let send = primary_button(
            offset,
            crate::fonts::ui_weight_shift(cx),
            "chat-send",
            ButtonSize::Compact,
            enabled,
            Layer::Base,
            &t,
        )
        .child("Send")
        .when(enabled, |send| {
            send.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.send_composer(&id, cx);
            }))
        });
        let attach = Self::attach_button(session_id, !disabled, &t, cx);
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .px(px(BODY_PAD_X))
                .pt(px(6.0))
                .pb(px(BODY_PAD_Y))
                .text_size(ui_px_at(offset, UI_TEXT_SIZE))
                .children(note)
                .children(chip)
                .children(popup)
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(field)
                        .child(attach)
                        .child(send),
                )
                .children(quick)
                .children(chat.send_error.clone().map(|reason| {
                    div()
                        .driver_id(|| "chat-composer-error".to_owned())
                        .text_size(ui_px_at(offset, SMALL_TEXT_SIZE))
                        .text_color(gpui::rgb(t.danger))
                        .child(reason)
                }))
                .into_any_element(),
        )
    }

    /// Session `session_id`'s Quick reply row under the composer field
    /// (`chat-quick`): the model pill (`chat-model`) first, a button sending
    /// the agent's model switch command when the agent names one and
    /// read-only otherwise, then the agent
    /// reply set's groups in order, a gap between groups, every reply a chip
    /// (`chat-quick-{group}-{reply}`) sending its own text as a chat message
    /// and leaving the composer's text alone. A chip is live whenever
    /// `chat`'s composer could send that reply's text: no disabling note, no
    /// send in flight and no card up. None when neither a model nor a reply
    /// is known.
    fn quick_row(
        &self,
        session_id: &str,
        chat: &SessionChat,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        let shift = crate::fonts::ui_weight_shift(cx);
        let saved = &self.sidebar.ui_state().phone_agent_replies;
        let groups = quick_replies::groups(saved.as_deref(), ReplySet::Agent);
        let pill = chat.pill_text().map(|label| match &chat.switch_command {
            Some(command) => {
                let id = session_id.to_owned();
                let command = command.clone();
                let enabled = self.send_enabled(session_id, chat, &command);
                outlined_button(
                    offset,
                    shift,
                    "chat-model",
                    ButtonSize::Quick,
                    enabled,
                    Layer::Base,
                    &t,
                )
                .child(label)
                .when(enabled, |pill| {
                    pill.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.send_text(&id, &command, cx);
                    }))
                })
                .into_any_element()
            }
            None => model_pill(offset, &label, &t),
        });
        if groups.iter().all(|group| group.replies.is_empty()) && pill.is_none() {
            return None;
        }
        let mut row = div()
            .driver_id(|| "chat-quick".to_owned())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(QUICK_GROUP_GAP))
            .children(pill);
        for (group_index, group) in groups
            .iter()
            .enumerate()
            .filter(|(_, group)| !group.replies.is_empty())
        {
            let mut section = div()
                .driver_id(move || format!("chat-quick-group-{group_index}"))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(QUICK_CHIP_GAP));
            for (reply_index, text) in group.replies.iter().enumerate() {
                let id = session_id.to_owned();
                let reply = text.clone();
                let enabled = self.send_enabled(session_id, chat, text);
                let selector = format!("chat-quick-{group_index}-{reply_index}");
                section = section.child(
                    outlined_button(
                        offset,
                        shift,
                        &selector,
                        ButtonSize::Quick,
                        enabled,
                        Layer::Base,
                        &t,
                    )
                    .child(text.clone())
                    .when(enabled, |chip| {
                        chip.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.send_text(&id, &reply, cx);
                        }))
                    }),
                );
            }
            row = row.child(section);
        }
        Some(row.into_any_element())
    }

    /// The composer's note row (`chat-composer-note`): `line`'s text, and
    /// for a draft the host can pull or send, Pull (`chat-draft-pull`) and
    /// Send (`chat-draft-send`) beside it, then the draft's Clear where the
    /// host offers it (see [`Self::draft_clear_controls`]; `armed` once
    /// pressed).
    fn composer_note_row(
        session_id: &str,
        line: &ComposerLine,
        armed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        if !line.has_draft_actions() {
            return muted_line(offset, line.text(), &t)
                .driver_id(|| "chat-composer-note".to_owned())
                .into_any_element();
        }
        // One line beside the buttons, cut with `…` when the row is narrow.
        let note = div()
            .flex_1()
            .min_w(px(0.0))
            .text_size(ui_px_at(offset, SMALL_TEXT_SIZE))
            .text_color(gpui::rgb(t.muted))
            .child(crate::ellipsis::truncating(
                "chat-composer-note",
                gpui::StyledText::new(line.text()),
            ))
            .driver_id(|| "chat-composer-note".to_owned());
        let shift = crate::fonts::ui_weight_shift(cx);
        let (pull_id, send_id) = (session_id.to_owned(), session_id.to_owned());
        let pull = outlined_button(
            offset,
            shift,
            "chat-draft-pull",
            ButtonSize::Compact,
            true,
            Layer::Base,
            &t,
        )
        .child("Pull")
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.pull_draft(&pull_id, cx);
        }));
        let send = outlined_button(
            offset,
            shift,
            "chat-draft-send",
            ButtonSize::Compact,
            true,
            Layer::Base,
            &t,
        )
        .child("Send")
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.send_draft(&send_id, cx);
        }));
        let clear = if line.offers_clear() {
            Self::draft_clear_controls(session_id, armed, cx)
        } else {
            Vec::new()
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(note)
            .child(pull)
            .child(send)
            .children(clear)
            .into_any_element()
    }

    /// The draft's Clear (`chat-draft-clear`), or once pressed (`armed`) its
    /// Confirm clear (`chat-draft-clear-confirm`) in the danger colour and
    /// Cancel (`chat-draft-clear-cancel`). They act on the press, which then
    /// goes no further, so the window's press elsewhere does not disarm them.
    fn draft_clear_controls(
        session_id: &str,
        armed: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        let shift = crate::fonts::ui_weight_shift(cx);
        let compact = |selector: &str| {
            outlined_button(
                offset,
                shift,
                selector,
                ButtonSize::Compact,
                true,
                Layer::Base,
                &t,
            )
        };
        let id = session_id.to_owned();
        if !armed {
            let clear = compact("chat-draft-clear").child("Clear");
            return vec![
                on_press(clear, cx, move |this, _, _| this.arm_draft_clear(&id)).into_any_element(),
            ];
        }
        let confirm = compact("chat-draft-clear-confirm")
            .text_color(gpui::rgb(t.danger))
            .child("Confirm clear");
        let cancel = compact("chat-draft-clear-cancel").child("Cancel");
        vec![
            on_press(confirm, cx, move |this, _, cx| this.clear_draft(&id, cx)).into_any_element(),
            on_press(cancel, cx, |this, _, _| {
                this.disarm_draft_clear();
            })
            .into_any_element(),
        ]
    }

    /// The agent's suggested next prompt above the composer
    /// (`chat-suggestion`): its text, and unless it was cut, Send
    /// (`chat-suggestion-send`) and Pull (`chat-suggestion-pull`), live
    /// while `enabled`.
    fn suggestion_chip_row(
        session_id: &str,
        chip: &SuggestionChip<'_>,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (offset, t) = (fonts::ui_text_size(cx), theme(cx));
        let shift = crate::fonts::ui_weight_shift(cx);
        let text = muted_line(offset, chip.text.to_owned(), &t)
            .flex_1()
            .min_w(px(0.0));
        let row = field_frame(false, Layer::Base, &t)
            .driver_id(|| "chat-suggestion".to_owned())
            .flex()
            .items_center()
            .gap(px(8.0))
            .py(px(4.0))
            .child(text);
        if !chip.actions {
            return row.into_any_element();
        }
        let button = |selector: &str, label: &'static str| {
            outlined_button(
                offset,
                shift,
                selector,
                ButtonSize::Compact,
                enabled,
                Layer::Base,
                &t,
            )
            .child(label)
        };
        let (send_id, pull_id) = (session_id.to_owned(), session_id.to_owned());
        let (send_text, pull_text) = (chip.text.to_owned(), chip.text.to_owned());
        let send = button("chat-suggestion-send", "Send").when(enabled, |send| {
            send.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.send_suggestion(&send_id, &send_text, cx);
            }))
        });
        let pull = button("chat-suggestion-pull", "Pull").when(enabled, |pull| {
            pull.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.pull_suggestion(&pull_id, &pull_text, cx);
            }))
        });
        row.child(send).child(pull).into_any_element()
    }
}

/// How a disabled composer is dimmed.
const DISABLED_OPACITY: f32 = 0.5;

/// The gap between the composer's Quick reply groups, and between the chips
/// of one group.
const QUICK_GROUP_GAP: f32 = 8.0;
const QUICK_CHIP_GAP: f32 = 4.0;

/// The model pill's least height, side padding and label size, in px: a
/// Quick reply chip's, which is a quick button's.
const MODEL_PILL_HEIGHT: f32 = 28.0;
const MODEL_PILL_PAD_X: f32 = 7.0;
const MODEL_PILL_TEXT_SIZE: f32 = 11.0;

/// The chat's model pill: its label, read-only, muted and chip-sized, at
/// the start of the composer's Quick replies line.
fn model_pill(offset: i8, label: &str, t: &UiTheme) -> AnyElement {
    div()
        .driver_id(|| "chat-model".to_owned())
        .flex_none()
        .flex()
        .items_center()
        .h(ui_px_at(offset, MODEL_PILL_HEIGHT))
        .px(px(MODEL_PILL_PAD_X))
        .rounded(px(ButtonSize::Quick.radius()))
        .border_1()
        .border_color(gpui::rgb(t.line_strong))
        .text_size(ui_px_at(offset, MODEL_PILL_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .child(label.to_owned())
        .into_any_element()
}

/// Whether the composer's note row `line` disables the composer, and with
/// it the suggestion chip's Send and Pull.
pub(crate) fn composer_line_disables(line: Option<&ComposerLine>) -> bool {
    matches!(line, Some(ComposerLine::Note(note)) if note.disables())
}

/// The soft keyboard the phone's composer asks for: a plain Return as its
/// action key, which breaks the line (Send is the composer's button), with
/// autocorrect and sentence autocapitalization on. Word suggestions
/// stay off: the platform's inline predictions arrive as marked text, which
/// a Send could carry.
pub(super) fn phone_composer_configuration() -> TextInputConfiguration {
    TextInputConfiguration {
        autocorrect: true,
        suggestions: false,
        autocapitalize: Autocapitalize::Sentences,
        input_action: TextInputAction::Enter,
        keyboard: KeyboardKind::Text,
    }
}

/// The card key `keystroke` is, when the chat reads it before its
/// composer: a bare digit, or Ctrl+Shift+Enter. Ctrl+Enter and Esc reach
/// the chat through the composer's own Submit and Cancel.
pub(crate) fn card_key(keystroke: &Keystroke) -> Option<CardKey> {
    let mods = &keystroke.modifiers;
    if keystroke.key == "enter" && mods.control && mods.shift && !mods.alt && !mods.platform {
        return Some(CardKey::CtrlShiftEnter);
    }
    if mods.control || mods.alt || mods.shift || mods.platform || mods.function {
        return None;
    }
    let mut chars = keystroke.key.chars();
    let digit = chars.next()?.to_digit(10)?;
    chars.next().is_none().then_some(CardKey::Digit(digit))
}
