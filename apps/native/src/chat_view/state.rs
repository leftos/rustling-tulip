//! What a loaded chat and the chat panes do with their state: folding the
//! daemon's chat messages, refusals, drafts and reloads, and the wall clock the
//! running-work strips read.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Instant;

use chrono::{DateTime, TimeDelta, Utc};
use gpui::{App, Context, Focusable, Window};
use protocol::{ChatEntry, ChatPrompt, ChatScreen, ComposerState, DaemonMessage};

use super::{ChatPanes, ChatRefusal, SessionChat};
use crate::RootView;
use crate::chat::{
    self, ChatLoads, ChatLog, DraftClear, DraftPull, PaneView, PaneViews, RunningWork, SendTracker,
};
use crate::chat_cards::{CardState, GiveBack, restored_box_text};
use crate::chat_full_result::FullResults;
use crate::chat_tail::ChatTails;
use crate::chat_waiting::{ChatNow, WaitingCard};
use crate::links::IssueContext;
use crate::summary::SummaryLog;
use crate::target::HostKey;

impl SessionChat {
    /// The chat's rows.
    pub(crate) fn log(&self) -> &ChatLog {
        &self.log
    }

    /// Whether the reply to this chat's load is still awaited with no rows
    /// to show: a stale chat shows its old rows while it reloads.
    pub(crate) fn is_loading(&self) -> bool {
        self.request.is_some() && !self.stale
    }

    /// The host's connection was replaced: the chat keeps its rows, its
    /// composer and its card box until the reload replaces them, and
    /// forgets every request and mark the old connection held, so no dead
    /// send holds Send back, and the running compaction, so it does not
    /// count up for ever.
    fn mark_stale(&mut self) {
        self.stale = true;
        self.request = None;
        self.sends = SendTracker::default();
        self.cards = CardState::default();
        self.boxes.forget_requests(self.stack.current());
        self.pull = DraftPull::default();
        self.clear = DraftClear::default();
        self.clear_armed = false;
        self.interrupt_sent = false;
        self.work.drop_compaction();
        if let Some(composer) = self.composer.as_mut() {
            composer.forget_requests();
        }
    }

    /// The work running beside the chat.
    pub(crate) fn work(&self) -> &RunningWork {
        &self.work
    }

    /// The label the chat's model pill shows: the model's label, else its
    /// id; none while no model is known.
    pub(super) fn model_label(&self) -> Option<&str> {
        self.label.as_deref().or(self.model.as_deref())
    }

    /// The text the chat's model pill shows: the model's label, followed by
    /// the effort the main agent answered with when it named one; none while
    /// no model is known.
    pub(super) fn pill_text(&self) -> Option<String> {
        let label = self.model_label()?;
        match self.effort.as_deref() {
            Some(effort) if !effort.is_empty() => Some(format!("{label} · {effort}")),
            _ => Some(label.to_owned()),
        }
    }

    /// The composer's text, empty before the composer is made.
    pub(super) fn composer_text(&self, cx: &App) -> String {
        self.composer
            .as_ref()
            .map_or_default(|composer| composer.input.read(cx).text().to_owned())
    }

