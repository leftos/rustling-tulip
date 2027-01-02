//! Which view each pane shows, its scroll and focus, and the loading and
//! unloading of the chats and summaries the panes show.

use std::collections::BTreeSet;
use std::time::Instant;

use chrono::{DateTime, Utc};
use gpui::{App, Context, Window, WindowId, px};
use protocol::{ChatEntry, ClientMessage};

use super::handles::PHONE_PANE;
use super::tool_rows::drawn_tool_result;
use super::{AGENT_DOWN_TIP, ChatPanes, SessionChat, chat_available, offers_chat};
use crate::chat::{PaneView, Strip, ViewKey};
use crate::chat_tail::{NO_OUTPUT, Tail, TailShows, gate_key};
use crate::links::IssueContext;
use crate::scrollbar::Scrollbar;
use crate::sidebar::session_view_key;
use crate::summary::wanted_loads;
use crate::target::HostKey;
use crate::{RootView, new_request_id};

impl RootView {
    /// What pane `pane_id`, showing `session_id`, draws: the view it was
    /// switched to while the session can show its chat, else its terminal.
    /// The view it was switched to is kept, so the pane goes back to it when
    /// the session's agent starts again.
    pub(crate) fn view_shown(&self, pane_id: &str, session_id: Option<&str>) -> PaneView {
        // The phone's Terminal page shows the terminal whatever the chat.
        if self.is_phone_terminal(pane_id) {
            return PaneView::Terminal;
        }
        if session_id.is_some_and(|id| self.session_chat_available(id)) {
            self.chat.views.get(pane_id)
        } else {
            PaneView::Terminal
        }
    }

    /// Whether pane `pane_id`, showing `session_id`, draws its chat or its
    /// summary in place of its terminal.
    pub(crate) fn terminal_hidden(&self, pane_id: &str, session_id: Option<&str>) -> bool {
        self.view_shown(pane_id, session_id).hides_terminal()
    }

    /// Whether pane `pane_id` draws its session's chat in place of its
    /// terminal.
    #[must_use]
    pub fn pane_shows_chat(&self, pane_id: &str) -> bool {
        self.pane_view(pane_id) == PaneView::Chat
    }

    /// The session whose chat the active tab's focused pane shows, when
    /// that pane shows its chat.
    pub(crate) fn focused_pane_chat_session(&self) -> Option<String> {
        let pane_id = self.focused_pane()?;
        if !self.pane_shows_chat(&pane_id) {
            return None;
        }
        self.panes
            .get(&pane_id)
            .and_then(|slot| slot.session())
            .map(str::to_owned)
    }

    /// What pane `pane_id` draws for its session.
    #[must_use]
    pub fn pane_view(&self, pane_id: &str) -> PaneView {
        let session = self.panes.get(pane_id).and_then(|slot| slot.session());
        self.view_shown(pane_id, session)
    }

    /// The note pane `pane_id` shows above its terminal after its chat was
    /// refused.
    #[must_use]
    pub fn pane_chat_note(&self, pane_id: &str) -> Option<&str> {
        self.chat.notes.get(pane_id).map(String::as_str)
    }

    /// The rows of session `session_id`'s chat, in display order; none
    /// while no pane shows it.
    #[must_use]
    pub fn chat_rows(&self, session_id: &str) -> Vec<ChatEntry> {
        self.chat
            .sessions
            .get(session_id)
            .map_or_default(|chat| chat.log.entries().cloned().collect())
    }

    /// The label the `chat-model` pill draws for session `session_id`'s
    /// chat; none while no pane shows its chat or no model is known.
    #[must_use]
    pub fn chat_model_label(&self, session_id: &str) -> Option<String> {
        self.chat.sessions.get(session_id)?.pill_text()
    }

    /// Session `session_id`'s running-work strip as drawn now; none while
    /// nothing runs or no pane shows its chat.
    #[must_use]
    pub fn chat_strip(&self, session_id: &str) -> Option<Strip> {
        self.chat
            .sessions
            .get(session_id)?
            .work
            .strip(self.wall_now())
    }

    /// The lines the Tail box of `path` in session `session_id` draws; none
    /// while it is closed.
    #[must_use]
    pub fn chat_tail_lines(&self, session_id: &str, path: &str) -> Option<Vec<String>> {
        let tail = self.chat.tails.get(session_id, path)?;
        Some(match tail.shows() {
            TailShows::Nothing => vec![NO_OUTPUT.to_owned()],
            TailShows::Error(message) => vec![message.to_owned()],
            TailShows::Lines(lines) => lines.into_iter().map(str::to_owned).collect(),
        })
    }

