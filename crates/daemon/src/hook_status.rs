//! Applies agent hook reports to session status and pending input.
//!
//! An agent's hooks arrive through the files and argv its spawn's hook plan
//! injects, whose shim posts to the daemon's hook endpoint, and the agent's
//! plugin maps each payload to a [`HookReport`]. The daemon's own status
//! watcher (`pty_state`) reads the status from the session's screen; these
//! reports are the agent's own. This module orders them, holds the ones that
//! arrive before their session is inserted, and writes them to the record.
//!
//! A hook event can instead carry a live line: a piece of the answer the
//! agent is still writing. That goes to the session's live lines
//! ([`crate::live_lines`]) and never touches the record.

use crate::live_lines::LiveLines;
use crate::server::Hub;
use crate::session::{
    FORK_ORIGIN_DEPTH, ForkOrigin, PendingInsert, PromptOwner, PromptRaise, SessionRecord,
    TurnAlert, TurnEnd, push_recent_action,
};
use agent_api::{AgentPlugin, HookReport, LiveLine, PendingUpdate};
use chrono::{DateTime, Local};
use protocol::{AgentId, SessionStatus};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

/// Bytes of a turn's last assistant message kept on the record.
const LAST_MESSAGE_MAX_BYTES: usize = 8 * 1024;

/// How long a hook event waits for the session it names to be inserted. Past
/// it the event is dropped: the session either spawned long ago or never will.
const PENDING_HOOK_TTL: Duration = Duration::from_secs(30);

/// Most events held for one session id while it is being spawned.
const PENDING_HOOK_MAX_PER_SESSION: usize = 32;

/// Most session ids whose early events are held at once.
const PENDING_HOOK_MAX_SESSIONS: usize = 64;

/// Most body bytes held for one session id; an event larger than this alone
/// is never held.
const PENDING_HOOK_MAX_BYTES_PER_SESSION: usize = 256 * 1024;

/// Most body bytes held across every session id.
const PENDING_HOOK_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The plugin that maps an agent's hook events; `None` when no plugin is
/// registered for the agent.
pub type PluginLookup = fn(&AgentId) -> Option<&'static dyn AgentPlugin>;

/// Which hook layer sent an event: the hooks the spawn's hook plan injects,
/// or a hook in the agent's own user settings (`X-RT-Hook-Source: user`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HookSource {
    Injected,
    User,
}

/// The two hook headers an event travels with on every route, live, held
/// and replayed: its `X-RT-Hook-Time` and its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HookHeaders {
    /// Nanoseconds since the Unix epoch; `None` is the oldest possible.
    pub(crate) time: Option<u128>,
    pub(crate) source: HookSource,
}

impl HookHeaders {
    /// An injected hook's event at `time`.
    #[cfg(test)]
    pub(crate) fn injected(time: Option<u128>) -> Self {
        Self {
            time,
            source: HookSource::Injected,
        }
    }

    /// A user-settings hook's event at `time`.
    #[cfg(test)]
    pub(crate) fn user(time: Option<u128>) -> Self {
        Self {
            time,
            source: HookSource::User,
        }
    }
}

/// What the user-layer rules do with one event before it is mapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserRule {
    /// The event belongs to another conversation below the shell.
    Drop,
    /// The event promotes an unpromoted plain shell, then maps.
    Promote,
    /// The event maps as it is.
    Map,
}

/// The rule for one event from `source` at `event_time` on `record`, the
/// same live and on replay: an injected event maps; a user-layer event
/// pinned to another conversation ([`is_another_conversation`]) is dropped;
/// a user-layer `SessionStart` that would apply on an unpromoted plain shell
/// promotes it first; anything else maps. An event that will apply also
/// notes what it does to the pin's hand-off ([`note_pin_handoff`]).
fn user_rule(
    record: &mut SessionRecord,
    source: HookSource,
    event_time: Option<u128>,
    body: &serde_json::Value,
) -> UserRule {
    if source == HookSource::Injected {
        return UserRule::Map;
    }
    let details = agent_api::hook_vocabulary::details(body);
    if is_another_conversation(record, &details) {
        return UserRule::Drop;
    }
    let applies = would_apply(record, event_time);
    if applies {
        note_pin_handoff(record, &details);
    }
    if details.event == "SessionStart" && is_unpromoted_shell(record) && applies {
        return UserRule::Promote;
    }
    UserRule::Map
}

/// Whether [`user_rule`] drops a user-layer event at `event_time` on
/// `record`, for tests that drive the rule without a hub.
#[cfg(test)]
pub(crate) fn user_rule_drops(
    record: &mut SessionRecord,
    event_time: Option<u128>,
    body: &serde_json::Value,
) -> bool {
    user_rule(record, HookSource::User, event_time, body) == UserRule::Drop
}

/// The hook event's name in `body`, empty when it names none.
fn event_name(body: &serde_json::Value) -> &str {
    body.get("hook_event_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
}

/// Whether a user-layer event belongs to a conversation other than the one
/// driving `record`: while the record is hook-driven, an event naming a
/// different conversation came from an agent the shell's agent ran (every
/// descendant of the PTY inherits its session variables), and must neither
/// take the session over nor end its run. An event naming no conversation is
/// not judged, and neither is the `SessionStart` that spends a hand-off
/// ([`note_pin_handoff`]): the pinned conversation's own end armed it, so the
/// start that follows may name the conversation the run went on in.
///
/// The plugin seam reports a conversation id only for a `SessionStart`, so
/// the id is read with the hook vocabulary's own payload reader.
fn is_another_conversation(
    record: &SessionRecord,
    details: &agent_api::hook_vocabulary::HookDetails,
) -> bool {
    if record.pin_handoff && starts_the_next_conversation(details) {
        return false;
    }
    let Some(id) = details.session_id.as_deref() else {
        return false;
    };
    record.hook_driven && record.conversation_id.as_deref() != Some(id)
}

/// Whether `details` is a `SessionStart` a `/clear`, a `/resume` or a
/// `/branch` began: the sources `clear`, `resume` and `fork`. A nested
/// agent's own such start carries the same source, so it is the hand-off
/// ([`note_pin_handoff`]), not the source, that holds it to the pinned
/// conversation's end.
fn starts_the_next_conversation(details: &agent_api::hook_vocabulary::HookDetails) -> bool {
    details.event == "SessionStart"
        && matches!(details.source.as_deref(), Some("clear" | "resume" | "fork"))
}

/// Note what an event that will apply does to the pin's hand-off: the pinned
/// conversation's own `SessionEnd` for a `/clear` or `/resume` arms it, and
/// the next applied user-source `SessionStart` spends it, whatever source
/// that start carries.
fn note_pin_handoff(record: &mut SessionRecord, details: &agent_api::hook_vocabulary::HookDetails) {
    if ends_the_pinned_conversation(record, details) {
        record.pin_handoff = true;
    } else if details.event == "SessionStart" {
        record.pin_handoff = false;
    }
}

/// Whether `details` is the pinned conversation's own end for a `/clear` or
/// `/resume`: the run goes on in a new conversation, whose start the hand-off
/// then admits.
fn ends_the_pinned_conversation(
    record: &SessionRecord,
    details: &agent_api::hook_vocabulary::HookDetails,
) -> bool {
    let pinned = record.hook_driven && record.conversation_id.is_some();
    pinned
        && details.event == "SessionEnd"
        && matches!(details.reason.as_deref(), Some("clear" | "resume"))
        && details.session_id.as_deref() == record.conversation_id.as_deref()
}

/// Whether an event at `event_time` would be applied to `record` rather than
/// dropped by [`apply_to_record`]'s checks that do not depend on the
/// promotion: it has a usable time, newer than the last one applied, and the
/// record has not ended.
fn would_apply(record: &SessionRecord, event_time: Option<u128>) -> bool {
    let Some(event_time) = event_time else {
        return false;
    };
    record.last_hook_time.is_none_or(|last| event_time > last)
        && !matches!(record.status, SessionStatus::Stopped | SessionStatus::Error)
}

/// Whether `record` is a plain shell no screen sighting, spawn or recovery
/// gave a hook agent, whose hook events therefore map to nothing.
fn is_unpromoted_shell(record: &SessionRecord) -> bool {
    record.mode == protocol::SessionMode::PlainShell && record.hook_agent.is_none()
}

/// Whether `report` names a conversation and `record` now holds it: a
/// discovery waiter for the session has nothing left to find.
fn holds_named_conversation(record: &SessionRecord, report: &HookReport) -> bool {
    report
        .conversation_id
        .as_deref()
        .is_some_and(|id| record.conversation_id.as_deref() == Some(id))
}

/// A user-layer `SessionStart` in an unpromoted plain shell: the agent was
/// started there by hand. The shell is promoted the way a screen sighting
/// promotes it, but no discovery waiter starts, since the event itself names
/// the conversation; the event is then mapped as usual.
fn promote_for_user_hook(hub: &Hub, session_id: &str) {
    let shown = crate::pty_state::promote_plain_shell(&hub.sessions, session_id);
    log_user_promotion(session_id, &shown, false);
}

/// Log a promotion a user-settings hook made; `replayed` when it was held
/// before its session was inserted.
fn log_user_promotion(session_id: &str, shown: &crate::session::ShownAgent, replayed: bool) {
    if *shown != crate::session::ShownAgent::Ignored {
        info!(
            session_id,
            ?shown,
            replayed,
            "plain shell: a user-settings hook reports an agent running in it"
        );
    }
}

/// `text` cut to at most `max_bytes` UTF-8 bytes on a character boundary,
/// ending in `…`, which counts inside the cap. Text within the cap is
/// returned unchanged. A cap too small for the ellipsis keeps that many
/// leading bytes and appends nothing.
#[must_use]
pub fn truncate_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let ellipsis = '…'.len_utf8();
    let mut end = if max_bytes < ellipsis {
        max_bytes
    } else {
        max_bytes - ellipsis
    };
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut cut = text[..end].to_owned();
    if max_bytes >= ellipsis {
        cut.push('…');
    }
    cut
}

/// Apply one mapped hook event to its session.
///
/// `event_time` is the event's `X-RT-Hook-Time`, nanoseconds since the Unix
/// epoch. The ordering check, the stamp and the state writes happen in one
/// registry update, so two concurrent events cannot stamp and then apply out
/// of order. An event at or before the last applied one, or one with no time
/// at all, changes nothing. An unmapped or malformed event never reaches
/// here, so it neither stamps nor drops anything.
///
/// A session that has stopped or errored keeps that status — a hook event
/// still in flight when the session quit must not revive it — but the stamp
/// still advances, so an even older event cannot apply either. The event
/// still marks the session hook-driven: hooks own its promotions from its
/// first applied event on.
///
/// The status moves through [`crate::pty_state::apply_status`], the same
/// helper the PTY watcher's transition uses, inside the same registry update
/// as the ordering check and the `Stopped | Error` guard. One update for the
/// whole event is what keeps two concurrent events in order and stops a
/// terminal status written by the exit path from being revived. `status_since`
/// and the sidecar still come from the registry update; the `Attention` on
/// entry to `AwaitingInput` is sent once the update has returned.
///
/// The report's other fields — a new conversation id, the turn's last
/// message, a failure line, background work — are written under the same
/// update as the status, after the ordering check and the terminal guard; a
/// permission mismatch it carries is logged, and a status change is logged
/// under `event`, the hook event's name. Answers whether the event passed
/// the ordering check.
pub fn apply_signal(
    hub: &Hub,
    session_id: &str,
    event_time: Option<u128>,
    report: &HookReport,
    event: &str,
) -> bool {
    let mut applied = Applied::default();
    let mut start_turns = false;
    let mut promoted = false;
    let mut holds_named = false;
    hub.sessions.update_then(session_id, |record| {
        applied = apply_to_record(record, event_time, report);
        promoted = record.promoted_shell();
        holds_named = holds_named_conversation(record, report);
        // The report joins the pipeline in the same update that ends the
        // turn, so the registry sees a stop line on its way and keeps a
        // provisional line for it to replace.
        if let Some(message) = applied.turn_report.as_deref() {
            start_turns = hub.turns.add_report(session_id, message);
        }
        // The kept-turn bookkeeping runs in the update that orders the
        // event, so a `Stop` cannot close a turn a later submit began
        // between its ordering check and its close.
        note_turn(
            &hub.live_lines,
            session_id,
            report,
            applied.ordered,
            event_time,
        );
        applied
            .turn_alert
            .take()
            .map(|alert| alert.event(session_id))
    });
    log_mismatch(session_id, applied.mismatch.as_ref());
    if let Some((from, to)) = applied.status_change {
        info!(
            session_id,
            event,
            subagent = report.subagent,
            ?from,
            ?to,
            "status set by a hook event"
        );
        debug!(
            target: "status_trace",
            session = %session_id,
            from = ?from,
            to = ?to,
            hook = %event,
            "status changed by a hook event"
        );
    }
    if applied.entered_awaiting {
        crate::pty_state::announce_awaiting_input(session_id, &hub.attention_tx);
    }
    // The hook named the conversation the record now holds, so a discovery
    // waiter for the session has nothing left to find. The record lock is
    // released before the discovery lock is taken.
    if holds_named {
        hub.sessions.discovery().deregister(session_id);
    }
    if applied.agent_exited {
        // A promoted shell's waiter lives only while its agent runs.
        if promoted {
            hub.sessions.discovery().deregister(session_id);
        }
        hub.sessions.announce_agent_exited(session_id);
    }
    if start_turns {
        hub.turns.start(session_id);
    }
    applied.ordered
}

/// Hand one hook event for the inserted session `session_id`, whose record is
/// `record`, to where it goes.
///
/// A live line the record's hook plugin reads from `body` goes to the
/// session's live lines and nowhere else: it never stamps or orders the
/// record, and never changes its status, `hook_driven`, `background` or
/// pending input. Any other event the plugin maps is applied with
/// [`apply_signal`], which also begins, closes or drops the session's kept
/// live lines (`note_turn`); one it does not know changes nothing. An applied event
/// whose conversation id the record now holds stops the session's discovery
/// waiter, if it has one.
///
/// The user-layer rules ([`user_rule`]) run first, on `headers.source`: a
/// user-settings event from another conversation below the shell is dropped,
/// and a user-settings `SessionStart` on an unpromoted plain shell promotes
/// it, with no lock held, before the event is mapped.
pub fn deliver(
    hub: &Hub,
    session_id: &str,
    record: &Mutex<SessionRecord>,
    headers: HookHeaders,
    body: &serde_json::Value,
) {
    let rule = {
        let mut guard = crate::sync::lock(record);
        user_rule(&mut guard, headers.source, headers.time, body)
    };
    match rule {
        UserRule::Drop => {
            debug!(
                target: "status_trace",
                session = %session_id,
                event = event_name(body),
                reason = "another conversation below the shell",
                "hook dropped"
            );
            return;
        }
        UserRule::Promote => promote_for_user_hook(hub, session_id),
        UserRule::Map => {}
    }
    let (line, report) = map_event(hub, record, body);
    if let Some(line) = line {
        hub.live_lines.publish(session_id, line, headers.time);
    } else if let Some(report) = report.and_then(|report| own_copies_only(report, headers.source)) {
        apply_signal(hub, session_id, headers.time, &report, event_name(body));
    }
}