    /// Puts `text` in the composer, the caret at its end.
    pub(super) fn set_composer_text(&self, text: &str, cx: &mut App) {
        if let Some(composer) = &self.composer {
            let text = text.to_owned();
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    /// Gives a refused send's or answer's `text` back to the composer,
    /// before whatever was typed since.
    pub(super) fn give_back(&self, text: &str, cx: &mut App) {
        let current = self.composer_text(cx);
        self.set_composer_text(&chat::restored_text(text, &current), cx);
    }

    /// The daemon refused `request_id` with `message`: what it ends of this
    /// chat's sends, card answers and draft pull; none when it ends none.
    pub(super) fn take_refusal(&mut self, request_id: &str, message: &str) -> Option<ChatRefusal> {
        let refusal = ChatRefusal {
            text: self.sends.refused(request_id),
            boxed: self.boxes.refused(request_id),
            card: self.cards.refused(request_id, message),
            pull: self.pull.answered(Some(request_id)),
            clear: self.clear.refused(request_id),
        };
        refusal.is_ours().then_some(refusal)
    }

    /// Settles `refusal`: box text a card answer took goes back to the card
    /// box while its card is up, and sent text goes back to the composer
    /// before what was typed since, with `message` under it. A draft sent
    /// as it stands gives back no text, so the composer and its caret stay
    /// as they are; it, a refused pull and a refused clear still show
    /// `message`.
    pub(super) fn settle_refusal(&mut self, refusal: ChatRefusal, message: &str, cx: &mut App) {
        let mut text = refusal.text;
        match refusal.boxed {
            Some((taken, GiveBack::CardBox)) => {
                let current = self.card_box_text(cx);
                self.set_card_box_text(&restored_box_text(&taken, &current), cx);
            }
            Some((taken, GiveBack::Composer)) => text = Some(taken),
            None => {}
        }
        let shows_reason = text.is_some() || refusal.pull || refusal.clear;
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            self.give_back(&text, cx);
        }
        if shows_reason {
            self.send_error = Some(message.to_owned());
        }
    }

    /// The card box's text, empty while the card has no box.
    pub(super) fn card_box_text(&self, cx: &App) -> String {
        self.card_box
            .as_ref()
            .map_or_default(|card_box| card_box.input.read(cx).text().to_owned())
    }

    /// Puts `text` in the card box, the caret at its end.
    pub(super) fn set_card_box_text(&self, text: &str, cx: &mut App) {
        if let Some(card_box) = &self.card_box {
            let text = text.to_owned();
            card_box
                .input
                .update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    /// Whether the card box has `window`'s keyboard.
    pub(super) fn card_box_has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.card_box
            .as_ref()
            .is_some_and(|card_box| card_box.input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Whether the card on screen was submitted and is still up.
    pub(super) fn card_busy(&self) -> bool {
        self.stack
            .current()
            .is_some_and(|prompt| self.cards.is_busy(&prompt.id))
    }

    /// What the waiting card's rule reads of the chat.
    pub(super) fn waiting_now(&self) -> ChatNow {
        ChatNow {
            loaded: !self.is_loading(),
            card_up: self.stack.current().is_some(),
        }
    }

    /// A screen reading: the card stack, the cards' marks, the send in
    /// flight and the composer state follow it; a box no longer holding a
    /// draft drops an armed Clear, and a dropped card starts the waiting
    /// card's grace.
    fn take_screen(&mut self, screen: &ChatScreen, now: Instant) {
        if !matches!(screen.composer, ComposerState::Draft) {
            self.clear_armed = false;
        }
        let before = self.stack.current().map(|prompt| prompt.id.clone());
        let same = self
            .stack
            .current()
            .zip(screen.prompt.as_ref())
            .is_some_and(|(before, after)| crate::chat_cards::same_dialog(before, after));
        self.stack.on_screen(screen, now);
        if before.is_some() && screen.prompt.is_none() {
            self.waiting.card_dropped(now);
        }
        let after = screen.prompt.as_ref().map(|prompt| prompt.id.as_str());
        self.cards.on_screen(before.as_deref(), after, same);
        self.sends.on_composer(&screen.composer);
        self.composer_state = Some(screen.composer.clone());
        self.interrupt_sent = false;
    }

    /// Ends the phone's selection: it, the hold it grew from and any
    /// handle drag moving it.
    pub(super) fn drop_selection(&mut self) {
        self.selection = None;
        self.hold = None;
        self.handle_drag = None;
    }

    /// Applies one chat message: a `Chat` ([`Self::apply_chat`]), an
    /// append, a screen change, the running work, or the session's model. A
    /// stale chat drops appends until its whole chat comes. Returns whether
    /// it applied.
    pub(super) fn apply(&mut self, msg: DaemonMessage, now: Instant) -> bool {
        match msg {
            msg @ DaemonMessage::Chat { .. } => return self.apply_chat(msg, now),
            DaemonMessage::ChatAppend { .. } if self.stale => return false,
            DaemonMessage::ChatAppend {
                entries, removed, ..
            } => {
                // An append also carries entries the log holds, updated or
                // moved, which are no send's arrival.
                let new: Vec<ChatEntry> = entries
                    .iter()
                    .filter(|entry| {
                        chat::entry_id(entry).is_some_and(|id| self.log.get(id).is_none())
                    })
                    .cloned()
                    .collect();
                if !new.is_empty() {
                    self.cards.on_new_entry();
                }
                self.sends.on_entries(&new);
                self.log.append(entries, &removed);
                self.refresh_docs();
            }
            DaemonMessage::ChatScreenChanged { screen, .. } => self.take_screen(&screen, now),
            DaemonMessage::ChatWork {
                subagents,
                shells,
                wakeup_at,
                compacting_since,
                ..
            } => self
                .work
                .set(subagents, shells, wakeup_at, compacting_since),
            DaemonMessage::ChatModel {
                model,
                label,
                effort,
                switch_command,
                ..
            } => {
                self.model = model;
                self.label = label;
                self.effort = effort;
                self.switch_command = switch_command;
            }
            _ => return false,
        }
        true
    }

    /// Applies a `Chat` that answers this chat's load or that the daemon
    /// sent unasked (a reset that keeps open cards open). A stale chat keeps
    /// its rows through a reply sent while the daemon still reads the
    /// transcript, and takes the next whole chat as a reset. A reply to an
    /// older load changes nothing. Returns whether it applied.
    fn apply_chat(&mut self, msg: DaemonMessage, now: Instant) -> bool {
        let DaemonMessage::Chat {
            entries,
            hidden,
            screen,
            request_id,
            catching_up,
            ..
        } = msg
        else {
            return false;
        };
        let reset = match request_id {
            Some(id) if self.request.as_deref() == Some(id.as_str()) => {
                self.request = None;
                if !self.stale {
                    self.log.load(entries, hidden);
                    false
                } else if catching_up {
                    false
                } else {
                    self.replace_rows(entries, hidden)
                }
            }
            Some(_) => return false,
            None => self.replace_rows(entries, hidden),
        };
        self.take_screen(&screen, now);
        if reset {
            // After the screen, whose dropped prompt would otherwise read
            // as answered elsewhere again.
            self.cards.on_new_entry();
        }
        self.refresh_docs();
        true
    }

    /// Replaces every row with a whole chat as a reset does, the cards the
    /// user opened kept open, and ends the chat's staleness. The chat
    /// started over: its agent's commands may have changed, so the next `/`
    /// asks again. Returns true, the reset it was.
    fn replace_rows(&mut self, entries: Vec<ChatEntry>, hidden: u32) -> bool {
        self.log.reset(entries, hidden);
        self.stale = false;
        if let Some(composer) = self.composer.as_mut() {
            composer.commands.forget();
        }
        true
    }

    /// Links its answers' issue identifiers against `context`, parsing every
    /// answer again when it is not the context they were parsed with.
    pub(crate) fn set_issue_context(&mut self, context: IssueContext) {
        if self.issues == context {
            return;
        }
        self.issues = context;
        self.refresh_docs();
    }

    /// Parses each answer whose text is new or changed length, whose live
    /// flag changed, whose stretches opened or closed, or whose issue context
    /// changed since its last parse, and forgets the answers that left.
    pub(super) fn refresh_docs(&mut self) {
        self.docs.refresh(&self.log, &self.issues);
    }
}

/// The wall time and the view's clock reading taken together, so the wall
/// time moves only as the view's clock does: a spec's clock moves both.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WallClock {
    wall: DateTime<Utc>,
    instant: Instant,
}

impl WallClock {
    /// The wall time now, paired with `instant`, the view's clock now.
    pub(crate) fn starting_at(instant: Instant) -> Self {
        Self {
            wall: Utc::now(),
            instant,
        }
    }

    /// The wall time when the view's clock reads `instant`.
    pub(super) fn at(self, instant: Instant) -> DateTime<Utc> {
        let elapsed = instant.saturating_duration_since(self.instant);
        // Only a clock moved past chrono's range (about 292 million years)
        // fails here; the base is the answer then.
        TimeDelta::from_std(elapsed)
            .ok()
            .and_then(|elapsed| self.wall.checked_add_signed(elapsed))
            .unwrap_or(self.wall)
    }
}

impl RootView {
    /// The id of the waiting card for the wait session `session_id` is in;
    /// none while it waits on no prompt its hooks reported.
    fn wait_of(&self, session_id: &str) -> Option<String> {
        self.phone_ask(&self.chat.host_of(session_id), session_id)
            .map(|ask| WaitingCard::of(ask).id)
    }

    /// The session lists changed: each loaded chat takes the wait its
    /// session is in now.
    pub(crate) fn follow_waits(&mut self, cx: &mut Context<Self>) {
        let now = (self.now)();
        let waits: Vec<(String, Option<String>)> = self
            .chat
            .sessions
            .keys()
            .map(|session_id| (session_id.clone(), self.wait_of(session_id)))
            .collect();
        for (session_id, wait) in waits {
            if let Some(chat) = self.chat.sessions.get_mut(&session_id) {
                chat.waiting.follow(wait, now);
            }
        }
        self.arm_waiting_timer(cx);
    }

    /// A chat message reached session `session_id`'s chat: when it was the
    /// reply that loaded it (`was_loading`), a wait already on shows its
    /// waiting card at once.
    pub(super) fn waits_after_chat(
        &mut self,
        session_id: &str,
        was_loading: bool,
        cx: &mut Context<Self>,
    ) {
        let now = (self.now)();
        let wait = self.wait_of(session_id);
        if let Some(chat) = self.chat.sessions.get_mut(session_id)
            && was_loading
            && !chat.is_loading()
        {
            chat.waiting.loaded(wait, now);
        }
        self.arm_waiting_timer(cx);
    }

    /// Wakes the view when the soonest waiting card's grace ends, and again
    /// for the next; no timer while none runs.
    fn arm_waiting_timer(&mut self, cx: &mut Context<Self>) {
        let now = (self.now)();
        let ends_at = self
            .chat
            .sessions
            .values()
            .filter_map(|chat| chat.waiting.ends_at(now))
            .min();
        self.chat.waiting_timer = ends_at.map(|ends_at| {
            let delay = ends_at.saturating_duration_since(now);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                // Fails only when the view is gone, and the cards with it.
                this.update(cx, |this, cx| {
                    cx.notify();
                    this.arm_waiting_timer(cx);
                })
                .ok();
            })
        });
    }
}

impl ChatPanes {
    /// No pane on its chat and nothing loaded, the strips reading `wall`.
    pub(crate) fn new(wall: WallClock) -> Self {
        Self {
            views: PaneViews::default(),
            loads: ChatLoads::default(),
            sessions: HashMap::new(),
            drafts: HashMap::new(),
            summary_loads: ChatLoads::default(),
            summaries: HashMap::new(),
            scrolls: HashMap::new(),
            notes: HashMap::new(),
            refused_loads: BTreeSet::new(),
            hosts: HashMap::new(),
            tails: ChatTails::default(),
            full_results: FullResults::default(),
            tail_scrolls: HashMap::new(),
            wall,
            work_strip_timer: None,
            waiting_timer: None,
            work_strip_repaints: 0,
            phone: None,
            phone_refused: None,
            phone_text: Rc::default(),
            drag_finger: None,
            edge_ticking: false,
            phone_chat_renders: Cell::new(0),
        }
    }

