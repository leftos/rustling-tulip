//! The fold of the daemon's chat, Tail, tool result and draft messages and
//! refusals into the panes' chats.

use std::collections::{BTreeSet, HashMap};

use gpui::{Context, ScrollHandle};
use protocol::error_codes::UNSUPPORTED_MESSAGE;
use protocol::{ChatEntry, ClientMessage, DaemonMessage};

use super::{ChatPanes, LOAD_FAILED_NOTE, SessionChat, UNSUPPORTED_NOTE};
use crate::chat::{self, PaneView};
use crate::chat_tail::{TailCard, TailChunk};
use crate::connection::Connection;
use crate::gate_log::{FindPage, LinesPart, Outline};
use crate::sidebar::session_view_key;
use crate::summary::SummaryLog;
use crate::target::HostKey;
use crate::{RootView, new_request_id};

impl RootView {
    /// Sends each of `untails` to its host while that host's connection is
    /// open, and forgets the scroll of every closed Tail box.
    pub(crate) fn send_untails(&mut self, untails: Vec<(HostKey, ClientMessage)>) {
        for (host, msg) in untails {
            if self.conn_of(&host).is_some_and(Connection::is_open) {
                self.send_to(&host, msg);
            }
        }
        let ChatPanes {
            tails,
            tail_scrolls,
            ..
        } = &mut self.chat;
        tail_scrolls.retain(|(session_id, path), _| tails.is_open(session_id, path));
    }

    /// A press on a tool card's Tail button for `path`, the `index`th file
    /// of tool call `tool_id` in session `session_id`'s chat: opens its box
    /// under the card and asks the session's host to follow the file, or
    /// closes the open box and stops the follow. A follow tab reading the
    /// same file shares its follow: the box then asks for nothing and reads
    /// the lines so far, and its close leaves the tab's follow running.
    pub fn toggle_chat_tail(
        &mut self,
        session_id: &str,
        tool_id: &str,
        index: usize,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        if self.chat.tails.is_open(session_id, path) {
            let untail = self.chat.tails.close(session_id, path);
            self.send_untails(untail.into_iter().collect());
        } else {
            let host = self.chat.host_of(session_id);
            let card = TailCard {
                tool_id: tool_id.to_owned(),
                index,
            };
            let ask = self
                .chat
                .tails
                .open(host.clone(), session_id, path, card, new_request_id());
            self.chat.tail_scrolls.insert(
                (session_id.to_owned(), path.to_owned()),
                ScrollHandle::new(),
            );
            if let Some(ask) = ask {
                self.send_to(&host, ask);
            }
        }
        cx.notify();
    }

    /// A `FileTail` from `host`: the follow of its file takes it for every
    /// reader, its Chat box and its follow tabs, else it is dropped.
    fn on_file_tail(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        let DaemonMessage::FileTail {
            session_id,
            path,
            data_b64,
            offset,
            reset,
        } = msg
        else {
            return;
        };
        if self.chat.tails.on_file_tail(
            host,
            session_id,
            path,
            TailChunk {
                data_b64,
                offset: *offset,
                reset: *reset,
            },
        ) {
            cx.notify();
        } else {
            tracing::debug!(%session_id, path, reset, "FileTail for a file nothing reads, or queued before its follow's reset: dropped");
        }
    }

    /// A `GateLogTail` from `host`: the follow of its gate run's log takes
    /// it for every tab reading it, else it is dropped.
    fn on_gate_log_tail(&mut self, host: &HostKey, msg: &DaemonMessage, cx: &mut Context<Self>) {
        let DaemonMessage::GateLogTail {
            pid,
            started,
            data_b64,
            offset,
            reset,
        } = msg
        else {
            return;
        };
        if self.chat.tails.on_gate_log_tail(
            host,
            *pid,
            *started,
            TailChunk {
                data_b64,
                offset: *offset,
                reset: *reset,
            },
        ) {
            cx.notify();
        } else {
            tracing::debug!(pid, %started, reset, "GateLogTail for a run nothing reads, or queued before its follow's reset: dropped");
        }
    }