/// `report` as `source` may make it: a background copy inherits the
/// environment of whichever session started the agent's background host, so
/// only the injected hook's own session route says whose copy it is. A
/// user-layer report loses its copy, and is nothing when that is all it says.
fn own_copies_only(mut report: HookReport, source: HookSource) -> Option<HookReport> {
    if source == HookSource::User {
        if report.is_background_copy_only() {
            return None;
        }
        report.background_copy = None;
    }
    Some(report)
}

/// What `report` means for `session_id`'s kept live lines: an agent end, or
/// an agent start that is no compaction, drops them when the event passed
/// the ordering check (`ordered`), and an owner-typed prompt begins keeping
/// its turn's, tagged with the conversation its submit names; `time` is the
/// event's hook time. Live delivery runs it inside [`apply_signal`]'s
/// registry update, and the replay of held events at insert runs it after
/// applying each report, so the two keep the same lines. The live-line lock
/// is a leaf: none of its methods takes another lock.
fn note_turn(
    live_lines: &LiveLines,
    session_id: &str,
    report: &HookReport,
    ordered: bool,
    time: Option<u128>,
) {
    if ordered {
        note_ordered_turn(live_lines, session_id, report, time);
    }
    if let Some(prompt) = report.turn_prompt.as_deref() {
        live_lines.begin_turn(session_id, prompt, report.turn_conversation.clone());
    }
}

/// What an event that passed the ordering check means for `session_id`'s
/// kept turns: an agent end, or an agent start that is no compaction, drops
/// them all, and the main agent's `Stop` (the one report that carries
/// `background`; a subagent's carries none) closes the most recently begun
/// open turn, the one being stopped, since a `Stop` names no prompt; `time`
/// is the `Stop`'s hook time, which a later new message reopens it after.
fn note_ordered_turn(
    live_lines: &LiveLines,
    session_id: &str,
    report: &HookReport,
    time: Option<u128>,
) {
    let ends = (report.agent_started && !report.conversation_kept) || report.agent_ended;
    if ends {
        live_lines.forget(session_id);
    } else if report.background.is_some() {
        live_lines.close_newest_turn(session_id, time);
    }
}

/// The live line or the report `record`'s hook plugin maps `body` to, read
/// under the record lock; neither when the record has no plugin.
fn map_event(
    hub: &Hub,
    record: &Mutex<SessionRecord>,
    body: &serde_json::Value,
) -> (Option<LiveLine>, Option<HookReport>) {
    let record = crate::sync::lock(record);
    hub.pending_hooks.map_for_record(&record, body)
}

/// What applying one hook event to a record did.
#[derive(Debug, Default)]
pub(crate) struct Applied {
    /// The record entered `AwaitingInput`.
    pub(crate) entered_awaiting: bool,
    /// The status the event moved the record from and to, when it moved it.
    pub(crate) status_change: Option<(SessionStatus, SessionStatus)>,
    /// The expected and reported permission modes, when a prompt's differ.
    pub(crate) mismatch: Option<(String, String)>,
    /// The agent inside the session's shell ended, and its end is to be
    /// announced (see [`SessionRecord::end_agent_in_shell`]).
    pub(crate) agent_exited: bool,
    /// The trimmed last message of a main-agent `Stop` in an interactive
    /// session, for the turn pipeline to summarize.
    pub(crate) turn_report: Option<String>,
    /// The alert a held turn end kept, when the event landed its `Idle`.
    pub(crate) turn_alert: Option<TurnAlert>,
    /// The event passed the ordering check: it was newer than the record's
    /// last, or a late raiser's stop.
    pub(crate) ordered: bool,
}

/// The background flag of a `Stop` that holds its turn end: a main `Stop` on a
/// `Working` record with a live screen, whose `Idle` the status watcher can
/// still decide. `StopFailure` reports no flag: nothing can send the agent
/// back after it. Any other record's `Stop` applies at once.
fn holds_turn_end(record: &SessionRecord, report: &HookReport) -> Option<bool> {
    report
        .background
        .filter(|_| record.status == SessionStatus::Working && record.screen.is_some())
}

/// Hold a `Stop` at `event_time` on `record`, replacing any earlier one, whose
/// alert stands until a new one arrives.
fn hold_turn_end(record: &mut SessionRecord, background: bool, event_time: u128) {
    let earlier = record.turn_end.take();
    if earlier.is_some() {
        info!(session_id = %record.id, why = "replaced", "turn end dropped");
    }
    record.turn_end = Some(TurnEnd {
        event_time,
        background,
        alert: earlier.and_then(|held| held.alert),
        held_at: tokio::time::Instant::now(),
    });
    info!(session_id = %record.id, background, "turn end held");
}

/// Land the turn end `record` holds at `Idle`, its flag kept when
/// `keep_background`; answers the alert it held.
fn land_turn_end(
    record: &mut SessionRecord,
    keep_background: bool,
    how: &'static str,
) -> Option<TurnAlert> {
    let held = record.turn_end.take()?;
    crate::pty_state::apply_status(record, SessionStatus::Idle);
    record.background = keep_background && held.background;
    info!(session_id = %record.id, how, "turn end landed");
    held.alert
}

/// Forget the turn end `record` holds, as a hook event's.
fn drop_turn_end(record: &mut SessionRecord) {
    if record.turn_end.take().is_some() {
        info!(session_id = %record.id, why = "hook", "turn end dropped");
    }
}

/// What a main-agent event other than a `Stop` that holds does to a held turn
/// end; answers the alert when it lands one. A subagent's turn is not the main
/// agent's, so its events neither drop nor resolve one.
fn settle_turn_end(record: &mut SessionRecord, report: &HookReport) -> Option<TurnAlert> {
    if report.subagent {
        return None;
    }
    if report.weak_idle {
        return land_turn_end(record, true, "weak_idle");
    }
    if report.status == Some(SessionStatus::Working) {
        drop_turn_end(record);
    }
    None
}

/// The message a main-agent `Stop` ended an interactive session's turn
/// with, trimmed; `None` for any other event or an empty message.
fn turn_report(record: &SessionRecord, report: &HookReport) -> Option<String> {
    if report.subagent || record.mode != protocol::SessionMode::Interactive {
        return None;
    }
    let message = report.last_message.as_deref()?.trim();
    (!message.is_empty()).then(|| message.to_owned())
}

/// Whether `report` confirms the main agent's turn, so a `Working` the screen
/// promoted counts as one: a prompt or a tool call (each maps to `Working`)
/// or a turn end (a `Stop`, which reports its background flag, or a
/// `StopFailure`, which reports its failure). A subagent's event confirms
/// nothing of the main agent's.
fn confirms_turn(report: &HookReport) -> bool {
    !report.subagent
        && (report.status == Some(SessionStatus::Working)
            || report.background.is_some()
            || report.failure.is_some())
}

/// Apply one mapped event to `record`: the ordering check, the stamp and the
/// state writes, as [`apply_signal`] and the pending-event replay both need.
/// A report that carries only a background copy is kept in the record's list
/// whatever its order, and neither stamps nor changes anything else.
pub(crate) fn apply_to_record(
    record: &mut SessionRecord,
    event_time: Option<u128>,
    report: &HookReport,
) -> Applied {
    let Some(event_time) = event_time else {
        return Applied::default();
    };
    if report.is_background_copy_only() {
        keep_background_copy(record, report);
        return Applied::default();
    }
    if record.last_hook_time.is_some_and(|last| event_time <= last)
        && !late_raiser_stop(record, report, event_time)
    {
        return Applied::default();
    }
    record.last_hook_time = Some(
        record
            .last_hook_time
            .map_or(event_time, |last| last.max(event_time)),
    );
    if !report.subagent {
        record.main_hook_time = Some(event_time);
    }
    record.hook_driven = true;
    if matches!(record.status, SessionStatus::Stopped | SessionStatus::Error) {
        return Applied {
            ordered: true,
            ..Applied::default()
        };
    }
    let from = record.status;
    let mut applied = apply_report(record, report, event_time);
    applied.status_change = (record.status != from).then_some((from, record.status));
    applied
}

/// The state writes of one ordered event on a running `record`.
fn apply_report(record: &mut SessionRecord, report: &HookReport, event_time: u128) -> Applied {
    let from = record.status;
    if confirms_turn(report) {
        record.turn_unconfirmed = false;
    }
    // An agent typed into its shell starts a new run: the leaf names it again
    // and the run's end will be announced.
    if report.agent_started {
        record.start_agent_in_shell();
        drop_turn_end(record);
    }
    // A shell outlives the CLI whose hooks drive it: once that CLI ends, its
    // hooks stop arriving and the shell classifier owns the status again.
    // Clearing `hook_driven` flips the shell's watcher
    // (`pty_state::watch_plain_shell`) back to its classifier, re-seeded from
    // the record, whose `SHELL_IDLE_AFTER` silence ends a stale `Working`; an
    // `AwaitingInput` ends here, since the agent that asked has ended and no
    // other event would demote it.
    // An agent typed into its shell at spawn ends the same way, and its end
    // is announced once per run. A `/clear` or a `/resume` ends only the
    // conversation: the agent runs on and starts the next one at once.
    let mut agent_exited = false;
    let mut turn_alert = None;
    if report.agent_ended && record.shell_hosted() {
        record.hook_driven = false;
        if record.status == SessionStatus::AwaitingInput {
            crate::pty_state::apply_status(record, SessionStatus::Idle);
            record.clear_pending();
        }
        turn_alert = land_turn_end(record, false, "agent_end");
        // The agent's background work ended with it, and the shell's watcher
        // never reads the flag, so nothing else would clear it.
        record.background = false;
        agent_exited = record.end_agent_in_shell();
        if agent_exited {
            // The title the agent painted named it, not the shell it ran in;
            // one the shell set for itself is kept.
            crate::osc_title::clear_agent_title(&mut record.terminal_title, &record.agent);
        }
    }
    if subagent_stop_ends_its_prompt(record, report) {
        end_subagents_prompt(record);
    } else if leaves_pending_alone(record, report) {
        return Applied {
            entered_awaiting: false,
            status_change: None,
            mismatch: apply_details(record, report, event_time),
            agent_exited,
            turn_report: turn_report(record, report),
            turn_alert,
            ordered: true,
        };
    }
    turn_alert = turn_alert.or_else(|| settle_turn_end(record, report));
    // A subagent's turn is not the main agent's: it works on while the main
    // agent is idle and ends while the main agent works, so its events never
    // promote the session into `Working` or end a turn at `Idle`.
    let entered_awaiting = if let Some(background) = holds_turn_end(record, report) {
        hold_turn_end(record, background, event_time);
        false
    } else {
        report
            .status
            .filter(|status| {
                !(report.subagent && matches!(status, SessionStatus::Working | SessionStatus::Idle))
            })
            .is_some_and(|status| apply_reported_status(record, status, report.subagent))
    };
    apply_pending(record, report, event_time, from);
    Applied {
        entered_awaiting,
        status_change: None,
        mismatch: apply_details(record, report, event_time),
        agent_exited,
        turn_report: turn_report(record, report),
        turn_alert,
        ordered: true,
    }
}

/// Apply a hook's reported status to `record`, keeping the background flag a
/// subagent's prompt must not drop: a session idle with work still running
/// stays flagged while the prompt waits, so the screen's `Idle` that ends the
/// wait keeps it (`spared_background` in `pty_state`), as a spared main
/// `Stop`'s is kept. Any other write clears the flag, as every status change
/// does.
fn apply_reported_status(
    record: &mut SessionRecord,
    status: SessionStatus,
    subagent: bool,
) -> bool {
    let keep = subagent
        && status == SessionStatus::AwaitingInput
        && record.status == SessionStatus::Idle
        && record.background;
    let entered = crate::pty_state::apply_status(record, status);
    if keep && entered {
        record.background = true;
    }
    entered
}

/// Write what `report` says about the pending prompt. Whose prompt it is goes
/// with it: a subagent's view ends only a prompt that is not main's. A `Set`
/// records its raise, which the screen watcher's draw guard counts from; a
/// question or plan that replaces its own prompt from the same agent while
/// the record was already `AwaitingInput` (`from`, the status before this
/// event: a question's `PermissionRequest` after its `PreToolUse`) keeps the
/// first raise. Any other `Set`, a second permission of the same tool
/// included, is a fresh raise. A `KeepOr` fill records none, and one with no
/// `agent_id` cannot say whose prompt it fills.
fn apply_pending(
    record: &mut SessionRecord,
    report: &HookReport,
    event_time: u128,
    from: SessionStatus,
) {
    match &report.pending {
        PendingUpdate::Clear => record.clear_pending(),
        PendingUpdate::Keep => {}
        PendingUpdate::Set(pending) => {
            let owner = if report.subagent {
                PromptOwner::Subagent
            } else {
                PromptOwner::Main
            };
            let tool = agent_api::hook_vocabulary::pending_tool(pending);
            let same_prompt = from == SessionStatus::AwaitingInput
                && matches!(
                    pending,
                    protocol::PendingInput::Question { .. }
                        | protocol::PendingInput::PlanApproval { .. }
                )
                && record.pending_owner == owner
                && record
                    .pending_input
                    .as_ref()
                    .is_some_and(|old| agent_api::hook_vocabulary::pending_tool(old) == tool);
            let raise = record
                .pending_raise
                .filter(|_| same_prompt)
                .unwrap_or(PromptRaise {
                    event_time,
                    at: tokio::time::Instant::now(),
                    raiser: report
                        .agent_id
                        .as_deref()
                        .filter(|_| report.subagent)
                        .map(PromptRaise::agent_key),
                });
            record.pending_input = Some(pending.clone());
            record.pending_owner = owner;
            record.pending_raise = Some(raise);
        }
        PendingUpdate::KeepOr(pending) => {
            if record.pending_input.is_none() {
                record.pending_input = Some(pending.clone());
                record.pending_owner = if report.subagent {
                    PromptOwner::Subagent
                } else {
                    PromptOwner::Unknown
                };
                record.pending_raise = None;
            }
        }
    }
}

/// Whether `report` is main's turn end (a `Stop` or a `StopFailure`) over a
/// wait it must leave alone: one a subagent raised, one a label-less
/// notification filled, one the screen raised with nothing pending, or main's
/// own prompt whose tool has not finished. A question, plan or permission
/// outlives the turn that ended beside it: its own tool's
/// `PostToolUse`/`PostToolUseFailure` ends it, an answer from the chat, the
/// screen seeing the dialog go, or the agent exiting.
fn spares_a_wait_not_mains(record: &SessionRecord, report: &HookReport) -> bool {
    let main_turn_end =
        !report.subagent && (report.background.is_some() || report.failure.is_some());
    main_turn_end
        && record.status == SessionStatus::AwaitingInput
        && !main_turn_end_ends_the_wait(record)
}

/// Whether main's turn end is the answer to the prompt `record` waits on: a
/// prompt naming no tool has nothing left to finish.
fn main_turn_end_ends_the_wait(record: &SessionRecord) -> bool {
    record.pending_owner == PromptOwner::Main
        && record
            .pending_input
            .as_ref()
            .is_some_and(|pending| agent_api::hook_vocabulary::pending_tool(pending).is_none())
}