    /// Session `session_id`'s load was refused with `note`: when it is the
    /// phone's session, the phone shows `note` and asks no more.
    pub(super) fn refuse_phone(&mut self, session_id: &str, note: &str) {
        if self.phone.as_ref().is_some_and(|(_, id)| id == session_id) {
            self.phone_refused = Some(note.to_owned());
        }
    }

    /// The session `session_id`'s loaded chat.
    pub(crate) fn session(&self, session_id: &str) -> Option<&SessionChat> {
        self.sessions.get(session_id)
    }

    /// The prompt card on screen in the session `session_id`'s loaded chat,
    /// when one is loaded and a card is up.
    pub(crate) fn held_prompt(&self, session_id: &str) -> Option<&ChatPrompt> {
        self.session(session_id)?.stack.current()
    }

    /// Pane `pane_id` closed or now shows another session: it shows a
    /// terminal again, with no note.
    pub(crate) fn forget_pane(&mut self, pane_id: &str) {
        self.views.set(pane_id, PaneView::Terminal);
        self.scrolls.remove(pane_id);
        self.notes.remove(pane_id);
    }

    /// The pane known as `old` is now `new`, with its view, scroll and note.
    pub(crate) fn rekey_pane(&mut self, old: &str, new: &str) {
        self.views.rekey(old, new);
        if let Some(scroll) = self.scrolls.remove(old) {
            self.scrolls.insert(new.to_owned(), scroll);
        }
        if let Some(note) = self.notes.remove(old) {
            self.notes.insert(new.to_owned(), note);
        }
    }