    /// A `GateLogLines` or `GateLogOutline` from `host`: the view of its
    /// run's log takes it for every tab reading it, and scrolls the ones
    /// whose opening place it settles, and its search goes on; else it is
    /// dropped.
    fn on_gate_log_view(&mut self, host: &HostKey, msg: DaemonMessage, cx: &mut Context<Self>) {
        let (run, jumps) = match msg {
            DaemonMessage::GateLogLines {
                pid,
                started,
                first,
                lines,
                total,
                reset,
                request_id,
            } => {
                let part = LinesPart {
                    first,
                    lines,
                    total,
                    reset,
                    request_id,
                };
                let run = (pid, started);
                (run, self.gate_logs.on_lines(host, run, part))
            }
            DaemonMessage::GateLogOutline {
                pid,
                started,
                begun_at,
                stages,
                failures,
                more_failures,
                programs,
            } => {
                let outline = Outline {
                    begun_at,
                    stages,
                    failures,
                    more_failures,
                    programs,
                };
                let run = (pid, started);
                (run, self.gate_logs.on_outline(host, run, outline))
            }
            _ => return,
        };
        if let Some(jumps) = jumps {
            self.scroll_gate_logs(jumps);
            self.ask_gate_log_finds();
            cx.notify();
        } else {
            tracing::debug!(pid = run.0, started = %run.1, "part of a gate log nothing views, or of an older view of it: dropped");
        }
    }

    /// The summaries some summary pane shows are now `wanted`: unloads the
    /// ones no pane shows any more and loads the new ones.
    pub(super) fn sync_summary_loads(&mut self, wanted: BTreeSet<String>) {
        let changes = self.chat.summary_loads.diff(wanted);
        for session_id in changes.unload {
            self.chat.summaries.remove(&session_id);
            let host = self.chat.host_of(&session_id);
            self.send_to(&host, ClientMessage::UnloadSummary { session_id });
        }
        for session_id in changes.load {
            let request_id = new_request_id();
            self.chat
                .summaries
                .insert(session_id.clone(), SummaryLog::asked(request_id.clone()));
            let host = self.chat.host_of(&session_id);
            self.send_to(
                &host,
                ClientMessage::LoadSummary {
                    session_id,
                    request_id: Some(request_id),
                },
            );
        }
    }

    /// A message no earlier fold took: a chat message updates its chat, a
    /// summary message its summary, a file's tail its Tail box, a whole tool
    /// result its card's Show all, a removed session closes its Tail boxes
    /// and forgets its whole results, and anything else goes to the agents'
    /// fold.
    pub(crate) fn fold_chat_or_agents(
        &mut self,
        host: &crate::target::HostKey,
        msg: DaemonMessage,
        cx: &mut Context<Self>,
    ) {
        match msg {
            DaemonMessage::Chat { .. }
            | DaemonMessage::ChatAppend { .. }
            | DaemonMessage::ChatScreenChanged { .. }
            | DaemonMessage::ChatWork { .. }
            | DaemonMessage::ChatModel { .. } => self.on_chat_message(msg, cx),
            msg @ DaemonMessage::ChatDraft { .. } => self.on_chat_draft(msg, cx),
            DaemonMessage::Summary {
                session_id,
                lines,
                request_id,
            } => {
                let applied = self
                    .chat
                    .summaries
                    .get_mut(&session_id)
                    .is_some_and(|summary| summary.apply_summary(lines, request_id.as_deref()));
                self.summary_folded(&session_id, applied, cx);
            }
            DaemonMessage::SummaryAppend { session_id, lines } => {
                let summary = self.chat.summaries.get_mut(&session_id);
                let applied = summary.is_some();
                if let Some(summary) = summary {
                    summary.append(lines);
                }
                self.summary_folded(&session_id, applied, cx);
            }
            msg @ DaemonMessage::FileTail { .. } => self.on_file_tail(host, &msg, cx),
            msg @ DaemonMessage::GateLogTail { .. } => self.on_gate_log_tail(host, &msg, cx),
            msg @ (DaemonMessage::GateLogLines { .. } | DaemonMessage::GateLogOutline { .. }) => {
                self.on_gate_log_view(host, msg, cx);
            }
            DaemonMessage::GateLogMatches {
                pid,
                started,
                request_id,
                lines,
                searched,
                more,
            } => {
                let page = FindPage {
                    lines,
                    searched,
                    more,
                };
                self.on_gate_log_matches(host, (pid, started), &request_id, page, cx);
            }
            DaemonMessage::FileMatches {
                session_id,
                matches,
                request_id,
                ..
            } => self.on_file_matches(&session_id, matches, request_id.as_deref(), cx),
            DaemonMessage::Catalog {
                session_id,
                entries,
                request_id,
            } => self.on_catalog(&session_id, entries, request_id.as_deref(), cx),
            DaemonMessage::ToolResult {
                session_id,
                tool_id,
                text,
                request_id,
                ..
            } => self.on_tool_result(&session_id, &tool_id, text, request_id.as_deref(), cx),
            DaemonMessage::SessionRemoved { session_id } => {
                let untails = self.chat.tails.close_session(&session_id);
                self.chat.full_results.forget_session(&session_id);
                self.send_untails(untails);
                self.chat.tails.session_ended(&session_id);
                self.fold_agents(host, DaemonMessage::SessionRemoved { session_id }, cx);
            }
            other => self.fold_agents(host, other, cx),
        }
    }