/// Whether `report` is the stop of the subagent whose prompt `record` holds,
/// which ends it: a subagent's prompt outlives main's turn end and main's
/// other tools, and one nobody answered through us (it was answered in the
/// subagent's own view, or the agent was stopped) dies with its subagent. A
/// prompt with no stored raiser (a subagent's notification filled the slot)
/// is no stop's to end, nor is another subagent's prompt or main's: the CLI
/// fires a nameless prompt-suggestion stop after every `Stop`.
fn subagent_stop_ends_its_prompt(record: &SessionRecord, report: &HookReport) -> bool {
    if !report.subagent_stopped
        || record.pending_owner != PromptOwner::Subagent
        || record.pending_input.is_none()
    {
        return false;
    }
    let stopped = report.agent_id.as_deref().map(PromptRaise::agent_key);
    record
        .pending_raise
        .and_then(|raise| raise.raiser)
        .is_some_and(|raiser| stopped == Some(raiser))
}

/// Whether `report`, stamped `event_time` at or before the record's last
/// event, is still applied: the raiser's stop ending its prompt, newer than
/// the raise. Its end sets off a task notification the CLI stamps later,
/// whose `UserPromptSubmit` can land first; the raiser sends nothing after
/// its stop, so no later state is overwritten. Every other stale event is
/// dropped.
fn late_raiser_stop(record: &SessionRecord, report: &HookReport, event_time: u128) -> bool {
    subagent_stop_ends_its_prompt(record, report)
        && record
            .pending_raise
            .is_some_and(|raise| raise.event_time < event_time)
}

/// End the subagent's prompt `record` holds as main's own tool ending it
/// would: the prompt and its owner go, and a wait on it leaves for `Working`.
fn end_subagents_prompt(record: &mut SessionRecord) {
    record.clear_pending();
    if record.status == SessionStatus::AwaitingInput {
        crate::pty_state::apply_status(record, SessionStatus::Working);
    }
}

/// Whether an event must leave the record's status and pending input alone,
/// because the main agent's prompt is still waiting.
///
/// A subagent's event never ends or replaces a pending prompt: its tool calls
/// fire the same hooks while the main agent waits on the user, and its own
/// permission request counts only when no prompt is waiting, a wait the
/// screen raised included (a pending value left beside another status is
/// stale and is replaced). A delivered event (the agent's own background
/// result arriving as a prompt, [`HookReport::delivered`]) is ignored while
/// the record is `AwaitingInput`, whether a hook raised the wait with a
/// pending prompt or the screen raised it with none: nobody answered it. A
/// weak idle (an idle the agent reports while it may still be waiting) is
/// ignored only while a prompt is pending; with none, it ends the wait.
///
/// A prompt a tool owns ends only when that tool finishes: tools run in
/// parallel, so a `Glob`'s `PostToolUse` can land after an `AskUserQuestion`'s
/// `PreToolUse`, and clearing the question there let the `permission_prompt`
/// notification 6 s later word a permission its prompt never asked for. A
/// `PostToolUse` that names no tool clears as it always has.
///
/// Main's turn end leaves a wait it does not answer alone
/// ([`spares_a_wait_not_mains`]), main's own prompt included while its tool
/// still runs.
fn leaves_pending_alone(record: &SessionRecord, report: &HookReport) -> bool {
    if spares_a_wait_not_mains(record, report) {
        return true;
    }
    if record.status == SessionStatus::AwaitingInput && report.delivered {
        return true;
    }
    let Some(pending) = record.pending_input.as_ref() else {
        return false;
    };
    if record.status != SessionStatus::AwaitingInput {
        return false;
    }
    if report.spares_pending() {
        return true;
    }
    matches!(
        (
            agent_api::hook_vocabulary::pending_tool(pending),
            report.finished_tool.as_deref(),
        ),
        (Some(own), Some(finished)) if own != finished
    )
}

/// Warn about a hook-reported permission mode that differs from the spawn's.
fn log_mismatch(session_id: &str, mismatch: Option<&(String, String)>) {
    if let Some((expected, reported)) = mismatch {
        warn!(
            session_id,
            expected, reported, "hook permission mode differs from the spawn's"
        );
    }
}

/// One hook event that arrived before its session was inserted: its raw
/// body and the hook layer that sent it, run through the user-layer rules
/// and mapped by the session's plugin once the record exists.
#[derive(Debug, Clone)]
struct PendingHook {
    at: Instant,
    /// Arrival order across every session, which decides the oldest session
    /// to evict; two arrivals can share one `Instant`.
    seq: u64,
    event_time: Option<u128>,
    source: HookSource,
    body: serde_json::Value,
    /// The body's length in bytes as it arrived.
    len: usize,
}

/// The held events by session id, and the arrival counter.
#[derive(Default)]
struct Held {
    sessions: HashMap<String, Vec<PendingHook>>,
    next_seq: u64,
}

/// Hook events that arrived for a session id the registry did not hold yet,
/// i.e. a spawn in flight, held as raw bodies: which plugin maps them is
/// known only once the record exists. Bounded by [`PENDING_HOOK_TTL`], the
/// count caps and the byte caps; an event is mapped and applied when the
/// spawn inserts its record, and dropped when it expires or a cap evicts it.
#[derive(Clone)]
pub struct PendingHooks {
    held: Arc<std::sync::Mutex<Held>>,
    plugins: PluginLookup,
}

impl Default for PendingHooks {
    fn default() -> Self {
        Self::with_plugins(agent_registry::plugin)
    }
}

/// The options `record`'s hook events are mapped with. A shell hosting a
/// recovered agent (a hook agent, no agent in its spawn config) maps with the
/// selection its recovery stored, its options always present, even empty;
/// every other record with the options its spawn recorded (none for a record
/// without a spawn config).
fn hook_options(record: &SessionRecord) -> Option<&protocol::OptionValues> {
    let spawn_selection = record
        .spawn_config
        .as_ref()
        .and_then(|spawn| spawn.agent.as_ref());
    if record.hook_agent.is_some() && spawn_selection.is_none() {
        return Some(&record.hook_options);
    }
    spawn_selection.map(|selection| &selection.options)
}

impl PendingHooks {
    /// An empty buffer whose events are mapped by the plugin `plugins`
    /// answers for a record's hook agent.
    #[must_use]
    pub fn with_plugins(plugins: PluginLookup) -> Self {
        Self {
            held: Arc::default(),
            plugins,
        }
    }

    /// The live line or, failing that, the report `record`'s hook plugin maps
    /// `body` to, the report with the options [`hook_options`] gives it. A
    /// plain shell maps with its hook agent, so one without a hook agent maps
    /// nothing.
    pub(crate) fn map_for_record(
        &self,
        record: &SessionRecord,
        body: &serde_json::Value,
    ) -> (Option<LiveLine>, Option<HookReport>) {
        let Some(plugin) = self.plugin_for(record) else {
            return (None, None);
        };
        if let Some(line) = plugin.map_live_line(body) {
            (Some(line), None)
        } else {
            (None, plugin.map_hook_event(body, hook_options(record)))
        }
    }

    /// The plugin that reads `record`'s hook events: its hook agent's. A
    /// plain shell without a hook agent has none, and an unregistered agent
    /// has none and is logged.
    pub(crate) fn plugin_for(&self, record: &SessionRecord) -> Option<&'static dyn AgentPlugin> {
        let agent = record.hook_plugin_agent()?;
        let plugin = (self.plugins)(&agent);
        if plugin.is_none() {
            warn!(
                session_id = %record.id,
                "no agent plugin `{}` is registered; its hook event is not mapped",
                agent.0
            );
        }
        plugin
    }

    /// Hold the raw event `body`, `len` bytes long, sent with `headers`, for
    /// `session_id` until its spawn inserts the session.
    ///
    /// The buffer lock is also the insert's lock: an event either lands in
    /// the buffer before the insert takes it (and is replayed into the
    /// record with the same user-layer rules as live), or this call finds the
    /// session registered and hands the event to [`deliver`] with its source.
    /// Neither order can drop it.
    pub fn defer(
        &self,
        hub: &Hub,
        session_id: &str,
        headers: HookHeaders,
        body: serde_json::Value,
        len: usize,
    ) {
        let mut held = crate::sync::lock(&self.held);
        let now = Instant::now();
        prune_expired(&mut held.sessions, now);
        if let Some(record) = hub.sessions.get(session_id) {
            drop(held);
            deliver(hub, session_id, &record, headers, &body);
            return;
        }
        if len > PENDING_HOOK_MAX_BYTES_PER_SESSION {
            debug!(
                session_id,
                len, "hook event larger than the held-event cap dropped"
            );
            return;
        }
        let seq = held.next_seq;
        held.next_seq += 1;
        hold(
            &mut held.sessions,
            session_id,
            PendingHook {
                at: now,
                seq,
                event_time: headers.time,
                source: headers.source,
                body,
                len,
            },
        );
        debug!(session_id, "hook event held until its session is inserted");
    }

    /// Insert `record` with every held event for its id replayed into it,
    /// under the buffer lock so a concurrent [`Self::defer`] cannot land
    /// between the take and the insert. Each event, in arrival order, runs
    /// the same user-layer rules as live ([`user_rule`]) against the record
    /// as the earlier events left it: one from another conversation is
    /// dropped, and a user-settings `SessionStart` promotes an unpromoted
    /// plain shell on the owned record; then it is mapped by the record's
    /// hook plugin as live delivery maps it: a live line is kept and sent as
    /// [`deliver`] does, and a report is applied and runs the same turn
    /// bookkeeping (`note_turn`), so a held `UserPromptSubmit` begins its
    /// kept turn and its held lines are kept, in held order. No status is
    /// broadcast or announced: the publish's snapshot carries the result. When a replayed event named
    /// the conversation the record ends up holding, the session's discovery
    /// waiter is stopped once the buffer lock is released.
    ///
    /// Answers whether the record still holds an `AwaitingInput` prompt
    /// after the whole replay, so the caller raises its one `Attention`
    /// after publishing the session: a later event in the buffer may have
    /// cleared the prompt an earlier one set.
    pub fn insert_with_pending<'a>(
        &self,
        hub: &'a Hub,
        mut record: SessionRecord,
    ) -> (PendingInsert<'a>, bool) {
        let session_id = record.id.clone();
        let mut held = crate::sync::lock(&self.held);
        prune_expired(&mut held.sessions, Instant::now());
        let events = held.sessions.remove(&session_id).unwrap_or_default();
        let holds_named = self.replay(hub, &mut record, events);
        let awaiting =
            record.status == SessionStatus::AwaitingInput && record.pending_input.is_some();
        let pending = hub.sessions.insert_pending(record);
        drop(held);
        if holds_named {
            hub.sessions.discovery().deregister(&session_id);
        }
        (pending, awaiting)
    }

    /// Apply `events`, in arrival order, to the owned `record` and its
    /// session's live lines in `hub`, and answer whether one named a
    /// conversation the record holds once it was applied.
    fn replay(&self, hub: &Hub, record: &mut SessionRecord, events: Vec<PendingHook>) -> bool {
        let mut holds_named = false;
        for event in events {
            match user_rule(record, event.source, event.event_time, &event.body) {
                UserRule::Drop => continue,
                UserRule::Promote => {
                    let shown = record.agent_shown_in_plain_shell();
                    log_user_promotion(&record.id, &shown, true);
                }
                UserRule::Map => {}
            }
            let (line, report) = self.map_for_record(record, &event.body);
            if let Some(line) = line {
                hub.live_lines.publish(&record.id, line, event.event_time);
                continue;
            }
            let Some(report) = report.and_then(|report| own_copies_only(report, event.source))
            else {
                continue;
            };
            // An agent's end held before its session was published has no
            // client that saw it start, so it is not announced.
            let applied = apply_to_record(record, event.event_time, &report);
            log_mismatch(&record.id, applied.mismatch.as_ref());
            holds_named |= holds_named_conversation(record, &report);
            note_turn(
                &hub.live_lines,
                &record.id,
                &report,
                applied.ordered,
                event.event_time,
            );
        }
        holds_named
    }

    /// The hook times of the events held for `session_id`, oldest first.
    #[cfg(test)]
    pub(crate) fn held_times(&self, session_id: &str) -> Vec<Option<u128>> {
        crate::sync::lock(&self.held)
            .sessions
            .get(session_id)
            .map(|events| events.iter().map(|event| event.event_time).collect())
            .unwrap_or_default()
    }
}

/// Add `event` to `session_id`'s held events, first evicting what the caps
/// make room for: the oldest session at the session cap, the session's
/// oldest events at its count and byte caps, then the oldest other sessions
/// at the total byte cap. `event` itself fits the per-session byte cap.
fn hold(sessions: &mut HashMap<String, Vec<PendingHook>>, session_id: &str, event: PendingHook) {
    if !sessions.contains_key(session_id) && sessions.len() >= PENDING_HOOK_MAX_SESSIONS {
        evict_oldest_session(sessions, session_id);
    }
    if let Some(events) = sessions.get_mut(session_id) {
        while !events.is_empty()
            && (events.len() >= PENDING_HOOK_MAX_PER_SESSION
                || held_bytes(events) + event.len > PENDING_HOOK_MAX_BYTES_PER_SESSION)
        {
            events.remove(0);
        }
    }
    while sessions
        .values()
        .map(|events| held_bytes(events))
        .sum::<usize>()
        + event.len
        > PENDING_HOOK_MAX_BYTES
    {
        if !evict_oldest_session(sessions, session_id) {
            break;
        }
    }
    sessions
        .entry(session_id.to_owned())
        .or_default()
        .push(event);
}

/// The body bytes `events` hold.
fn held_bytes(events: &[PendingHook]) -> usize {
    events.iter().map(|event| event.len).sum()
}

/// Drop the session other than `keep` whose newest held event arrived first,
/// answering whether there was one.
fn evict_oldest_session(sessions: &mut HashMap<String, Vec<PendingHook>>, keep: &str) -> bool {
    let oldest = sessions
        .iter()
        .filter(|(id, _)| id.as_str() != keep)
        .min_by_key(|(_, events)| events.last().map(|event| event.seq))
        .map(|(id, _)| id.clone());
    let Some(oldest) = oldest else {
        return false;
    };
    sessions.remove(&oldest);
    debug!(session_id = %oldest, "held hook events evicted to make room");
    true
}

/// Drop held events older than [`PENDING_HOOK_TTL`], and the ids left with
/// none.
fn prune_expired(sessions: &mut HashMap<String, Vec<PendingHook>>, now: Instant) {
    sessions.retain(|session_id, events| {
        let before = events.len();
        events.retain(|event| now.saturating_duration_since(event.at) < PENDING_HOOK_TTL);
        let expired = before - events.len();
        if expired > 0 {
            debug!(
                session_id,
                expired, "held hook events expired before their session was inserted"
            );
        }
        !events.is_empty()
    });
}