    /// `host`'s new connection has loaded no chat: every chat pane of that
    /// host asks again once its pane is bound to its session, and so does
    /// each of its open Tail boxes once its chat loads again. A loaded chat
    /// stays, stale, its rows and composer kept until the reload replaces
    /// them; one still awaiting its first reply is forgotten, its draft
    /// kept.
    pub(crate) fn reset_connection(&mut self, host: &HostKey, cx: &App) {
        self.tails.reset_host(host);
        self.full_results.forget_pending_on(host);
        if self
            .phone
            .as_ref()
            .is_some_and(|(phone_host, _)| phone_host == host)
        {
            self.phone_refused = None;
        }
        let gone: Vec<String> = self
            .hosts
            .iter()
            .filter(|(_, session_host)| *session_host == host)
            .map(|(session_id, _)| session_id.clone())
            .collect();
        for session_id in gone {
            self.forget_summary_load(&session_id);
            if self.keep_stale(&session_id) {
                continue;
            }
            self.stash_draft(&session_id, cx);
            self.forget_chat_load(&session_id);
            self.hosts.remove(&session_id);
        }
        self.refused_loads.clear();
        if self.sessions.is_empty() {
            self.work_strip_timer = None;
        }
    }

    /// Marks session `session_id`'s chat stale for a new connection, its
    /// load forgotten, when it has rows to keep: loaded, or stale already.
    /// Returns whether it was kept.
    fn keep_stale(&mut self, session_id: &str) -> bool {
        let Some(chat) = self
            .sessions
            .get_mut(session_id)
            .filter(|chat| chat.stale || chat.request.is_none())
        else {
            return false;
        };
        chat.mark_stale();
        self.loads.forget(session_id);
        true
    }