    /// The daemon's answer to tool call `tool_id`'s Show all in session
    /// `session_id`: the whole result's `text`, or `None` when the
    /// transcript holds none, taken while it is the answer the card waits
    /// for. The card draws again once it was taken.
    fn on_tool_result(
        &mut self,
        session_id: &str,
        tool_id: &str,
        text: Option<String>,
        request_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self
            .chat
            .full_results
            .apply(session_id, tool_id, request_id, text)
        {
            cx.notify();
        }
    }

    /// A `Summary` or `SummaryAppend` for session `session_id` was folded
    /// (`applied`), or dropped: one for a summary no pane shows, or a reply
    /// to an older load.
    fn summary_folded(&self, session_id: &str, applied: bool, cx: &mut Context<Self>) {
        if applied {
            self.follow_summary_panes(session_id);
            cx.notify();
        } else {
            tracing::debug!(%session_id, "summary message for a summary no pane shows, or for an older load: dropped");
        }
    }

    /// A `ChatDraft` answering its session's pending pull: the draft goes into
    /// the composer ahead of what was typed there, with a note when the
    /// terminal's box still holds some of it. One no pull awaits is
    /// dropped.
    fn on_chat_draft(&mut self, msg: DaemonMessage, cx: &mut Context<Self>) {
        let DaemonMessage::ChatDraft {
            session_id,
            request_id,
            text,
            cleared,
        } = msg
        else {
            return;
        };
        let Some(chat) = self
            .chat
            .sessions
            .get_mut(&session_id)
            .filter(|chat| chat.pull.is_pending())
        else {
            tracing::debug!(%session_id, "draft for a chat that awaits no pull: dropped");
            return;
        };
        if !chat.pull.answered(request_id.as_deref()) {
            tracing::debug!(%session_id, "draft answering another pull: dropped");
            return;
        }
        tracing::info!(%session_id, cleared, "pulled the prompt box's draft into the composer");
        chat.give_back(&text, cx);
        chat.send_error = chat::pulled_error(cleared);
        cx.notify();
    }

    /// A `Chat`, `ChatAppend`, `ChatScreenChanged`, `ChatWork` or
    /// `ChatModel`: it updates the chat of a session a chat pane shows; one
    /// for any other session, or a reply to an older load, is dropped.
    pub(crate) fn on_chat_message(&mut self, msg: DaemonMessage, cx: &mut Context<Self>) {
        let now = (self.now)();
        let session_id = match &msg {
            DaemonMessage::Chat { session_id, .. }
            | DaemonMessage::ChatAppend { session_id, .. }
            | DaemonMessage::ChatScreenChanged { session_id, .. }
            | DaemonMessage::ChatWork { session_id, .. }
            | DaemonMessage::ChatModel { session_id, .. } => session_id.clone(),
            _ => return,
        };
        let work = matches!(msg, DaemonMessage::ChatWork { .. });
        // Only a whole chat says a card left: an unasked reset, or the
        // reload that replaces a stale chat's rows. A reply sent while the
        // transcript is read again may be empty.
        let unasked = matches!(
            msg,
            DaemonMessage::Chat {
                request_id: None,
                ..
            }
        );
        let stale = |chats: &HashMap<String, SessionChat>| {
            chats.get(&session_id).is_some_and(|chat| chat.stale)
        };
        let was_stale = stale(&self.chat.sessions);
        let was_loading = self
            .chat
            .session(&session_id)
            .is_some_and(SessionChat::is_loading);
        let applied = self
            .chat
            .sessions
            .get_mut(&session_id)
            .is_some_and(|chat| chat.apply(msg, now));
        let full = unasked || (was_stale && !stale(&self.chat.sessions));
        if applied {
            if work {
                self.arm_work_strip_repaint(cx);
            }
            if full {
                self.close_tails_without_cards(&session_id);
            }
            self.follow_summary_panes(&session_id);
            self.ensure_composer(&session_id, cx);
            self.ensure_card_box(&session_id, cx);
            self.waits_after_chat(&session_id, was_loading, cx);
            cx.notify();
        } else {
            tracing::debug!(%session_id, "chat message for a chat no pane shows, or for an older load: dropped");
        }
    }