/// Write the report's fields beyond its status and pending input, answering
/// the permission mismatch it carries.
///
/// `event_time` (the same nanoseconds-since-the-epoch the caller ordered the
/// event by) stamps a task the stop reports for the first time and fixes a
/// wakeup's fire time, so a replayed event keeps the moment it happened.
pub(crate) fn apply_details(
    record: &mut SessionRecord,
    report: &HookReport,
    event_time: u128,
) -> Option<(String, String)> {
    if let Some(id) = report.conversation_id.as_deref() {
        let fork_copy = report.background_copy.as_deref() == Some(id);
        update_conversation_id(record, id, fork_copy);
    }
    keep_background_copy(record, report);
    // A subagent's turn end is not the main agent's.
    if !report.subagent
        && let Some(message) = report.last_message.as_deref()
    {
        store_last_message(record, message);
    }
    // Only the main agent's turn end says whether work runs on. The status is
    // already `Idle` here, in the same update, unless the `Stop` was held: its
    // turn end then carries the flag until `Idle` lands.
    if let Some(background) = report.background.filter(|_| record.turn_end.is_none()) {
        record.background = background;
    }
    // The work the same turn end listed, with the lists it reported.
    if let Some(work) = &report.stop_work {
        match i64::try_from(event_time)
            .ok()
            .map(DateTime::from_timestamp_nanos)
        {
            Some(at) => record.work.apply_stop(work, &at.with_timezone(&Local)),
            None => {
                debug!(
                    event_time,
                    "the event time does not fit a nanosecond timestamp; the stop's work was not recorded"
                );
            }
        }
    }
    if let Some(line) = &report.failure {
        push_recent_action(record, line.clone());
    }
    report.permission_mismatch.clone()
}

/// A report naming a conversation moves the record to its id. A resumed one
/// reports the id it already had, so the write is a no-op; a value that is
/// not a plain id is refused, since it later becomes the agent's resume argument
/// and a transcript path. A background fork copy's start (`fork_copy`) that
/// moves a known id keeps the conversations it left in the record's fork
/// origin, at most [`FORK_ORIGIN_DEPTH`]; any other move clears the origin.
fn update_conversation_id(record: &mut SessionRecord, id: &str, fork_copy: bool) {
    if !agent_api::is_plain_id(id) || record.conversation_id.as_deref() == Some(id) {
        return;
    }
    record.fork_origin = (fork_copy && record.conversation_id.is_some()).then(|| {
        let mut earlier = record.conversation_candidates();
        earlier.truncate(FORK_ORIGIN_DEPTH);
        ForkOrigin {
            copy: id.to_owned(),
            earlier,
        }
    });
    record.conversation_id = Some(id.to_owned());
}

/// A report naming a background copy adds its id to the record's list, once; a
/// value that is not a plain id is refused, since it later becomes an argument
/// of the agent's program.
fn keep_background_copy(record: &mut SessionRecord, report: &HookReport) {
    if let Some(id) = report.background_copy.as_deref()
        && agent_api::is_plain_id(id)
        && !record.background_copies.iter().any(|copy| copy == id)
    {
        record.background_copies.push(id.to_owned());
    }
}