    /// Forgets the running compaction of every chat of `host`, whose
    /// connection closed: no word of its end can come.
    pub(super) fn drop_compactions(&mut self, host: &HostKey) {
        let hosts = &self.hosts;
        for (session_id, chat) in &mut self.sessions {
            if hosts.get(session_id).unwrap_or(&HostKey::Local) == host {
                chat.work.drop_compaction();
            }
        }
    }

    /// The host whose connection session `session_id`'s chat requests take.
    pub(crate) fn host_of(&self, session_id: &str) -> HostKey {
        self.hosts
            .get(session_id)
            .cloned()
            .unwrap_or(HostKey::Local)
    }

    /// Forgets the host of each session with nothing loaded any more.
    pub(super) fn retain_loaded_hosts(&mut self) {
        let (sessions, summaries) = (&self.sessions, &self.summaries);
        self.hosts.retain(|session_id, _| {
            sessions.contains_key(session_id) || summaries.contains_key(session_id)
        });
    }

    /// The daemon refused session `session_id`'s chat load (`chat_refused`)
    /// or its summary load: that load is forgotten with nothing to unload,
    /// and so is the session's other load while its reply is still awaited,
    /// its request id kept so its own refusal is taken without a word. A
    /// forgotten chat's composer text is kept as its draft.
    pub(super) fn forget_refused_load(&mut self, session_id: &str, chat_refused: bool, cx: &App) {
        let other_pending = if chat_refused {
            self.summaries
                .get(session_id)
                .is_some_and(SummaryLog::is_loading)
        } else {
            // A stale chat's reload is pending though its rows show.
            self.sessions
                .get(session_id)
                .is_some_and(|chat| chat.request.is_some())
        };
        let chat = if chat_refused || other_pending {
            self.stash_draft(session_id, cx);
            self.forget_chat_load(session_id)
        } else {
            None
        };
        let summary = (!chat_refused || other_pending)
            .then(|| self.forget_summary_load(session_id))
            .flatten();
        let other = if chat_refused { summary } else { chat };
        self.refused_loads.extend(other);
    }

    /// Keeps session `session_id`'s composer text as its draft, for the
    /// chat's next load; an empty composer leaves no draft. A chat whose
    /// load is still awaited has no composer yet, so the draft it would
    /// restore is kept as it is.
    pub(super) fn stash_draft(&mut self, session_id: &str, cx: &App) {
        let Some(chat) = self.sessions.get(session_id) else {
            return;
        };
        if chat.composer.is_none() {
            return;
        }
        let text = chat.composer_text(cx);
        if text.is_empty() {
            self.drafts.remove(session_id);
        } else {
            self.drafts.insert(session_id.to_owned(), text);
        }
    }

    /// Forgets session `session_id`'s chat and its load, returning the
    /// request id its reply was awaited under.
    fn forget_chat_load(&mut self, session_id: &str) -> Option<String> {
        self.loads.forget(session_id);
        self.sessions.remove(session_id)?.request
    }

    /// Forgets session `session_id`'s summary and its load, returning the
    /// request id its reply was awaited under.
    fn forget_summary_load(&mut self, session_id: &str) -> Option<String> {
        self.summary_loads.forget(session_id);
        self.summaries
            .remove(session_id)?
            .request()
            .map(str::to_owned)
    }

    /// Whether some loaded chat shows a running-work strip.
    pub(super) fn shows_work(&self) -> bool {
        self.sessions.values().any(|chat| !chat.work.is_empty())
    }
}