    /// After a `Chat` that replaced session `session_id`'s rows: each Tail
    /// box whose tool card is no longer among them closes.
    fn close_tails_without_cards(&mut self, session_id: &str) {
        let ChatPanes {
            tails, sessions, ..
        } = &mut self.chat;
        let Some(chat) = sessions.get(session_id) else {
            return;
        };
        let untails = tails.close_missing_cards(session_id, |tool_id| {
            matches!(chat.log.get(tool_id), Some(ChatEntry::Tool { .. }))
        });
        self.send_untails(untails);
    }

    /// A daemon `Error` that answers one of this connection's pending
    /// `TailFile`s shows in that file's Tail box. One that answers a pending
    /// `LoadChat` or `LoadSummary`: every chat and summary pane of that
    /// session snaps back to its terminal with a note, nothing is unloaded
    /// and a later toggle asks again. The session's other load, still
    /// pending, is forgotten with it, and its own refusal is taken silently. An `unsupported_message` refusal says the session offers no
    /// chat; any other carries the daemon's `message`. Returns whether the
    /// error answered a `TailFile`, a `LoadChat` or one of the chat's own
    /// requests.
    pub(crate) fn on_chat_refused(
        &mut self,
        host: &HostKey,
        message: &str,
        request_id: Option<&str>,
        code: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(request_id) = request_id else {
            return false;
        };
        if self.chat.tails.on_refused(host, request_id, message, code) {
            tracing::info!(
                request_id,
                ?code,
                message,
                "the daemon refused to follow a file; its Tail box shows why"
            );
            cx.notify();
            return true;
        }
        if self.gate_logs.on_refused(host, request_id, message, code) {
            tracing::info!(
                request_id,
                ?code,
                message,
                "the daemon refused a gate log's view, lines of it or a search"
            );
            cx.notify();
            return true;
        }
        if self.chat.refused_loads.remove(request_id) {
            tracing::debug!(
                request_id,
                "refusal of a load forgotten with its session's other load: taken"
            );
            return true;
        }
        if self.on_chat_reply_refused(message, request_id, cx) {
            return true;
        }
        let chat_refused = self
            .chat
            .sessions
            .iter()
            .find(|(_, chat)| chat.request.as_deref() == Some(request_id))
            .map(|(session_id, _)| session_id.clone());
        let summary_refused = self
            .chat
            .summaries
            .iter()
            .find(|(_, summary)| summary.request() == Some(request_id))
            .map(|(session_id, _)| session_id.clone());
        let Some(session_id) = chat_refused.clone().or(summary_refused) else {
            return false;
        };
        let note = if code == Some(UNSUPPORTED_MESSAGE) {
            tracing::info!(%session_id, "the daemon offers no chat for this session; its chat panes show the terminal");
            if self.sidebar.remember_session_view(
                &session_view_key(host),
                &session_id,
                PaneView::Terminal,
            ) {
                self.save_ui();
            }
            UNSUPPORTED_NOTE.to_owned()
        } else {
            tracing::warn!(%session_id, ?code, message, "the daemon could not load this session's chat; its chat panes show the terminal");
            format!("{LOAD_FAILED_NOTE}{message}")
        };
        self.chat
            .forget_refused_load(&session_id, chat_refused.is_some(), cx);
        self.chat.refuse_phone(&session_id, &note);
        let panes: Vec<String> = self
            .panes
            .iter()
            .filter(|(pane_id, slot)| {
                slot.session() == Some(session_id.as_str())
                    && self.chat.views.get(pane_id).hides_terminal()
            })
            .map(|(pane_id, _)| pane_id.clone())
            .collect();
        for pane_id in panes {
            self.chat.views.set(&pane_id, PaneView::Terminal);
            self.chat.notes.insert(pane_id, note.clone());
        }
        self.sync_chat_loads(cx);
        self.arm_work_strip_repaint(cx);
        self.update_pane_roles(cx);
        cx.notify();
        true
    }

    /// A daemon `Error` that answers one of our chat sends or card answers,
    /// shown inline with no toast. A refused send gives its text back to
    /// the composer before what was typed since, with the daemon's reason
    /// under the composer; a refused answer that took the card box's text
    /// gives it back to that box while its card is up, else to the
    /// composer with the reason under it; a refused answer to a card still
    /// up frees it with the reason on it. Returns whether the error was
    /// ours.
    fn on_chat_reply_refused(
        &mut self,
        message: &str,
        request_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        for (session_id, chat) in &mut self.chat.sessions {
            let Some(refusal) = chat.take_refusal(request_id, message) else {
                continue;
            };
            tracing::info!(%session_id, message, card = ?refusal.card, pull = refusal.pull, "the daemon refused a chat send, card answer or draft pull");
            chat.settle_refusal(refusal, message, cx);
            cx.notify();
            return true;
        }
        false
    }
}