    /// Whether the open Tail box of `path` in session `session_id` follows
    /// its bottom; none while it is closed.
    #[must_use]
    pub fn chat_tail_following(&self, session_id: &str, path: &str) -> Option<bool> {
        self.chat.tails.get(session_id, path).map(Tail::following)
    }

    /// The text tool card `tool_id` of session `session_id`'s chat draws for
    /// its result: the whole text once the host answered the card's Show
    /// all, else the entry's own, cut; none while the tool has no result.
    #[must_use]
    pub fn chat_tool_result_text(&self, session_id: &str, tool_id: &str) -> Option<String> {
        let outcome = match self.chat.sessions.get(session_id)?.log.get(tool_id) {
            Some(ChatEntry::Tool { result, .. }) => result.as_ref()?,
            _ => return None,
        };
        let full = self.chat.full_results.get(session_id, tool_id);
        Some(drawn_tool_result(full, outcome).to_owned())
    }

    /// How far, in pixels, chat pane `pane_id`'s rows are scrolled from
    /// their top; none while it shows no chat.
    #[must_use]
    pub fn chat_scroll_offset(&self, pane_id: &str) -> Option<f32> {
        let scroll = self.chat.scrolls.get(pane_id)?;
        Some(-scroll.handle().offset().y / px(1.0))
    }

    /// How many times the running-work strips' timer has repainted them.
    #[must_use]
    pub fn chat_work_repaints(&self) -> usize {
        self.chat.work_strip_repaints
    }

    /// The wall time every age on screen is read against: the system's, which
    /// a spec's clock moves as it moves the view's.
    #[must_use]
    pub fn wall_now(&self) -> DateTime<Utc> {
        crate::live_times::wall_at((self.now)(), Instant::now(), Utc::now())
    }