/// A turn's end keeps the message the turn ended with. An empty message
/// keeps the previous one; a message is capped so it cannot grow the record
/// without bound.
fn store_last_message(record: &mut SessionRecord, message: &str) {
    let message = message.trim();
    if !message.is_empty() {
        record.last_assistant_message = Some(truncate_bytes(message, LAST_MESSAGE_MAX_BYTES));
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use protocol::{PendingInput, SessionMode};
    use serde_json::{Value, json};

    /// The report Claude's plugin maps `body` to, for a session with no
    /// spawn options.
    fn report(body: &Value) -> HookReport {
        agent_registry::plugin(&agent_registry::default_agent())
            .expect("Claude is registered")
            .map_hook_event(body, None)
            .expect("the payload maps to a report")
    }

    /// A `MakeWriter` that keeps what a subscriber formats, for the
    /// `status_trace` tests.
    #[derive(Clone, Default)]
    struct LogCapture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for LogCapture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("the log buffer is not poisoned")
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl tracing_subscriber::fmt::MakeWriter<'_> for LogCapture {
        type Writer = Self;

        fn make_writer(&self) -> Self::Writer {
            self.clone()
        }
    }

    impl LogCapture {
        fn text(&self) -> String {
            let bytes = self.0.lock().expect("the log buffer is not poisoned");
            String::from_utf8_lossy(&bytes).into_owned()
        }
    }

    /// The subscriber a `status_trace` test captures with, filtered as the
    /// Detailed logging switch raises it.
    fn status_trace_subscriber(capture: LogCapture) -> impl tracing::Subscriber + Send + Sync {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("status_trace=debug"))
            .with_ansi(false)
            .with_writer(capture)
            .finish()
    }

    #[test]
    fn a_hook_status_change_logs_its_cause() {
        let (hub, _scratch) = test_agent_hub("status-trace-hook");
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.last_hook_time = Some(1);
        hub.sessions.insert(record);
        let capture = LogCapture::default();
        let _guard = tracing::subscriber::set_default(status_trace_subscriber(capture.clone()));
        let body = json!({"hook_event_name": "UserPromptSubmit", "prompt": "hello"});
        apply_signal(&hub, "s1", Some(10), &report(&body), "UserPromptSubmit");
        let text = capture.text();
        assert!(
            text.contains("status changed by a hook event"),
            "the hook's cause line is missing: {text}"
        );
        assert!(text.contains("hook=UserPromptSubmit"), "{text}");
        assert!(text.contains("to=Working"), "{text}");
        assert!(text.contains("session=s1"), "{text}");
    }

    /// The main agent's open permission prompt, last stamped at 1.
    fn record_with_open_prompt() -> SessionRecord {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::AwaitingInput;
        record.pending_input = Some(main_prompt());
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        record
    }

    fn main_prompt() -> PendingInput {
        PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "cargo build".to_owned(),
        }
    }

    /// Apply `body` to `record` at hook time `time`, as the hook route does.
    fn apply_body(record: &mut SessionRecord, time: u128, body: &Value) -> Applied {
        apply_to_record(record, Some(time), &report(body))
    }

    /// A record a `PreToolUse` of `AskUserQuestion` has just made wait, stamped at 2.
    fn record_asking_a_question() -> SessionRecord {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        let question = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{
                "question": "Step 2 of 20. Did it pair?",
                "header": "Step 2",
                "multiSelect": false,
                "options": [
                    {"label": "Pass"}, {"label": "Fail"}, {"label": "Skip"}, {"label": "Stop for now"},
                ],
            }]},
        });
        apply_body(&mut record, 2, &question);
        record
    }

    /// The order a real 2.1.319 fires for `[Glob, AskUserQuestion]`: the sibling
    /// ends after the question's `PreToolUse`, and `Notification` comes 6.4 s on.
    #[test]
    fn a_sibling_tool_ending_keeps_the_pending_question() {
        let mut record = record_asking_a_question();
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "PostToolUse", "tool_name": "Glob"}),
        );
        apply_body(
            &mut record,
            4,
            &json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
                "message": "Claude needs your permission",
            }),
        );
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            matches!(
                &record.pending_input,
                Some(PendingInput::Question { questions })
                    if questions.len() == 1
                        && questions[0].options == ["Pass", "Fail", "Skip", "Stop for now"]
            ),
            "the question is still what is pending: {:?}",
            record.pending_input
        );
    }

    /// Code Mode hands a finished script's result to the main agent as a
    /// `UserPromptSubmit` that names its `source`, while a question another
    /// script asked still waits: nobody answered it.
    #[test]
    fn a_delivered_event_keeps_the_pending_question() {
        let mut record = record_asking_a_question();
        let applied = apply_body(
            &mut record,
            3,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "source": "poll_event",
                "prompt": "<event kind=\"repl-eval\" eval=\"5\" status=\"settled\">\n<result>slept</result>\n</event>",
            }),
        );
        assert!(
            applied.status_change.is_none(),
            "the delivered event moved the status: {:?}",
            applied.status_change
        );
        assert!(
            !applied.entered_awaiting,
            "the delivered event entered AwaitingInput"
        );
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "a delivered event ended the unanswered question"
        );
        assert!(
            matches!(record.pending_input, Some(PendingInput::Question { .. })),
            "the question is no longer pending: {:?}",
            record.pending_input
        );
    }

    /// A wait the screen raised has no pending prompt; a delivered event
    /// still answers nobody, so it leaves the wait alone.
    #[test]
    fn a_delivered_event_keeps_a_screen_raised_wait() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::AwaitingInput;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        let applied = apply_body(
            &mut record,
            2,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "prompt": "<task-notification>\n<task-id>task-1</task-id>\n</task-notification>",
            }),
        );
        assert!(
            applied.status_change.is_none(),
            "the delivered event moved the status: {:?}",
            applied.status_change
        );
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "a delivered event ended the screen-raised wait"
        );
    }

    /// A prompt the owner types carries no `source`, and it is the owner
    /// answering: the question is gone.
    #[test]
    fn a_typed_prompt_still_ends_a_waiting_question() {
        let mut record = record_asking_a_question();
        apply_body(
            &mut record,
            3,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "prompt": "go on",
            }),
        );
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.pending_input, None);
    }

    /// A delivered event with nothing waiting maps as any prompt does.
    #[test]
    fn a_delivered_event_with_nothing_pending_still_marks_working() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Idle;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(
            &mut record,
            2,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "source": "poll_event",
                "prompt": "<event kind=\"repl-eval\" eval=\"7\" status=\"settled\">\n<result>done</result>\n</event>",
            }),
        );
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.pending_input, None);
    }

    /// Claude fires this `Notification` for every dialog, a question's too, so
    /// with nothing pending its bare text says nothing about the kind.
    #[expect(
        clippy::panic,
        reason = "the test asserts which prompt kind is pending, with a diagnostic"
    )]
    #[test]
    fn a_bare_permission_notification_does_not_word_a_permission() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::AwaitingInput;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(
            &mut record,
            2,
            &json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
                "message": "Claude needs your permission",
            }),
        );
        let Some(PendingInput::Other { message }) = &record.pending_input else {
            panic!("expected an unnamed prompt: {:?}", record.pending_input);
        };
        assert!(
            !message.to_lowercase().contains("permission"),
            "the prompt on screen may be a question: {message}"
        );
    }

    /// The question's own tool ending is what ends its prompt.
    #[test]
    fn the_tools_own_post_tool_use_ends_its_pending_question() {
        let mut record = record_asking_a_question();
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "PostToolUse", "tool_name": "AskUserQuestion"}),
        );
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.pending_input, None);
    }

    /// A stored prompt's tool name is capped, so the report's must be capped
    /// the same way or the tool cannot match its own `PostToolUse`.
    #[test]
    fn a_long_tool_names_own_post_tool_use_ends_its_prompt() {
        let long = "t".repeat(500);
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(
            &mut record,
            2,
            &json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": long.clone(),
                "tool_input": {"command": "ls"},
            }),
        );
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "PostToolUse", "tool_name": long}),
        );
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.pending_input, None);
    }

    /// An empty `tool_name` names no tool, so it clears as a missing one does.
    #[test]
    fn a_post_tool_use_naming_no_tool_clears_the_prompt() {
        for name in [json!(""), json!(null)] {
            let mut record = record_asking_a_question();
            apply_body(
                &mut record,
                3,
                &json!({"hook_event_name": "PostToolUse", "tool_name": name}),
            );
            assert_eq!(record.status, SessionStatus::Working, "{name}");
            assert_eq!(record.pending_input, None, "{name}");
        }
        let mut record = record_asking_a_question();
        apply_body(&mut record, 3, &json!({"hook_event_name": "PostToolUse"}));
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.pending_input, None);
    }

    #[test]
    fn subagent_post_tool_use_keeps_the_main_prompt() {
        let mut record = record_with_open_prompt();
        let body = json!({
            "hook_event_name": "PostToolUse",
            "agent_id": "a0123456789abcdef",
            "agent_type": "Explore",
            "tool_name": "Read",
        });
        apply_body(&mut record, 2, &body);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert_eq!(record.pending_input, Some(main_prompt()));
    }

    #[test]
    fn subagent_permission_request_does_not_replace_the_main_prompt() {
        let mut record = record_with_open_prompt();
        let body = json!({
            "hook_event_name": "PermissionRequest",
            "agent_id": "a0123456789abcdef",
            "tool_name": "Write",
            "tool_input": {"file_path": "notes.txt"},
        });
        apply_body(&mut record, 2, &body);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert_eq!(record.pending_input, Some(main_prompt()));
    }

    #[test]
    fn subagent_permission_request_sets_a_prompt_over_a_stale_pending_value() {
        let mut record = record_with_open_prompt();
        record.status = SessionStatus::Working;
        let body = json!({
            "hook_event_name": "PermissionRequest",
            "agent_id": "a0123456789abcdef",
            "tool_name": "Write",
            "tool_input": {"file_path": "notes.txt"},
        });
        apply_body(&mut record, 2, &body);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            matches!(
                &record.pending_input,
                Some(PendingInput::Permission { tool_name, .. }) if tool_name == "Write"
            ),
            "the subagent's prompt replaces the stale value: {:?}",
            record.pending_input
        );
    }

    #[test]
    fn subagent_permission_request_sets_a_prompt_when_none_is_pending() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        let body = json!({
            "hook_event_name": "PermissionRequest",
            "agent_id": "a0123456789abcdef",
            "tool_name": "Write",
            "tool_input": {"file_path": "notes.txt"},
        });
        apply_body(&mut record, 2, &body);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            matches!(
                &record.pending_input,
                Some(PendingInput::Permission { tool_name, .. }) if tool_name == "Write"
            ),
            "the subagent's prompt is pending: {:?}",
            record.pending_input
        );
    }

    /// A `SubagentStop` of subagent `agent_id`, or of one its payload does not
    /// name.
    fn subagent_stop(agent_id: Option<&str>) -> Value {
        let mut body = json!({
            "hook_event_name": "SubagentStop",
            "agent_type": "general-purpose",
            "stop_hook_active": false,
            "last_assistant_message": "sub done",
        });
        if let Some(id) = agent_id {
            body["agent_id"] = json!(id);
        }
        body
    }

    /// A record whose prompt subagent `agent_id`'s Bash `PermissionRequest`
    /// raised, at 2.
    fn record_with_a_prompt_raised_by(agent_id: &str) -> SessionRecord {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        let request = json!({
            "hook_event_name": "PermissionRequest",
            "agent_id": agent_id,
            "agent_type": "general-purpose",
            "tool_name": "Bash",
            "tool_input": {"command": "mkdir sub-dir"},
        });
        apply_body(&mut record, 2, &request);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert_eq!(record.pending_owner, PromptOwner::Subagent);
        record
    }

    #[test]
    fn a_subagents_stop_clears_the_prompt_it_raised() {
        let mut record = record_with_a_prompt_raised_by("A");
        apply_body(&mut record, 3, &subagent_stop(Some("A")));
        assert_eq!(
            record.pending_input, None,
            "the raiser's stop kept its prompt"
        );
        assert_eq!(
            record.pending_owner,
            PromptOwner::Main,
            "the clear kept the owner"
        );
        assert_eq!(record.pending_raise, None);
        assert_eq!(record.status, SessionStatus::Working);
    }

    #[test]
    fn another_subagents_stop_leaves_the_prompt() {
        let mut record = record_with_a_prompt_raised_by("A");
        apply_body(&mut record, 3, &subagent_stop(Some("B")));
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            matches!(
                &record.pending_input,
                Some(PendingInput::Permission { tool_name, .. }) if tool_name == "Bash"
            ),
            "another subagent's stop ended A's prompt: {:?}",
            record.pending_input
        );
        assert_eq!(record.pending_owner, PromptOwner::Subagent);
    }

    #[test]
    fn a_subagent_stop_never_clears_a_main_prompt() {
        for stop in [subagent_stop(Some("A")), subagent_stop(None)] {
            let mut record = record_with_open_prompt();
            apply_body(&mut record, 2, &stop);
            assert_eq!(record.status, SessionStatus::AwaitingInput, "{stop}");
            assert_eq!(record.pending_input, Some(main_prompt()), "{stop}");
            assert_eq!(record.pending_owner, PromptOwner::Main, "{stop}");
        }
    }

    /// Only a subagent's notification fill leaves a subagent's prompt with no
    /// stored raiser (a payload with no `agent_id` raises main's), and no
    /// subagent's stop may end it: the CLI's prompt-suggestion stop fires
    /// 1.5-2 s after every `Stop`.
    #[test]
    fn a_subagent_stop_leaves_a_filled_prompt_with_no_raiser() {
        for stop in [subagent_stop(Some("B")), subagent_stop(None)] {
            let mut filled = crate::history::test_support::record("s1", SessionMode::Interactive);
            filled.status = SessionStatus::Working;
            filled.last_hook_time = Some(1);
            filled.hook_driven = true;
            let notification = json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
                "message": "Claude needs your permission to use Bash",
                "agent_id": "A",
            });
            apply_body(&mut filled, 2, &notification);
            assert_eq!(filled.pending_owner, PromptOwner::Subagent, "{stop}");
            assert_eq!(filled.pending_raise, None, "{stop}");
            filled.status = SessionStatus::AwaitingInput;
            apply_body(&mut filled, 3, &stop);
            assert_eq!(filled.status, SessionStatus::AwaitingInput, "{stop}");
            assert!(
                filled.pending_input.is_some(),
                "a stop ended a prompt with no raiser: {stop}"
            );
            assert_eq!(filled.pending_owner, PromptOwner::Subagent, "{stop}");
        }
    }

    /// The raiser's `SubagentStop` can land after the task notification its
    /// end set off, which is stamped later: it still ends the prompt it raised,
    /// while a stop older than the raise stays dropped.
    #[test]
    fn a_late_raiser_stop_clears_its_prompt() {
        let delivered = json!({
            "hook_event_name": "UserPromptSubmit",
            "prompt": "<task-notification>\n<task-id>A</task-id>\n</task-notification>",
        });
        let mut record = record_with_a_prompt_raised_by("A");
        apply_body(&mut record, 5, &delivered);
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "the delivery answers nobody"
        );
        apply_body(&mut record, 4, &subagent_stop(Some("A")));
        assert_eq!(
            record.pending_input, None,
            "the late raiser's stop kept its prompt"
        );
        assert_eq!(record.pending_owner, PromptOwner::Main);
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(
            record.last_hook_time,
            Some(5),
            "a late event never moves the stamp back"
        );

        let mut older = record_with_a_prompt_raised_by("A");
        apply_body(&mut older, 5, &delivered);
        apply_body(&mut older, 1, &subagent_stop(Some("A")));
        assert_eq!(older.status, SessionStatus::AwaitingInput);
        assert!(
            older.pending_input.is_some(),
            "a stop older than the raise ended it"
        );
        assert_eq!(older.last_hook_time, Some(5));
    }

    /// Claude's Agent tool always backgrounds: main's `PostToolUse(Agent)`
    /// fires at the launch, not when the agent finishes.
    #[test]
    fn an_async_agent_launch_leaves_the_subagents_prompt() {
        let mut record = record_with_a_prompt_raised_by("A");
        apply_body(
            &mut record,
            3,
            &json!({
                "hook_event_name": "PostToolUse",
                "tool_name": "Agent",
                "tool_input": {"description": "Make a folder", "subagent_type": "general-purpose"},
                "tool_response": {"isAsync": true, "status": "async_launched", "agentId": "B"},
            }),
        );
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            record.pending_input.is_some(),
            "the launch ended the subagent's prompt"
        );
        assert_eq!(record.pending_owner, PromptOwner::Subagent);
    }

    fn subagent_permission_request() -> Value {
        json!({
            "hook_event_name": "PermissionRequest",
            "agent_id": "a0123456789abcdef",
            "tool_name": "Write",
            "tool_input": {"file_path": "notes.txt"},
        })
    }

    fn main_permission_request() -> Value {
        json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "Write",
            "tool_input": {"file_path": "notes.txt"},
        })
    }

    /// A record whose prompt a subagent's `PermissionRequest` raised, at 2.
    fn record_with_a_subagents_prompt() -> SessionRecord {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(&mut record, 2, &subagent_permission_request());
        record
    }

    #[test]
    fn a_subagent_raised_prompt_is_owned_by_the_subagent() {
        let record = record_with_a_subagents_prompt();
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            record.pending_input.is_some(),
            "the subagent's prompt is pending"
        );
        assert_eq!(
            record.pending_owner,
            PromptOwner::Subagent,
            "none pending: owned by the subagent"
        );

        // Over a stale value beside another status, the subagent's replaces it.
        let mut stale = record_with_open_prompt();
        stale.status = SessionStatus::Working;
        apply_body(&mut stale, 2, &subagent_permission_request());
        assert_eq!(stale.status, SessionStatus::AwaitingInput);
        assert_eq!(
            stale.pending_owner,
            PromptOwner::Subagent,
            "stale value: owned by the subagent"
        );
    }

    #[test]
    fn a_main_prompt_is_owned_by_main() {
        let mut working = crate::history::test_support::record("s1", SessionMode::Interactive);
        working.status = SessionStatus::Working;
        working.last_hook_time = Some(1);
        working.hook_driven = true;
        apply_body(&mut working, 2, &main_permission_request());
        assert_eq!(working.status, SessionStatus::AwaitingInput);
        assert!(working.pending_input.is_some(), "main's prompt is pending");
        assert_eq!(
            working.pending_owner,
            PromptOwner::Main,
            "main's prompt owned by a subagent"
        );

        // Main's prompt replacing a stale subagent's value takes it over.
        let mut stale = record_with_a_subagents_prompt();
        stale.status = SessionStatus::Working;
        apply_body(&mut stale, 3, &main_permission_request());
        assert_eq!(stale.status, SessionStatus::AwaitingInput);
        assert_eq!(
            stale.pending_owner,
            PromptOwner::Main,
            "main's prompt kept the subagent as its owner"
        );

        // A subagent's event over main's open prompt leaves it main's.
        let mut open = record_with_open_prompt();
        apply_body(&mut open, 2, &subagent_permission_request());
        assert_eq!(open.pending_input, Some(main_prompt()));
        assert_eq!(
            open.pending_owner,
            PromptOwner::Main,
            "a subagent's event took main's prompt over"
        );
    }

    #[test]
    fn a_subagents_keep_or_fills_an_empty_prompt_as_its_own() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        let notification = json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "Claude needs your permission to use Write",
            "agent_id": "a0123456789abcdef",
        });
        assert!(
            matches!(report(&notification).pending, PendingUpdate::KeepOr(_)),
            "a permission notification keeps or fills the prompt"
        );
        apply_body(&mut record, 2, &notification);
        assert!(
            record.pending_input.is_some(),
            "the empty slot was not filled"
        );
        assert_eq!(
            record.pending_owner,
            PromptOwner::Subagent,
            "the subagent's prompt is not owned by it"
        );
    }

    #[test]
    fn clearing_a_prompt_resets_its_owner() {
        // A main hook that ends the prompt.
        let mut record = record_with_a_subagents_prompt();
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on"}),
        );
        assert_eq!(record.pending_input, None);
        assert_eq!(
            record.pending_owner,
            PromptOwner::Main,
            "a main hook's clear kept the owner"
        );

        // The helper every other clearing path calls.
        let mut direct = record_with_a_subagents_prompt();
        direct.clear_pending();
        assert_eq!(direct.pending_input, None);
        assert_eq!(
            direct.pending_owner,
            PromptOwner::Main,
            "clear_pending kept the owner"
        );
    }

    /// A main `Stop` with no running work.
    fn bare_main_stop() -> Value {
        json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "started",
            "background_tasks": [],
            "session_crons": [],
        })
    }

    /// A `permission_prompt` notification with no `agent_id`.
    fn label_less_notification() -> Value {
        json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "Claude needs your permission",
        })
    }

    /// Main's turn ending is not the answer to a subagent's prompt: the
    /// prompt stays waiting, and the turn's report is still taken.
    #[test]
    fn a_main_stop_leaves_a_subagents_prompt_waiting() {
        let mut record = record_with_a_subagents_prompt();
        let applied = apply_body(&mut record, 3, &bare_main_stop());
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            record.pending_input.is_some(),
            "main's Stop ended the subagent's prompt"
        );
        assert_eq!(record.pending_owner, PromptOwner::Subagent);
        assert_eq!(applied.turn_report.as_deref(), Some("started"));
    }

    #[test]
    fn a_stop_failure_leaves_a_subagents_prompt_waiting() {
        let mut record = record_with_a_subagents_prompt();
        let body = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        apply_body(&mut record, 3, &body);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            record.pending_input.is_some(),
            "main's StopFailure ended the subagent's prompt"
        );
        assert_eq!(record.pending_owner, PromptOwner::Subagent);
    }

    /// Main's own prompt outlives the turn that ended beside it: its tool has
    /// not finished, so the prompt is still waiting, and the turn's report is
    /// taken all the same.
    #[test]
    fn a_main_stop_keeps_mains_prompt_while_its_tool_runs() {
        let mut record = record_with_open_prompt();
        let applied = apply_body(&mut record, 2, &bare_main_stop());
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "main's Stop ended a prompt whose tool still runs"
        );
        assert_eq!(record.pending_input, Some(main_prompt()));
        assert_eq!(applied.turn_report.as_deref(), Some("started"));
    }

    #[test]
    fn a_main_stop_failure_keeps_mains_prompt_while_its_tool_runs() {
        let mut record = record_with_open_prompt();
        let body = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        apply_body(&mut record, 2, &body);
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "main's StopFailure ended a prompt whose tool still runs"
        );
        assert_eq!(record.pending_input, Some(main_prompt()));
    }

    /// A prompt naming no tool has nothing left to finish, so the turn end is
    /// the answer to it.
    #[test]
    fn a_main_stop_ends_a_main_prompt_that_names_no_tool() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::AwaitingInput;
        record.pending_input = Some(PendingInput::Other {
            message: "waiting on an answer".to_owned(),
        });
        record.pending_owner = PromptOwner::Main;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(&mut record, 2, &bare_main_stop());
        assert_eq!(record.status, SessionStatus::Idle);
        assert_eq!(record.pending_input, None);
    }

    /// The sequence Code Mode runs: a question, another script's delivered
    /// result, a sibling tool's end, the turn's `Stop`, and finally the
    /// question's own tool finishing.
    #[test]
    fn a_delivered_turn_ending_keeps_the_question() {
        let mut record = record_asking_a_question();
        apply_body(
            &mut record,
            3,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "source": "poll_event",
                "prompt": "<event kind=\"repl-eval\" eval=\"5\" status=\"settled\">\n<result>slept</result>\n</event>",
            }),
        );
        apply_body(
            &mut record,
            4,
            &json!({"hook_event_name": "PostToolUse", "tool_name": "REPL"}),
        );
        apply_body(&mut record, 5, &bare_main_stop());
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "the turn's end ended the unanswered question"
        );
        assert!(
            matches!(record.pending_input, Some(PendingInput::Question { .. })),
            "the question is no longer pending: {:?}",
            record.pending_input
        );
        apply_body(
            &mut record,
            6,
            &json!({"hook_event_name": "PostToolUse", "tool_name": "AskUserQuestion"}),
        );
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.pending_input, None);
    }

    /// A wait the screen raised names no prompt, so it may be a subagent's
    /// dialog: main's turn end leaves it to the screen.
    #[test]
    fn a_main_stop_leaves_a_screen_raised_wait() {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::AwaitingInput;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(&mut record, 2, &bare_main_stop());
        assert_eq!(
            record.status,
            SessionStatus::AwaitingInput,
            "main's Stop ended a wait the screen raised"
        );
    }

    #[test]
    fn a_label_less_notification_keeps_a_subagents_prompt_and_owner() {
        let mut record = record_with_a_subagents_prompt();
        apply_body(&mut record, 3, &label_less_notification());
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            matches!(
                &record.pending_input,
                Some(PendingInput::Permission { tool_name, .. }) if tool_name == "Write"
            ),
            "the notification relabelled the prompt: {:?}",
            record.pending_input
        );
        assert_eq!(record.pending_owner, PromptOwner::Subagent);
    }

    #[test]
    fn a_label_less_notification_fills_an_empty_prompt_as_unknown() {
        let mut record = turn_record();
        apply_body(&mut record, 2, &label_less_notification());
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert!(
            matches!(record.pending_input, Some(PendingInput::Other { .. })),
            "the empty slot was not filled: {:?}",
            record.pending_input
        );
        assert_eq!(
            record.pending_owner,
            PromptOwner::Unknown,
            "a label-less notification named the prompt's owner"
        );
    }

    /// The raise a `Set` writes, kept across its own tool's later `Set`.
    fn raise_time(record: &SessionRecord) -> Option<u128> {
        record.pending_raise.map(|raise| raise.event_time)
    }

    #[test]
    fn a_set_records_its_raise_and_keep_or_records_none() {
        let mut record = turn_record();
        apply_body(&mut record, 2, &main_permission_request());
        assert_eq!(raise_time(&record), Some(2), "the Set recorded no raise");

        // A question's `PermissionRequest` after its own `PreToolUse` is the
        // same prompt: the raise stays the first one's.
        let mut asked = record_asking_a_question();
        assert_eq!(raise_time(&asked), Some(2));
        apply_body(
            &mut asked,
            3,
            &json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "AskUserQuestion",
                "tool_input": {"questions": []},
            }),
        );
        assert_eq!(raise_time(&asked), Some(2), "the same prompt was restamped");

        // Another tool's prompt is a new raise.
        apply_body(&mut asked, 4, &main_permission_request());
        assert_eq!(raise_time(&asked), Some(4), "another tool kept the raise");

        let mut filled = turn_record();
        apply_body(&mut filled, 2, &label_less_notification());
        assert!(
            filled.pending_input.is_some(),
            "the empty slot was not filled"
        );
        assert_eq!(raise_time(&filled), None, "a KeepOr fill recorded a raise");
    }

    /// A second dialog of the same tool is a prompt of its own: its draw
    /// guard counts from its own hook.
    #[test]
    fn a_second_tool_permission_gets_its_own_raise() {
        let mut record = turn_record();
        apply_body(&mut record, 2, &main_permission_request());
        apply_body(&mut record, 3, &main_permission_request());
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert_eq!(
            raise_time(&record),
            Some(3),
            "the second permission kept the first one's raise"
        );
    }

    /// A question re-reported while it waits is the same prompt: the raise
    /// stays the first one's.
    #[test]
    fn a_repeated_question_keeps_its_raise() {
        let question = json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": []},
        });
        let mut record = turn_record();
        apply_body(&mut record, 2, &question);
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        apply_body(&mut record, 3, &question);
        assert_eq!(
            raise_time(&record),
            Some(2),
            "the same question was restamped"
        );
    }

    #[test]
    fn clear_pending_clears_the_raise() {
        let mut record = record_with_a_subagents_prompt();
        assert_eq!(raise_time(&record), Some(2), "the Set recorded no raise");
        record.clear_pending();
        assert_eq!(record.pending_raise, None);
    }

    #[test]
    fn main_agent_post_tool_use_still_clears_the_prompt() {
        // `agent_type` alone marks a main agent run with `--agent`, and an
        // empty `agent_id` names no subagent.
        let bodies = [
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
            json!({"hook_event_name": "PostToolUse", "agent_type": "reviewer"}),
            json!({"hook_event_name": "PostToolUse", "agent_id": ""}),
        ];
        for body in bodies {
            let mut record = record_with_open_prompt();
            apply_body(&mut record, 2, &body);
            assert_eq!(record.status, SessionStatus::Working, "{body}");
            assert_eq!(record.pending_input, None, "{body}");
        }
    }

    fn idle_prompt() -> Value {
        json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"})
    }

    #[test]
    fn idle_prompt_over_an_open_prompt_is_ignored() {
        let mut record = record_with_open_prompt();
        apply_body(&mut record, 2, &idle_prompt());
        assert_eq!(record.status, SessionStatus::AwaitingInput);
        assert_eq!(record.pending_input, Some(main_prompt()));
    }

    #[test]
    fn idle_prompt_without_a_prompt_still_idles() {
        let mut working = crate::history::test_support::record("s1", SessionMode::Interactive);
        working.status = SessionStatus::Working;
        apply_body(&mut working, 2, &idle_prompt());
        assert_eq!(working.status, SessionStatus::Idle);

        let mut awaiting = record_with_open_prompt();
        awaiting.pending_input = None;
        apply_body(&mut awaiting, 2, &idle_prompt());
        assert_eq!(
            awaiting.status,
            SessionStatus::Idle,
            "nothing pending: the idle notification ends the wait"
        );
    }

    /// A plain shell outlives the CLI whose hooks drive it, so its `SessionEnd`
    /// is the last word on the question that CLI asked: the agent is gone and
    /// no other event would end the wait.
    #[test]
    fn a_plain_shell_session_end_ends_a_hook_prompt() {
        let mut record = crate::history::test_support::record("s1", SessionMode::PlainShell);
        record.status = SessionStatus::AwaitingInput;
        record.pending_input = Some(main_prompt());
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        apply_body(
            &mut record,
            2,
            &json!({"hook_event_name": "SessionEnd", "reason": "prompt_input_exit"}),
        );
        assert_eq!(
            record.status,
            SessionStatus::Idle,
            "the ended agent's question is over"
        );
        assert_eq!(record.pending_input, None, "the prompt left with the agent");
        assert!(
            !record.hook_driven,
            "the shell classifier owns the status again"
        );
    }

    /// An interactive Claude session whose PTY child is the shell, hook-driven
    /// mid-turn, its leaf naming the agent.
    fn agent_in_shell_record() -> SessionRecord {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.agent_in_shell = true;
        record.shell_label = Some("pwsh".to_owned());
        record.program_name = Some("claude".to_owned());
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        record
    }

    fn session_end() -> Value {
        json!({"hook_event_name": "SessionEnd", "reason": "prompt_input_exit"})
    }

    fn session_start() -> Value {
        json!({"hook_event_name": "SessionStart", "source": "startup"})
    }

    #[test]
    fn session_end_on_an_agent_in_shell_record_clears_its_work() {
        let mut record = agent_in_shell_record();
        let tasks = json!([{"id": "b1", "type": "shell", "status": "running"}]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        assert_eq!(record.work.tasks.len(), 1, "the stop's running task");
        apply_body(&mut record, 3, &session_end());
        assert_eq!(
            record.work,
            crate::background_work::BackgroundWork::default(),
            "the agent's work ended with it"
        );
    }

    /// An agent-in-shell record at `Idle` whose last turn left work running.
    fn background_idle_agent_in_shell_record() -> SessionRecord {
        let mut record = agent_in_shell_record();
        record.status = SessionStatus::Idle;
        record.background = true;
        record
    }

    #[test]
    fn session_end_on_a_shell_hosted_record_clears_its_background() {
        let mut record = background_idle_agent_in_shell_record();
        apply_body(&mut record, 2, &session_end());
        assert!(
            !record.background,
            "the agent's background work ended with it"
        );
    }

    #[test]
    fn a_clear_session_end_keeps_the_background() {
        let mut record = background_idle_agent_in_shell_record();
        let clear = json!({"hook_event_name": "SessionEnd", "reason": "clear"});
        apply_body(&mut record, 2, &clear);
        assert!(record.background, "the agent runs on after a /clear");
    }

    #[test]
    fn a_resume_session_end_keeps_the_background() {
        let mut record = background_idle_agent_in_shell_record();
        let resume = json!({"hook_event_name": "SessionEnd", "reason": "resume"});
        apply_body(&mut record, 2, &resume);
        assert!(record.background, "the agent runs on after a /resume");
    }

    #[test]
    fn session_end_clears_an_agent_in_shell_records_title() {
        let mut record = agent_in_shell_record();
        record.terminal_title = Some("✳ Claude Code".to_owned());
        assert!(
            apply_body(&mut record, 2, &session_end()).agent_exited,
            "the agent's end is announced"
        );
        assert_eq!(
            record.terminal_title, None,
            "the agent's title left with it"
        );
    }

    #[test]
    fn session_end_keeps_a_title_the_shell_set() {
        let mut record = agent_in_shell_record();
        record.terminal_title = Some("MINGW64:/c".to_owned());
        assert!(
            apply_body(&mut record, 2, &session_end()).agent_exited,
            "the agent's end is announced"
        );
        assert_eq!(
            record.terminal_title.as_deref(),
            Some("MINGW64:/c"),
            "the shell's own title is kept"
        );
    }

    #[test]
    fn session_end_on_an_agent_in_shell_record_leaves_hook_driven_and_announces_once() {
        let mut record = agent_in_shell_record();
        record.status = SessionStatus::AwaitingInput;
        record.pending_input = Some(main_prompt());
        assert!(
            apply_body(&mut record, 2, &session_end()).agent_exited,
            "the agent's end is announced"
        );
        assert!(!record.hook_driven, "the shell classifier owns the status");
        assert_eq!(record.status, SessionStatus::Idle);
        assert_eq!(record.pending_input, None, "the prompt left with the agent");
        assert!(
            !apply_body(&mut record, 3, &session_end()).agent_exited,
            "a second end of the same run announces nothing"
        );

        let mut shell = crate::history::test_support::record("s2", SessionMode::PlainShell);
        shell.hook_driven = true;
        assert!(
            !apply_body(&mut shell, 2, &session_end()).agent_exited,
            "a plain shell's agent was typed by its user"
        );
        let mut direct = record_with_open_prompt();
        assert!(!apply_body(&mut direct, 2, &session_end()).agent_exited);
        assert!(
            direct.hook_driven,
            "an agent that is the PTY child keeps its hooks"
        );
    }

    /// `/clear` ends one conversation and starts the next in the same run:
    /// the agent is still running.
    #[test]
    fn a_clear_session_end_is_not_an_agent_exit() {
        let mut record = agent_in_shell_record();
        let clear = json!({"hook_event_name": "SessionEnd", "reason": "clear"});
        assert!(
            !apply_body(&mut record, 2, &clear).agent_exited,
            "a cleared conversation announces no exit"
        );
        assert!(record.hook_driven, "the agent's hooks still drive it");
        assert_eq!(record.program_name.as_deref(), Some("claude"));
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "SessionStart", "source": "clear"}),
        );
        assert!(
            apply_body(&mut record, 4, &session_end()).agent_exited,
            "the run's real end is announced"
        );
    }

    /// `/resume` swaps the conversation under the same run: the agent is
    /// still running.
    #[test]
    fn a_resume_session_end_is_not_an_agent_exit() {
        let mut record = agent_in_shell_record();
        let resume = json!({"hook_event_name": "SessionEnd", "reason": "resume"});
        assert!(
            !apply_body(&mut record, 2, &resume).agent_exited,
            "a resumed conversation announces no exit"
        );
        assert!(record.hook_driven, "the agent's hooks still drive it");
        assert_eq!(record.program_name.as_deref(), Some("claude"));
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "SessionStart", "source": "resume"}),
        );
        assert!(
            apply_body(&mut record, 4, &session_end()).agent_exited,
            "the run's real end is announced"
        );
    }

    #[test]
    fn a_new_session_start_rearms_the_announcement() {
        let mut record = agent_in_shell_record();
        assert!(apply_body(&mut record, 2, &session_end()).agent_exited);
        assert!(!apply_body(&mut record, 3, &session_start()).agent_exited);
        assert!(record.hook_driven, "the new run's hooks drive the session");
        assert!(
            apply_body(&mut record, 4, &session_end()).agent_exited,
            "the next run's end is announced again"
        );
    }

    #[test]
    fn program_name_follows_the_child() {
        let mut record = agent_in_shell_record();
        apply_body(&mut record, 2, &session_end());
        assert_eq!(
            record.program_name.as_deref(),
            Some("pwsh"),
            "the shell is what runs once the agent ended"
        );
        apply_body(&mut record, 3, &session_start());
        assert_eq!(
            record.program_name.as_deref(),
            Some("claude"),
            "the agent runs again"
        );
    }

    /// A hook-driven record mid-turn, last stamped at 1.
    fn turn_record() -> SessionRecord {
        let mut record = crate::history::test_support::record("s1", SessionMode::Interactive);
        record.status = SessionStatus::Working;
        record.last_hook_time = Some(1);
        record.hook_driven = true;
        record
    }

    /// [`turn_record`] with a live screen, which a `Stop` is held on.
    fn screened_record() -> SessionRecord {
        let mut record = turn_record();
        record.screen = Some(Arc::new(Mutex::new(crate::screen::Screen::new(80, 24))));
        record
    }

    /// [`screened_record`] holding the turn end of a `Stop` at hook time 2
    /// that reported a running shell.
    fn held_record() -> SessionRecord {
        let mut record = screened_record();
        let tasks = json!([{"id": "b1", "type": "shell", "status": "running"}]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        record
    }

    fn held_time(record: &SessionRecord) -> Option<u128> {
        record.turn_end.as_ref().map(|held| held.event_time)
    }

    #[test]
    fn a_main_stop_on_a_screen_holds_its_turn_end() {
        let record = held_record();
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(held_time(&record), Some(2));
        assert!(!record.background, "the flag waits for Idle");
        assert!(
            record.turn_end.as_ref().is_some_and(|held| held.background),
            "the held turn end carries the flag"
        );
        assert_eq!(record.last_assistant_message.as_deref(), Some("started"));
        assert_eq!(record.last_hook_time, Some(2));
    }

    #[test]
    fn a_stop_failure_lands_idle_at_once() {
        let mut record = screened_record();
        let body = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        apply_body(&mut record, 2, &body);
        assert_eq!(record.status, SessionStatus::Idle);
        assert_eq!(held_time(&record), None);
    }

    #[test]
    fn a_stop_on_a_record_not_working_applies_at_once() {
        let mut record = screened_record();
        record.status = SessionStatus::Idle;
        let tasks = json!([{"id": "b1", "type": "shell", "status": "running"}]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(record.background, "the flag applies at once");
        assert_eq!(held_time(&record), None);
    }

    #[test]
    fn a_stop_with_no_screen_applies_at_once() {
        let mut record = turn_record();
        let tasks = json!([{"id": "b1", "type": "shell", "status": "running"}]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(record.background, "the flag applies at once");
        assert_eq!(held_time(&record), None);
    }

    #[test]
    fn a_main_tool_event_drops_a_held_turn_end() {
        let mut record = held_record();
        let body = json!({"hook_event_name": "PostToolUse", "tool_name": "Read"});
        apply_body(&mut record, 3, &body);
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(held_time(&record), None);
    }

    #[test]
    fn a_subagent_event_leaves_a_held_turn_end() {
        let mut record = held_record();
        let tool = json!({
            "hook_event_name": "PostToolUse",
            "agent_id": "a0123456789abcdef",
            "agent_type": "Explore",
            "tool_name": "Read",
        });
        apply_body(&mut record, 3, &tool);
        let stop = json!({
            "hook_event_name": "Stop",
            "agent_id": "a0123456789abcdef",
            "agent_type": "Explore",
        });
        apply_body(&mut record, 4, &stop);
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(held_time(&record), Some(2));
    }

    #[test]
    fn a_session_start_clears_a_held_turn_end() {
        let mut record = held_record();
        let body = json!({"hook_event_name": "SessionStart", "source": "compact"});
        apply_body(&mut record, 3, &body);
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(held_time(&record), None);
    }

    #[test]
    fn an_agent_end_consumes_a_held_turn_end() {
        let mut record = held_record();
        record.mode = SessionMode::PlainShell;
        let applied = apply_body(&mut record, 3, &session_end());
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(!record.background, "the agent's work ended with it");
        assert_eq!(held_time(&record), None);
        assert_eq!(
            applied.status_change,
            Some((SessionStatus::Working, SessionStatus::Idle))
        );
    }

    #[test]
    fn a_weak_idle_consumes_a_held_turn_end() {
        let mut record = held_record();
        apply_body(&mut record, 3, &idle_prompt());
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(record.background, "the held flag lands");
        assert_eq!(held_time(&record), None);
    }

    fn parked_alert() -> TurnAlert {
        TurnAlert {
            kind: None,
            notification: "parked".to_owned(),
            source: protocol::SummarySource::Model,
        }
    }

    #[test]
    fn a_later_stop_keeps_the_parked_alert() {
        let mut record = held_record();
        if let Some(held) = record.turn_end.as_mut() {
            held.alert = Some(parked_alert());
        }
        apply_body(&mut record, 3, &main_stop(&json!([]), &json!([])));
        assert_eq!(held_time(&record), Some(3));
        assert!(
            record
                .turn_end
                .as_ref()
                .is_some_and(|held| held.alert.is_some()),
            "the alert survives until a new one arrives"
        );
    }

    #[test]
    fn a_stop_failure_on_a_held_turn_end_keeps_its_alert_and_background() {
        let (hub, _scratch) = test_agent_hub("stop-failure-held");
        let mut record = held_record();
        if let Some(held) = record.turn_end.as_mut() {
            held.alert = Some(parked_alert());
        }
        hub.sessions.insert(record);
        let mut events = hub.sessions.subscribe();
        let failure = json!({"hook_event_name": "StopFailure", "error": "rate_limit"});
        apply_signal(&hub, "s1", Some(3), &report(&failure), "StopFailure");
        let mut landed = None;
        let mut alerts = 0;
        while let Ok(event) = events.try_recv() {
            match event {
                crate::session::SessionEvent::Updated(snapshot, _) => {
                    landed = Some((snapshot.status, snapshot.background));
                }
                crate::session::SessionEvent::WaitingAlert { .. } => alerts += 1,
                _ => {}
            }
        }
        assert_eq!(landed, Some((SessionStatus::Idle, true)));
        assert_eq!(alerts, 1, "the alert follows the update");
    }

    #[test]
    fn a_later_stop_replaces_a_held_turn_end() {
        let mut record = held_record();
        apply_body(&mut record, 3, &main_stop(&json!([]), &json!([])));
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(held_time(&record), Some(3));
        assert!(
            record
                .turn_end
                .as_ref()
                .is_some_and(|held| !held.background),
            "the later Stop's flag replaces the first's"
        );
    }

    /// A main-agent `Stop` carrying `tasks` and `crons`.
    fn main_stop(tasks: &Value, crons: &Value) -> Value {
        json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "started",
            "background_tasks": tasks,
            "session_crons": crons,
        })
    }

    #[test]
    fn a_main_stop_with_a_running_task_sets_background_beside_idle() {
        let mut record = turn_record();
        let tasks = json!([{"id": "b1", "type": "shell", "status": "running"}]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(record.background, "a running shell is background work");
        assert!(record.snapshot().background, "the snapshot carries it");
    }

    #[test]
    fn a_main_stop_with_a_one_shot_cron_sets_background() {
        let mut record = turn_record();
        let crons = json!([{"id": "c1", "schedule": "21 12 * * *", "recurring": false}]);
        apply_body(&mut record, 2, &main_stop(&json!([]), &crons));
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(record.background, "a pending wakeup is background work");
    }

    #[test]
    fn a_recurring_cron_alone_leaves_background_false() {
        let mut record = turn_record();
        let crons = json!([{"id": "c1", "schedule": "* * * * *", "recurring": true}]);
        apply_body(&mut record, 2, &main_stop(&json!([]), &crons));
        assert_eq!(record.status, SessionStatus::Idle);
        assert!(!record.background);
    }

    #[test]
    fn a_main_stop_with_no_running_work_leaves_background_false() {
        let bodies = [
            main_stop(&json!([]), &json!([])),
            json!({"hook_event_name": "Stop", "last_assistant_message": "done"}),
            main_stop(
                &json!([{"id": "b1", "type": "shell", "status": "completed"}]),
                &json!([]),
            ),
            main_stop(&json!([7, {"status": 3}]), &json!([{"recurring": "no"}])),
        ];
        for body in bodies {
            let mut record = turn_record();
            record.status = SessionStatus::Idle;
            record.background = true;
            apply_body(&mut record, 2, &body);
            assert_eq!(record.status, SessionStatus::Idle, "{body}");
            assert!(!record.background, "{body}");
        }
    }

    #[test]
    fn a_subagent_stop_leaves_background_alone() {
        let mut set = turn_record();
        set.status = SessionStatus::Idle;
        set.background = true;
        apply_body(
            &mut set,
            2,
            &json!({"hook_event_name": "Stop", "agent_id": "a1", "background_tasks": []}),
        );
        assert!(set.background, "a subagent's Stop does not clear it");

        let mut unset = turn_record();
        unset.status = SessionStatus::Idle;
        apply_body(
            &mut unset,
            2,
            &json!({
                "hook_event_name": "Stop",
                "agent_id": "a1",
                "background_tasks": [{"id": "a1", "type": "subagent", "status": "running"}],
            }),
        );
        assert!(!unset.background, "a subagent's Stop does not set it");
    }

    #[test]
    fn a_main_stop_keeps_its_tasks_on_the_record() {
        let mut record = turn_record();
        let tasks = json!([{
            "id": "b1",
            "type": "shell",
            "status": "running",
            "description": "sleep",
            "command": "sleep 20; echo done-sleeping",
        }]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        assert_eq!(record.work.tasks.len(), 1, "the stop's running task");
        assert_eq!(record.work.tasks[0].id, "b1");
        assert_eq!(
            record.work.tasks[0].since,
            chrono::DateTime::from_timestamp_nanos(2),
            "a task is stamped with the event's own time"
        );

        apply_body(&mut record, 3, &main_stop(&tasks, &json!([])));
        assert_eq!(
            record.work.tasks[0].since,
            chrono::DateTime::from_timestamp_nanos(2),
            "a later stop that still lists the task keeps its first stamp"
        );

        let held = record.work.clone();
        apply_body(
            &mut record,
            4,
            &json!({
                "hook_event_name": "Stop",
                "agent_id": "a1",
                "background_tasks": [{"id": "a9", "type": "subagent", "status": "running"}],
            }),
        );
        assert_eq!(
            record.work, held,
            "a subagent's stop leaves the main agent's work alone"
        );
    }

    #[test]
    fn a_prompt_submit_after_a_background_stop_clears_it() {
        let mut record = turn_record();
        let tasks = json!([{"id": "b1", "type": "shell", "status": "running"}]);
        apply_body(&mut record, 2, &main_stop(&tasks, &json!([])));
        assert!(record.background);
        apply_body(
            &mut record,
            3,
            &json!({"hook_event_name": "UserPromptSubmit", "prompt": "<task-notification>"}),
        );
        assert_eq!(record.status, SessionStatus::Working);
        assert!(!record.background, "leaving Idle clears the flag");
    }

    #[test]
    fn a_subagent_stop_never_ends_the_main_turn() {
        for event in ["Stop", "StopFailure"] {
            let mut record = turn_record();
            record.status = SessionStatus::Working;
            apply_body(
                &mut record,
                2,
                &json!({"hook_event_name": event, "agent_id": "a1", "agent_type": "Explore"}),
            );
            assert_eq!(record.status, SessionStatus::Working, "{event}");
            assert_eq!(record.last_hook_time, Some(2), "{event} still stamps");
        }
    }

    #[test]
    fn a_subagent_tool_event_never_promotes_to_working() {
        for event in ["PreToolUse", "PostToolUse", "PostToolUseFailure"] {
            let mut record = turn_record();
            record.status = SessionStatus::Idle;
            record.background = true;
            apply_body(
                &mut record,
                2,
                &json!({
                    "hook_event_name": event,
                    "agent_id": "a1",
                    "agent_type": "general-purpose",
                    "tool_name": "Bash",
                }),
            );
            assert_eq!(record.status, SessionStatus::Idle, "{event}");
            assert!(record.background, "{event}");
            assert_eq!(record.last_hook_time, Some(2), "{event} still stamps");
        }
    }

    #[test]
    fn a_subagent_event_moves_only_the_ordering_stamp() {
        let mut record = turn_record();
        record.status = SessionStatus::Working;
        record.main_hook_time = Some(1);
        apply_body(
            &mut record,
            2,
            &json!({
                "hook_event_name": "PostToolUse",
                "agent_id": "a1",
                "agent_type": "Explore",
                "tool_name": "Read",
            }),
        );
        assert_eq!(record.last_hook_time, Some(2), "the ordering stamp moves");
        assert_eq!(record.main_hook_time, Some(1), "the main stamp stays");
    }

    #[test]
    fn a_main_event_moves_both_stamps() {
        let mut record = turn_record();
        record.status = SessionStatus::Working;
        record.main_hook_time = Some(1);
        apply_body(
            &mut record,
            2,
            &json!({"hook_event_name": "PostToolUse", "tool_name": "Read"}),
        );
        assert_eq!(record.last_hook_time, Some(2), "the ordering stamp moves");
        assert_eq!(record.main_hook_time, Some(2), "the main stamp moves");
    }

    /// The one plugin the early-event tests map every agent's events with.
    static TEST_AGENT: std::sync::LazyLock<agent_api::test_agent::TestAgent> =
        std::sync::LazyLock::new(agent_api::test_agent::TestAgent::default);

    #[expect(clippy::unnecessary_wraps, reason = "a PluginLookup answers an Option")]
    fn test_agent_plugin(
        _agent: &protocol::AgentId,
    ) -> Option<&'static dyn agent_api::AgentPlugin> {
        Some(&*TEST_AGENT)
    }

    /// A hub whose hook events are mapped by the test agent's plugin.
    fn test_agent_hub(tag: &str) -> (Hub, crate::server::test_support::ScratchDir) {
        let (mut hub, scratch) = crate::server::test_support::test_hub(tag);
        hub.pending_hooks = PendingHooks::with_plugins(test_agent_plugin);
        (hub, scratch)
    }

    /// A `SessionStart` only the test agent's plugin maps: Claude's knows no
    /// `test_status`.
    fn test_session_start(status: &str) -> Value {
        json!({"test_event": "SessionStart", "test_status": status})
    }

    /// Hold `body`, `len` bytes long, for `session_id` at hook time `time`,
    /// as the hook route does for a session not inserted yet.
    fn hold(hub: &Hub, session_id: &str, time: u128, body: Value, len: usize) {
        hub.pending_hooks.defer(
            hub,
            session_id,
            HookHeaders::injected(Some(time)),
            body,
            len,
        );
    }

    /// Insert `record` with its held events applied and answer what the
    /// inserted record holds: its status, last hook time and last message.
    fn insert(hub: &Hub, record: SessionRecord) -> (SessionStatus, Option<u128>, Option<String>) {
        let (pending, _awaiting) = hub.pending_hooks.insert_with_pending(hub, record);
        let seen = {
            let record = crate::sync::lock(pending.arc());
            (
                record.status,
                record.last_hook_time,
                record.last_assistant_message.clone(),
            )
        };
        pending.publish();
        seen
    }

    #[tokio::test]
    async fn an_early_session_start_is_held_then_mapped_by_the_records_plugin() {
        let (hub, _scratch) = test_agent_hub("early-test-agent");
        let body = test_session_start("working");
        assert!(
            agent_registry::plugin(&agent_registry::default_agent())
                .expect("Claude is registered")
                .map_hook_event(&body, None)
                .is_none(),
            "only the test agent maps this body"
        );
        hold(&hub, "s1", 5, body, 64);
        assert!(hub.sessions.get("s1").is_none(), "not inserted yet");
        assert_eq!(hub.pending_hooks.held_times("s1"), [Some(5)]);
        let (status, time, message) = insert(
            &hub,
            crate::history::test_support::record("s1", SessionMode::Interactive),
        );
        assert_eq!(status, SessionStatus::Working);
        assert_eq!(time, Some(5));
        assert_eq!(
            message.as_deref(),
            Some("none"),
            "the record's plugin mapped the held body"
        );
        assert_eq!(hub.pending_hooks.held_times("s1"), [], "the drain took it");
    }

    #[tokio::test]
    async fn an_early_event_for_a_plain_shell_maps_with_its_hook_agent() {
        let (hub, _scratch) = test_agent_hub("early-shell-hook-agent");
        hold(&hub, "s1", 5, test_session_start("working"), 64);
        let mut record = crate::history::test_support::record("s1", SessionMode::PlainShell);
        record.hook_agent = Some(agent_registry::default_agent());
        let (status, time, message) = insert(&hub, record);
        assert_eq!(status, SessionStatus::Working);
        assert_eq!(time, Some(5));
        assert_eq!(message.as_deref(), Some("none"));
    }

    /// A shell hosting a recovered agent maps its hook events with the
    /// options the recovery stored, not with its own spawn config.
    #[tokio::test]
    async fn a_recovered_shell_maps_hooks_with_its_recovered_options() {
        let (hub, _scratch) = test_agent_hub("early-shell-recovered-options");
        hold(&hub, "s1", 5, test_session_start("working"), 64);
        let mut record = crate::history::test_support::record("s1", SessionMode::PlainShell);
        record.hook_agent = Some(agent_registry::default_agent());
        record.hook_options = protocol::OptionValues::from([
            (
                "mode".to_owned(),
                protocol::OptionValue::Text("fast".to_owned()),
            ),
            ("sandbox".to_owned(), protocol::OptionValue::Bool(false)),
        ]);
        let (status, _time, message) = insert(&hub, record);
        assert_eq!(status, SessionStatus::Working);
        assert_eq!(message.as_deref(), Some("fast"));
    }

    /// A recovered selection with no options still maps with its options,
    /// an empty map, never with none.
    #[test]
    fn a_recovered_shell_with_empty_options_maps_them_as_some_empty() {
        let mut record = crate::history::test_support::record("s1", SessionMode::PlainShell);
        record.hook_agent = Some(agent_registry::default_agent());
        let empty = protocol::OptionValues::new();
        assert_eq!(hook_options(&record), Some(&empty));
    }

    #[tokio::test]
    async fn a_plain_shell_without_a_hook_agent_maps_nothing() {
        let (hub, _scratch) = test_agent_hub("early-shell-no-hook-agent");
        hold(&hub, "s1", 5, test_session_start("working"), 64);
        let (status, time, message) = insert(
            &hub,
            crate::history::test_support::record("s1", SessionMode::PlainShell),
        );
        assert_eq!((status, time, message), (SessionStatus::Idle, None, None));
        // An event that finds the shell inserted maps nothing either.
        hold(&hub, "s1", 6, test_session_start("working"), 64);
        let shell = hub.sessions.get("s1").expect("the shell is inserted");
        let shell = crate::sync::lock(&shell);
        assert_eq!(shell.status, SessionStatus::Idle);
        assert_eq!(shell.last_hook_time, None);
        assert!(!shell.hook_driven);
    }

    #[tokio::test]
    async fn held_events_are_capped_by_bytes_per_session() {
        let (hub, _scratch) = test_agent_hub("early-byte-cap");
        let third = PENDING_HOOK_MAX_BYTES_PER_SESSION / 3 + 1;
        for time in 1..=3 {
            hold(&hub, "s1", time, test_session_start("working"), third);
        }
        assert_eq!(
            hub.pending_hooks.held_times("s1"),
            [Some(2), Some(3)],
            "the oldest event made room for the third"
        );
        hold(
            &hub,
            "s2",
            1,
            test_session_start("working"),
            PENDING_HOOK_MAX_BYTES_PER_SESSION + 1,
        );
        assert_eq!(
            hub.pending_hooks.held_times("s2"),
            [],
            "an event over the whole cap is never held"
        );
        for time in 1..=33 {
            hold(&hub, "s3", time, test_session_start("working"), 1);
        }
        let held = hub.pending_hooks.held_times("s3");
        assert_eq!(held.len(), PENDING_HOOK_MAX_PER_SESSION);
        assert_eq!(held.first(), Some(&Some(2)), "the count cap still holds");
    }

    #[tokio::test]
    async fn held_events_evict_the_oldest_session_at_the_total_cap() {
        let (hub, _scratch) = test_agent_hub("early-total-cap");
        let per = PENDING_HOOK_MAX_BYTES_PER_SESSION;
        let full = PENDING_HOOK_MAX_BYTES / per;
        for i in 0..full {
            hold(
                &hub,
                &format!("s{i}"),
                1,
                test_session_start("working"),
                per,
            );
        }
        for i in 0..full {
            assert_eq!(hub.pending_hooks.held_times(&format!("s{i}")), [Some(1)]);
        }
        hold(&hub, "late", 1, test_session_start("working"), per);
        assert_eq!(
            hub.pending_hooks.held_times("s0"),
            [],
            "the oldest session made room"
        );
        assert_eq!(hub.pending_hooks.held_times("s1"), [Some(1)]);
        assert_eq!(hub.pending_hooks.held_times("late"), [Some(1)]);
    }

    #[test]
    fn truncate_bytes_cuts_on_a_char_boundary() {
        // 10 bytes, with the two-byte `é` straddling bytes 5 and 6, so the
        // cap's first landing point is inside a character.
        let text = "aaaaaéZZZ";
        let cut = truncate_bytes(text, 9);
        assert_eq!(cut, "aaaaa…");
        assert!(cut.len() <= 9, "{cut:?} is {} bytes", cut.len());
        // The `…` counts inside the cap, like `truncate`.
        assert_eq!(truncate_bytes(text, 8), "aaaaa…");
    }

    #[test]
    fn truncate_bytes_keeps_short_text() {
        assert_eq!(truncate_bytes("hello", LAST_MESSAGE_MAX_BYTES), "hello");
        assert_eq!(truncate_bytes("", 0), "");
        let at_cap = "b".repeat(LAST_MESSAGE_MAX_BYTES);
        assert_eq!(truncate_bytes(&at_cap, LAST_MESSAGE_MAX_BYTES), at_cap);
    }

    #[test]
    fn truncate_bytes_below_the_ellipsis_keeps_the_cap() {
        assert_eq!(truncate_bytes("abcd", 0), "");
        assert_eq!(truncate_bytes("abcd", 1), "a");
        assert_eq!(truncate_bytes("abcd", 2), "ab");
        // A cap this small still lands on a character boundary.
        assert_eq!(truncate_bytes("éabcd", 1), "");
        assert_eq!(truncate_bytes("éabcd", 2), "é");
    }

    /// A `MessageDisplay` body carrying `delta` at `index`.
    fn message_display(delta: &str, index: u64) -> Value {
        json!({
            "hook_event_name": "MessageDisplay",
            "prompt_id": "p1",
            "message_id": "m1",
            "index": index,
            "final": false,
            "delta": delta,
        })
    }

    /// The record fields a hook event can write.
    fn hook_state(
        record: &SessionRecord,
    ) -> (
        SessionStatus,
        Option<u128>,
        bool,
        bool,
        Option<PendingInput>,
    ) {
        (
            record.status,
            record.last_hook_time,
            record.hook_driven,
            record.background,
            record.pending_input.clone(),
        )
    }

    #[tokio::test]
    async fn a_live_line_leaves_status_stamp_and_flags_untouched() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-state");
        let mut waiting = record_with_open_prompt();
        waiting.id = "waiting".to_owned();
        let mut working = turn_record();
        working.id = "working".to_owned();
        working.status = SessionStatus::Working;
        working.last_hook_time = Some(1);
        let mut idle = turn_record();
        idle.id = "idle".to_owned();
        idle.status = SessionStatus::Idle;
        idle.background = true;
        idle.last_hook_time = Some(1);
        for record in [waiting, working, idle] {
            let id = record.id.clone();
            let before = hook_state(&record);
            hub.sessions.insert(record);
            let mut lines = hub.live_lines.subscribe(&id);
            let arc = hub.sessions.get(&id).expect("inserted");
            deliver(
                &hub,
                &id,
                &arc,
                HookHeaders::injected(Some(50)),
                &message_display("Red\n", 0),
            );
            assert_eq!(hook_state(&crate::sync::lock(&arc)), before, "{id}");
            let line = lines
                .try_recv()
                .expect("the live line reached the channel")
                .line;
            assert_eq!((line.index, line.text.as_str()), (0, "Red\n"), "{id}");
        }
    }

    #[tokio::test]
    async fn a_live_line_never_orders_a_later_status_event() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-order");
        let mut record = turn_record();
        record.status = SessionStatus::Idle;
        record.last_hook_time = Some(1);
        hub.sessions.insert(record);
        let arc = hub.sessions.get("s1").expect("inserted");
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(50)),
            &message_display("Red\n", 0),
        );
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(2)),
            &json!({"hook_event_name": "UserPromptSubmit"}),
        );
        let record = crate::sync::lock(&arc);
        assert_eq!(record.status, SessionStatus::Working);
        assert_eq!(record.last_hook_time, Some(2));
    }

    #[tokio::test]
    async fn live_lines_reach_only_their_sessions_subscribers_in_arrival_order() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-route");
        for id in ["s1", "s2"] {
            let mut record = turn_record();
            record.id = id.to_owned();
            hub.sessions.insert(record);
        }
        let mut s1_lines = hub.live_lines.subscribe("s1");
        let mut s2_lines = hub.live_lines.subscribe("s2");
        let arc = hub.sessions.get("s1").expect("inserted");
        for (delta, index) in [("Blue\n", 2), ("Red\n", 0), ("Yellow\n", 1)] {
            deliver(
                &hub,
                "s1",
                &arc,
                HookHeaders::injected(Some(9)),
                &message_display(delta, index),
            );
        }
        let received: Vec<(u64, String)> = std::iter::from_fn(|| s1_lines.try_recv().ok())
            .map(|placed| (placed.line.index, placed.line.text))
            .collect();
        assert_eq!(
            received,
            [
                (2, "Blue\n".to_owned()),
                (0, "Red\n".to_owned()),
                (1, "Yellow\n".to_owned()),
            ]
        );
        assert!(s2_lines.try_recv().is_err(), "another session's line");
    }

    #[tokio::test]
    async fn a_line_of_a_turn_not_seen_beginning_is_not_kept() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-none");
        hub.sessions.insert(turn_record());
        let arc = hub.sessions.get("s1").expect("inserted");
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(9)),
            &message_display("Red\n", 0),
        );
        let mut lines = hub.live_lines.subscribe("s1");
        assert!(lines.try_recv().is_err(), "a line before the subscription");
        assert!(hub.live_lines.kept("s1", None).is_empty(), "no turn began");
    }

    /// `s1`, whose record names conversation `conv-record`, with `p1`'s turn
    /// begun by an owner-typed prompt in `conv-a` (the conversation its
    /// submit names, by its `session_id`) and its first live line delivered.
    /// The two differ, so a tag read from the record fails the tests.
    fn begun_turn_with_a_line(hub: &Hub) -> Arc<Mutex<SessionRecord>> {
        let mut record = turn_record();
        record.conversation_id = Some("conv-record".to_owned());
        hub.sessions.insert(record);
        let arc = hub.sessions.get("s1").expect("inserted");
        for (time, body) in [
            (
                2,
                json!({
                    "hook_event_name": "UserPromptSubmit",
                    "session_id": "conv-a",
                    "prompt_id": "p1",
                    "prompt": "go",
                }),
            ),
            (3, message_display("Red\n", 0)),
        ] {
            deliver(hub, "s1", &arc, HookHeaders::injected(Some(time)), &body);
        }
        arc
    }

    #[tokio::test]
    async fn a_user_prompt_submit_begins_the_turn_its_lines_are_kept_in() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-begun");
        begun_turn_with_a_line(&hub);
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")),
            [crate::live_lines::PlacedLine {
                line: LiveLine {
                    text: "Red\n".to_owned(),
                    index: 0,
                    message_key: Some("m1".to_owned()),
                    prompt_key: Some("p1".to_owned()),
                },
                place: Some(0),
            }]
        );
        assert!(
            hub.live_lines.kept("s1", Some("conv-b")).is_empty(),
            "the turn is tagged with the conversation its submit named"
        );
    }

    #[tokio::test]
    async fn a_held_user_prompt_submit_begins_the_turn_its_held_lines_are_kept_in() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-held");
        let submit = json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "conv-a",
            "prompt_id": "p1",
            "prompt": "go",
        });
        for (time, body) in [
            (2, submit),
            (3, message_display("Red\n", 0)),
            (4, message_display("Blue\n", 1)),
        ] {
            let len = body.to_string().len();
            hold(&hub, "s1", time, body, len);
        }
        insert(&hub, turn_record());
        let kept: Vec<(u64, String, Option<usize>)> = hub
            .live_lines
            .kept("s1", Some("conv-a"))
            .into_iter()
            .map(|placed| (placed.line.index, placed.line.text, placed.place))
            .collect();
        assert_eq!(
            kept,
            [
                (0, "Red\n".to_owned(), Some(0)),
                (1, "Blue\n".to_owned(), Some(0))
            ],
            "the held submit begins the turn and its held lines are kept in order"
        );
    }

    #[tokio::test]
    async fn a_main_stop_closes_its_kept_turn_and_a_subagent_stop_does_not() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-stop");
        let arc = begun_turn_with_a_line(&hub);
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(4)),
            &message_display("Blue\n", 1),
        );
        let subagent_stop =
            json!({"hook_event_name": "Stop", "agent_id": "a1", "background_tasks": []});
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(5)),
            &subagent_stop,
        );
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")).len(),
            2,
            "a subagent's Stop leaves the turn open"
        );
        let stop = main_stop(&json!([]), &json!([]));
        deliver(&hub, "s1", &arc, HookHeaders::injected(Some(6)), &stop);
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")),
            Vec::<crate::live_lines::PlacedLine>::new(),
            "the main Stop closes the turn"
        );
    }

    /// A live line of `p2`'s message `m2`.
    fn p2_line() -> Value {
        json!({
            "hook_event_name": "MessageDisplay",
            "prompt_id": "p2",
            "message_id": "m2",
            "index": 0,
            "final": false,
            "delta": "Green\n",
        })
    }

    /// An owner-typed submit of `p2` in `conv-a`.
    fn p2_submit() -> Value {
        json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "conv-a",
            "prompt_id": "p2",
            "prompt": "next",
        })
    }

    #[tokio::test]
    async fn apply_signal_begins_a_turn_in_the_update_that_orders_it() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-apply");
        hub.sessions.insert(turn_record());
        let arc = hub.sessions.get("s1").expect("inserted");
        let report = {
            let record = crate::sync::lock(&arc);
            hub.pending_hooks
                .map_for_record(&record, &p2_submit())
                .1
                .expect("a report")
        };
        assert!(apply_signal(
            &hub,
            "s1",
            Some(2),
            &report,
            "UserPromptSubmit"
        ));
        deliver(&hub, "s1", &arc, HookHeaders::injected(Some(3)), &p2_line());
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")).len(),
            1,
            "the ordering update itself began the turn"
        );
    }

    #[tokio::test]
    async fn a_stop_never_closes_a_turn_begun_after_it() {
        let stop = main_stop(&json!([]), &json!([]));
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-stop-first");
        let arc = begun_turn_with_a_line(&hub);
        for (time, body) in [(10, &stop), (11, &p2_submit()), (12, &p2_line())] {
            deliver(&hub, "s1", &arc, HookHeaders::injected(Some(time)), body);
        }
        let prompts = |hub: &Hub| -> Vec<Option<String>> {
            hub.live_lines
                .kept("s1", Some("conv-a"))
                .into_iter()
                .map(|placed| placed.line.prompt_key)
                .collect()
        };
        assert_eq!(
            prompts(&hub),
            [Some("p2".to_owned())],
            "the Stop closed p1 only"
        );
        let (late, _late_scratch) = crate::server::test_support::test_hub("live-line-stop-last");
        let arc = begun_turn_with_a_line(&late);
        for (time, body) in [(11, &p2_submit()), (12, &p2_line()), (10, &stop)] {
            deliver(&late, "s1", &arc, HookHeaders::injected(Some(time)), body);
        }
        assert!(
            prompts(&late).contains(&Some("p2".to_owned())),
            "a Stop older than the submit leaves p2 open"
        );
    }

    #[tokio::test]
    async fn a_compact_session_start_keeps_the_kept_lines() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-compact");
        let arc = begun_turn_with_a_line(&hub);
        let compact =
            json!({"hook_event_name": "SessionStart", "source": "compact", "session_id": "conv-a"});
        deliver(&hub, "s1", &arc, HookHeaders::injected(Some(4)), &compact);
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")).len(),
            1,
            "the prompt outlives a compaction"
        );
    }

    #[tokio::test]
    async fn a_stale_session_start_does_not_forget_a_newer_turn() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-stale");
        let arc = begun_turn_with_a_line(&hub);
        let startup =
            json!({"hook_event_name": "SessionStart", "source": "startup", "session_id": "conv-a"});
        deliver(&hub, "s1", &arc, HookHeaders::injected(Some(1)), &startup);
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")).len(),
            1,
            "an event older than the submit"
        );
    }

    #[tokio::test]
    async fn an_ordered_clear_session_start_forgets_the_kept_lines() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-clear");
        let arc = begun_turn_with_a_line(&hub);
        let clear =
            json!({"hook_event_name": "SessionStart", "source": "clear", "session_id": "conv-b"});
        deliver(&hub, "s1", &arc, HookHeaders::injected(Some(4)), &clear);
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")),
            Vec::<crate::live_lines::PlacedLine>::new()
        );
    }

    #[tokio::test]
    async fn an_agent_end_forgets_the_kept_lines() {
        let (hub, _scratch) = crate::server::test_support::test_hub("live-line-forget");
        let arc = begun_turn_with_a_line(&hub);
        assert_eq!(hub.live_lines.kept("s1", Some("conv-a")).len(), 1);
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(4)),
            &json!({"hook_event_name": "SessionEnd", "reason": "other"}),
        );
        assert_eq!(
            hub.live_lines.kept("s1", Some("conv-a")),
            Vec::<crate::live_lines::PlacedLine>::new()
        );
    }

    /// A discovery waiter for `session_id` in the default agent's plugin.
    fn default_agent_waiter(session_id: &str) -> crate::conversations::discovery::Waiter {
        use crate::conversations::discovery::{Baseline, Waiter};
        let plugin = agent_registry::plugin(&agent_registry::default_agent())
            .expect("the default agent is registered");
        Waiter::new(
            session_id.to_owned(),
            Baseline {
                ids: std::collections::HashSet::new(),
                plugin,
                rows: agent_api::ResolvedRows::default(),
                folder: std::path::PathBuf::from("folder"),
                launched_at: chrono::Utc::now(),
            },
        )
    }

    #[tokio::test]
    async fn hook_conversation_id_deregisters_the_discovery_waiter() {
        let (hub, _scratch) = crate::server::test_support::test_hub("hook-id-deregisters");
        hub.sessions.insert(crate::history::test_support::record(
            "s1",
            SessionMode::Interactive,
        ));
        hub.sessions
            .discovery()
            .register(default_agent_waiter("s1"));
        let arc = hub.sessions.get("s1").expect("inserted");

        // An event naming no conversation leaves the waiter waiting.
        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(100)),
            &json!({"hook_event_name": "UserPromptSubmit"}),
        );
        assert!(
            hub.sessions.discovery().waiter("s1").is_some(),
            "no id, so discovery still waits"
        );

        deliver(
            &hub,
            "s1",
            &arc,
            HookHeaders::injected(Some(200)),
            &json!({
                "hook_event_name": "SessionStart",
                "source": "startup",
                "session_id": "conv-hook",
            }),
        );
        assert_eq!(
            crate::sync::lock(&arc).conversation_id.as_deref(),
            Some("conv-hook")
        );
        assert!(
            hub.sessions.discovery().deregister("s1").is_none(),
            "the hook's id stopped the waiter"
        );
    }

    #[tokio::test]
    async fn a_replayed_conversation_id_deregisters_the_discovery_waiter() {
        let (hub, _scratch) = crate::server::test_support::test_hub("replay-id-deregisters");
        hub.sessions
            .discovery()
            .register(default_agent_waiter("s1"));
        let start = json!({
            "hook_event_name": "SessionStart",
            "source": "startup",
            "session_id": "conv-hook",
        });
        hold(&hub, "s1", 100, start, 64);
        insert(
            &hub,
            crate::history::test_support::record("s1", SessionMode::Interactive),
        );
        let arc = hub.sessions.get("s1").expect("inserted");
        assert_eq!(
            crate::sync::lock(&arc).conversation_id.as_deref(),
            Some("conv-hook")
        );
        assert!(
            hub.sessions.discovery().waiter("s1").is_none(),
            "the replayed id stopped the waiter"
        );

        // A replayed event naming no conversation leaves the waiter waiting.
        hub.sessions
            .discovery()
            .register(default_agent_waiter("s2"));
        hold(
            &hub,
            "s2",
            100,
            json!({"hook_event_name": "UserPromptSubmit"}),
            64,
        );
        insert(
            &hub,
            crate::history::test_support::record("s2", SessionMode::Interactive),
        );
        assert!(
            hub.sessions.discovery().waiter("s2").is_some(),
            "no id, so discovery still waits"
        );
    }
}