    /// Starts the strips' repaint timer while some chat pane shows a strip,
    /// and drops it when none does. It fires when the soonest strip next
    /// changes how it reads (see [`RunningWork::next_repaint`]).
    pub(crate) fn arm_work_strip_repaint(&mut self, cx: &mut Context<Self>) {
        let now = self.wall_now();
        let Some(delay) = self
            .chat
            .sessions
            .values()
            .filter_map(|chat| chat.work.next_repaint(now))
            .min()
        else {
            self.chat.work_strip_timer = None;
            return;
        };
        self.chat.work_strip_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Fails only when the view is gone, and the strips with it.
            this.update(cx, Self::repaint_work_strips).ok();
        }));
    }

    /// `host`'s connection closed: its chats' strips drop what their spinner
    /// rows told.
    pub(crate) fn drop_host_compactions(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        self.chat.drop_spinners(host);
        self.arm_work_strip_repaint(cx);
        cx.notify();
    }

    /// The timer fired: repaint the strips and go again while one shows.
    fn repaint_work_strips(&mut self, cx: &mut Context<Self>) {
        if !self.chat.shows_work() {
            self.chat.work_strip_timer = None;
            return;
        }
        self.chat.work_strip_repaints += 1;
        cx.notify();
        self.arm_work_strip_repaint(cx);
    }

    /// Switches pane `pane_id` between its terminal and its chat, as
    /// Ctrl+Shift+M does (a summary pane goes to its terminal).
    pub fn toggle_pane_view(&mut self, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.chat.views.get(pane_id).after_key(ViewKey::Chat);
        self.set_pane_view(pane_id, next, window, cx);
    }

    /// Pane `pane_id` shows `view` from now on. The chat and the summary
    /// take no keys, so a terminal that had the keyboard of the window
    /// drawing it, the main one or a pop-out, lets go of it; switching back
    /// gives the terminal the keyboard again.
    /// The view chosen becomes its session's remembered one, saved at once.
    /// A new view starts at its bottom.
    pub fn set_pane_view(
        &mut self,
        pane_id: &str,
        view: PaneView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chat.notes.remove(pane_id);
        if self.chat.views.get(pane_id) != view {
            self.chat.scrolls.remove(pane_id);
        }
        self.chat.views.set(pane_id, view);
        self.remember_pane_view(pane_id, view);
        self.sync_chat_loads(cx);
        self.arm_work_strip_repaint(cx);
        self.update_pane_roles(cx);
        if view.hides_terminal() {
            self.release_pane_keyboard(pane_id, window, cx);
        } else {
            self.focus_pane_where_drawn(pane_id, window, cx);
        }
        cx.notify();
    }

    /// Ctrl+Shift+M or Ctrl+Shift+U (`key`) on pane `pane_id`, when its
    /// session can show its chat now.
    fn press_view_key(
        &mut self,
        pane_id: &str,
        key: ViewKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pane_chat_available(pane_id) {
            let next = self.chat.views.get(pane_id).after_key(key);
            self.set_pane_view(pane_id, next, window, cx);
        }
    }

    /// Ctrl+Shift+M or Ctrl+Shift+U in the main window: switches the
    /// active tab's focused pane, when its session can show its chat now
    /// (it offers one and its agent is running).
    pub(crate) fn focused_pane_view_key(
        &mut self,
        key: ViewKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane_id) = self.focused_pane() {
            self.press_view_key(&pane_id, key, window, cx);
        }
    }

    /// Ctrl+Shift+M or Ctrl+Shift+U in pop-out window `here`: switches the
    /// pane it draws (a popped tab's focused pane) when its session can show
    /// its chat now (it offers one and its agent is running).
    pub(crate) fn window_pane_view_key(
        &mut self,
        here: WindowId,
        key: ViewKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane_id) = self.window_pane(here) {
            self.press_view_key(&pane_id, key, window, cx);
        }
    }

    /// The key `session_views` files the session pane `pane_id` shows under.
    fn pane_view_key(&self, pane_id: &str) -> String {
        self.panes.get(pane_id).map_or_else(
            || session_view_key(&HostKey::Local),
            |slot| session_view_key(slot.host()),
        )
    }

    /// Whether session `session_id` can show its chat and summary now, read
    /// against its own host's agents (see [`chat_available`]).
    pub(crate) fn session_chat_available(&self, session_id: &str) -> bool {
        self.sidebar
            .session(session_id)
            .is_some_and(|session| chat_available(session, self.sidebar.session_agents(session_id)))
    }

    /// Whether the session pane `pane_id` shows can show its chat and
    /// summary now.
    fn pane_chat_available(&self, pane_id: &str) -> bool {
        self.panes
            .get(pane_id)
            .and_then(|slot| slot.session())
            .is_some_and(|id| self.session_chat_available(id))
    }

    /// Why pane `pane_id` cannot switch to `view` now: Chat and Summary
    /// while its session's agent is not running. `None` when it can.
    #[must_use]
    pub fn pane_view_disabled_tip(&self, pane_id: &str, view: PaneView) -> Option<&'static str> {
        (view.hides_terminal() && !self.pane_chat_available(pane_id)).then_some(AGENT_DOWN_TIP)
    }

    /// A session snapshot or list came in: a pane whose session's agent
    /// stopped shows its terminal, which takes the keyboard when that pane
    /// held it, and one whose agent started again shows the view it was
    /// switched to, its terminal letting go of the keyboard, as a switch by
    /// hand does. The chats and summaries load or unload to match.
    pub(crate) fn follow_agent_runs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The last sync left one scroll for each pane that hid its terminal.
        let hid: BTreeSet<String> = self.chat.scrolls.keys().cloned().collect();
        self.sync_chat_loads(cx);
        self.arm_work_strip_repaint(cx);
        self.update_pane_roles(cx);
        let hides: BTreeSet<String> = self.chat.scrolls.keys().cloned().collect();
        for pane_id in hides.difference(&hid) {
            self.release_pane_keyboard(pane_id, window, cx);
        }
        for pane_id in hid.difference(&hides) {
            if self.pane_holds_focus(pane_id) {
                self.focus_pane_where_drawn(pane_id, window, cx);
            }
        }
    }

    /// Whether pane `pane_id` is the one its window's keys go to: a popped
    /// pane's window's pane, else the main window's focused pane.
    fn pane_holds_focus(&self, pane_id: &str) -> bool {
        match self.slot_window(pane_id) {
            Some(here) => self.window_pane(here).as_deref() == Some(pane_id),
            None => self.focused_pane().as_deref() == Some(pane_id),
        }
    }

    /// Whether the session pane `pane_id` shows offers its chat, which is
    /// when the pane offers the Terminal / Chat switch.
    pub(crate) fn pane_offers_chat(&self, pane_id: &str) -> bool {
        self.panes
            .get(pane_id)
            .and_then(|slot| slot.session())
            .and_then(|id| self.sidebar.session(id))
            .is_some_and(offers_chat)
    }

    /// Keeps `view` as the last view of the session pane `pane_id` shows,
    /// and saves the layout when that changed it.
    fn remember_pane_view(&mut self, pane_id: &str, view: PaneView) {
        let host = self.pane_view_key(pane_id);
        let Some(session_id) = self.panes.get(pane_id).and_then(|slot| slot.session()) else {
            return;
        };
        if self.sidebar.remember_session_view(&host, session_id, view) {
            self.save_ui();
        }
    }

    /// Pane `pane_id` newly shows session `session_id`, or nothing: it opens
    /// in the view that session was last switched to, with no scroll or
    /// note of what it showed before.
    pub(crate) fn open_pane_view(&mut self, pane_id: &str, session_id: Option<&str>) {
        let host = self.pane_view_key(pane_id);
        let view = session_id.map_or(PaneView::Terminal, |id| {
            self.sidebar.session_view(&host, id)
        });
        self.chat.forget_pane(pane_id);
        self.chat.views.set(pane_id, view);
    }

    /// Takes the keyboard from pane `pane_id`'s terminal in the window that
    /// draws it, once this update is over when that is another window.
    fn release_pane_keyboard(&self, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let drawn_in = self
            .slot_window(pane_id)
            .unwrap_or_else(|| self.layouts.main());
        if drawn_in == window.window_handle().window_id() {
            self.blur_pane(pane_id, window, cx);
            return;
        }
        let pane_id = pane_id.to_owned();
        Self::in_window(drawn_in, cx, move |root, window, cx| {
            root.blur_pane(&pane_id, window, cx);
        });
    }

    /// Takes `window`'s keyboard from pane `pane_id`'s terminal if it has
    /// it: the main window keeps the keyboard to itself, a pop-out focuses
    /// nothing.
    fn blur_pane(&self, pane_id: &str, window: &mut Window, cx: &mut App) {
        let focused = self
            .panes
            .get(pane_id)
            .is_some_and(|slot| slot.view().read(cx).is_focused(window));
        if !focused {
            return;
        }
        if self.is_main_window(window) {
            self.root_focus.focus(window, cx);
        } else {
            window.blur(cx);
        }
    }

    /// Sends `LoadChat` for session `session_id` under a fresh request id: a
    /// stale chat takes the new id and keeps its rows until the reply, any
    /// other starts empty.
    fn start_chat_load(&mut self, session_id: String) {
        let request_id = new_request_id();
        let host = self.chat.host_of(&session_id);
        let issues = self.issue_context_of(&host);
        if let Some(chat) = self
            .chat
            .sessions
            .get_mut(&session_id)
            .filter(|chat| chat.stale)
        {
            chat.request = Some(request_id.clone());
            chat.set_issue_context(issues);
        } else {
            let mut chat = SessionChat {
                request: Some(request_id.clone()),
                ..SessionChat::default()
            };
            chat.set_issue_context(issues);
            self.chat.sessions.insert(session_id.clone(), chat);
        }
        self.send_to(
            &host,
            ClientMessage::LoadChat {
                session_id,
                request_id: Some(request_id),
            },
        );
    }

    /// Drops each stale chat whose session no pane wants (`wanted`) after a
    /// reconnect, nor waits to be bound to again: its composer text kept as
    /// the draft and its Tail boxes closed. Its load went with the old
    /// connection, so nothing unloads.
    fn sweep_stale_chats(&mut self, wanted: &BTreeSet<String>, cx: &App) {
        let waiting: BTreeSet<&str> = self
            .panes
            .iter()
            .filter_map(|(pane_id, slot)| {
                let session_id = slot.unbound_from()?;
                self.view_shown(pane_id, Some(session_id))
                    .hides_terminal()
                    .then_some(session_id)
            })
            .collect();
        let swept: Vec<String> = self
            .chat
            .sessions
            .iter()
            .filter(|(session_id, chat)| {
                chat.stale
                    && !wanted.contains(*session_id)
                    && !waiting.contains(session_id.as_str())
            })
            .map(|(session_id, _)| session_id.clone())
            .collect();
        for session_id in swept {
            self.chat.stash_draft(&session_id, cx);
            self.chat.sessions.remove(&session_id);
            let untails = self.chat.tails.close_session(&session_id);
            self.send_untails(untails);
        }
    }

    /// Brings the loaded chats and summaries in line with the panes:
    /// `LoadChat` for a session the first chat or summary pane (in any
    /// window) now shows, `LoadSummary` for one the first summary pane now
    /// shows, and `UnloadChat` or `UnloadSummary` once the last such pane
    /// stopped showing it. A pane that is gone forgets its view.
    pub(crate) fn sync_chat_loads(&mut self, cx: &App) {
        let panes = &self.panes;
        self.chat
            .views
            .retain(|pane_id| panes.contains_key(pane_id));
        let shown = self.chats_shown();
        for (_, session_id, _, host) in &shown {
            self.chat.hosts.insert(session_id.clone(), host.clone());
        }
        let shown_panes: BTreeSet<&str> = shown
            .iter()
            .map(|(pane_id, _, _, _)| pane_id.as_str())
            .collect();
        self.chat
            .scrolls
            .retain(|pane_id, _| shown_panes.contains(pane_id.as_str()));
        for pane_id in shown_panes {
            self.chat
                .scrolls
                .entry(pane_id.to_owned())
                .or_insert_with(|| {
                    let scroll = Scrollbar::default();
                    scroll.handle().scroll_to_bottom();
                    scroll
                });
        }
        let wanted = wanted_loads(
            shown
                .iter()
                .map(|(_, session_id, view, _)| (session_id.as_str(), *view)),
        );
        self.sync_summary_loads(wanted.summary);
        self.sweep_stale_chats(&wanted.chat, cx);
        let changes = self.chat.loads.diff(wanted.chat);
        for session_id in changes.unload {
            self.chat.stash_draft(&session_id, cx);
            self.chat.sessions.remove(&session_id);
            let untails = self.chat.tails.close_session(&session_id);
            self.send_untails(untails);
            let host = self.chat.host_of(&session_id);
            self.send_to(&host, ClientMessage::UnloadChat { session_id });
        }
        for session_id in changes.load {
            self.start_chat_load(session_id);
        }
        self.sync_follow_tabs();
        let listed = self.follow_tab_sessions_ready();
        let ChatPanes {
            tails, sessions, ..
        } = &mut self.chat;
        let asks = tails.resend(
            |session_id| sessions.contains_key(session_id),
            |host, session_id| listed.contains(&(host.clone(), session_id.to_owned())),
            new_request_id,
        );
        let views = self.gate_logs.resend(
            |host, (pid, started)| listed.contains(&(host.clone(), gate_key(pid, started))),
            new_request_id,
        );
        for (host, msg) in asks.into_iter().chain(views) {
            self.send_to(&host, msg);
        }
        self.chat.retain_loaded_hosts();
    }

    /// Hands `host`'s Linear issue context `context` to each of its loaded
    /// chats, so an answer parsed before the context arrived links its issue
    /// identifiers.
    pub(crate) fn set_chat_issue_context(&mut self, host: &HostKey, context: &IssueContext) {
        let sessions: Vec<String> = self
            .chat
            .sessions
            .keys()
            .filter(|session_id| self.chat.host_of(session_id) == *host)
            .cloned()
            .collect();
        for session_id in sessions {
            if let Some(chat) = self.chat.sessions.get_mut(&session_id) {
                chat.set_issue_context(context.clone());
            }
        }
    }

    /// Every pane drawing its chat or summary, as its pane id, its session,
    /// its view and its session's host; and, while the phone shows a session
    /// whose chat can show, that session's chat under [`PHONE_PANE`].
    fn chats_shown(&self) -> Vec<(String, String, PaneView, HostKey)> {
        let mut shown: Vec<(String, String, PaneView, HostKey)> = self
            .panes
            .iter()
            .filter_map(|(pane_id, slot)| {
                let session_id = slot.session()?;
                let view = self.view_shown(pane_id, Some(session_id));
                view.hides_terminal().then(|| {
                    let host = slot.host().clone();
                    (pane_id.clone(), session_id.to_owned(), view, host)
                })
            })
            .collect();
        if let Some((host, session_id)) = &self.chat.phone
            && self.chat.phone_refused.is_none()
            && self.session_chat_available(session_id)
        {
            let phone = PHONE_PANE.to_owned();
            shown.push((phone, session_id.clone(), PaneView::Chat, host.clone()));
        }
        shown
    }
}
