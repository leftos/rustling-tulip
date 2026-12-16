//! Reads of a session record's status, and the writers and predicates the
//! watchers share.

use super::{AttentionEvent, DIALOG_DRAW_DEADLINE, TURN_END_CEILING};
use crate::screen::rules::{Reading, ScreenState, Verdict};
use crate::session::{PromptOwner, SessionRecord, SessionRegistry, push_recent_action};
use protocol::{AttentionReason, SessionStatus};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Whether the rules read a dialog.
pub(super) fn reads_dialog(reading: &Reading) -> bool {
    reading.verdict == Verdict::State(ScreenState::AwaitingInput)
}

/// Whether a reading comes from the agent's screen: a rule over the screen body
/// matched, a state or an overlay. A title alone, which outlives the CLI that
/// set it, does not count.
pub(super) fn shows_agent(reading: &Reading) -> bool {
    !reading.from_title && reading.verdict != Verdict::NoMatch
}

/// Whether `record` moved since `from` was read (see [`StatusRead`]'s
/// equality), or is stopped or failed: either refuses a screen write.
pub(super) fn moved_since(record: &SessionRecord, from: StatusRead) -> bool {
    status_read(record) != from
        || matches!(record.status, SessionStatus::Stopped | SessionStatus::Error)
}

/// Now on the hook clock: nanoseconds since the Unix epoch, the time the hook
/// shim stamps `X-RT-Hook-Time` with; 0 for a clock before the epoch.
pub(super) fn hook_clock_now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// The record fields a watcher read before deciding a transition, and the
/// write re-checks under the record lock: a hook event or another writer's
/// change that landed in between wins over the watcher.
#[derive(Clone, Copy, Debug)]
pub(super) struct StatusRead {
    pub(super) status: SessionStatus,
    pub(super) hook_driven: bool,
    /// The main agent's hook stamp: a subagent's event moves only the
    /// ordering stamp, and never counts as the record moving.
    pub(super) main_hook_time: Option<u128>,
    /// Whether a prompt is pending: a subagent's prompt raised over a wait the
    /// screen raised moves only this.
    pub(super) pending: bool,
    /// The turn end the record holds.
    pub(super) held: Option<HeldRead>,
    /// The hook raise of the pending prompt. Not compared: a raise moves
    /// with the pending flag or the main hook stamp, which are.
    pub(super) raise: Option<RaiseRead>,
    /// The record's [`SessionRecord::chat_answers`]. Not compared: a chat
    /// answer moves the status or the pending flag, which are.
    pub(super) chat_answers: u64,
    /// The record's background flag. Not compared: the screen's own write of
    /// it must not read as the record moving; [`moves_status_or_background`]
    /// reads it to tell another writer's flag from a stamp-only move.
    pub(super) background: bool,
}

/// Whether another writer's move from `before` to `seen` ends the screen's
/// ownership of the background flag: it touched the status, the flag, the
/// turn end, the pending prompt or the chat answers, or ended hook driving.
/// A move of the main hook stamp alone, or a start of hook driving (the first
/// hook event after a restart), keeps it.
pub(super) fn moves_status_or_background(
    before: Option<StatusRead>,
    seen: Option<StatusRead>,
) -> bool {
    let (Some(before), Some(seen)) = (before, seen) else {
        return true;
    };
    before.status != seen.status
        || (before.hook_driven && !seen.hook_driven)
        || before.held != seen.held
        || before.pending != seen.pending
        || before.chat_answers != seen.chat_answers
        || before.background != seen.background
}

/// The background flag a screen write of `next` over `from` leaves on the
/// record, with `shown` the frame's background reading
/// ([`apply_screen_status`]): an `Idle` landing writes the reading, the
/// held turn end's flag or a spared `Stop`'s ([`spared_background`]), any
/// other status change clears it.
pub(super) fn written_background(from: StatusRead, next: SessionStatus, shown: bool) -> bool {
    if next == SessionStatus::Idle {
        shown || spared_background(from) || from.held.is_some_and(|held| held.background)
    } else {
        from.background && from.status == next
    }
}

/// Whether `from` carries the flag a main `Stop` that spared a wait wrote
/// beside `AwaitingInput`: the screen never sets it there, so it is the
/// hook's, and the `Idle` that ends the wait keeps it.
pub(super) fn spared_background(from: StatusRead) -> bool {
    from.status == SessionStatus::AwaitingInput && from.background
}

/// The hook raise of a pending prompt a [`StatusRead`] saw.
#[derive(Clone, Copy, Debug)]
pub(super) struct RaiseRead {
    /// The raising event's hook time, which keys the dialogs read.
    pub(super) event_time: u128,
    /// When the raise reaches [`DIALOG_DRAW_DEADLINE`].
    pub(super) deadline: Instant,
}

/// The turn end a [`StatusRead`] saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HeldRead {
    /// The `Stop` that holds it.
    pub(super) event_time: u128,
    /// When it reaches [`TURN_END_CEILING`].
    pub(super) ceiling: Instant,
    /// The `Stop` reported background work.
    pub(super) background: bool,
}

/// Two reads match when the record has not moved between them. While a turn
/// end is held its `Stop` stands in for the main hook stamp. A subagent's
/// event moves only the ordering stamp, which is not compared: a window takes
/// about a second, and those events would otherwise restart it for as long as
/// the subagents work.
impl PartialEq for StatusRead {
    fn eq(&self, other: &Self) -> bool {
        self.status == other.status
            && self.hook_driven == other.hook_driven
            && self.held == other.held
            && self.pending == other.pending
            && (self.held.is_some() || self.main_hook_time == other.main_hook_time)
    }
}

impl Eq for StatusRead {}

/// What a watcher reads of `record`.
pub(super) fn status_read(record: &SessionRecord) -> StatusRead {
    StatusRead {
        status: record.status,
        hook_driven: record.hook_driven,
        main_hook_time: record.main_hook_time,
        pending: record.pending_input.is_some(),
        held: record.turn_end.as_ref().map(|held| HeldRead {
            event_time: held.event_time,
            ceiling: held.held_at + TURN_END_CEILING,
            background: held.background,
        }),
        raise: record.pending_raise.map(|raise| RaiseRead {
            event_time: raise.event_time,
            deadline: raise.at + DIALOG_DRAW_DEADLINE,
        }),
        chat_answers: record.chat_answers,
        background: record.background,
    }
}

/// The record's current status, whether hooks drive its promotions, the main
/// agent's hook stamp (not the ordering stamp), whether a prompt is pending
/// and any held turn end, as one snapshot the caller carries into its write.
pub(super) fn record_status(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
) -> Option<StatusRead> {
    let arc = registry.get(session_id)?;
    let guard = crate::sync::lock(&arc);
    Some(status_read(&guard))
}

/// Apply `next` to `record` when it is a real change.
///
/// Sets the status, clears the background flag (a `Stop`, a held turn end
/// or a spared `Stop`'s carried flag sets it again after this) and records the
/// `"awaiting input"` action on entry. A held turn end is settled by the
/// registry update around it, as every status change does. Answers whether
/// the record entered `AwaitingInput`, so a caller holding a registry update
/// can raise the one `Attention` after that update returns.
pub fn apply_status(record: &mut SessionRecord, next: SessionStatus) -> bool {
    if record.status == next {
        return false;
    }
    record.status = next;
    record.background = false;
    if next == SessionStatus::Working {
        // The screen's own promotion marks itself after this write.
        record.turn_unconfirmed = false;
    }
    if next == SessionStatus::AwaitingInput {
        push_recent_action(record, "awaiting input".to_string());
        return true;
    }
    false
}

/// Send the one `Attention` an entry into `AwaitingInput` raises. Call it
/// after the registry update has returned, so a slow consumer never holds the
/// record lock.
pub fn announce_awaiting_input(
    session_id: &str,
    attention_tx: &mpsc::UnboundedSender<AttentionEvent>,
) {
    let _ = attention_tx.send(AttentionEvent {
        session_id: session_id.to_string(),
        reason: AttentionReason::AwaitingInput,
    });
}

/// Whether a settled reading in a subagent's view with no dialog ends
/// `record`'s prompt. After a dialog read in that view (`seen`): any prompt
/// that is not main's (a subagent's, or one a label-less notification
/// filled), or none pending, since the dialog answered was the subagent's.
/// With none read: only an `AwaitingInput` a subagent's hook raised, whose
/// dialog the view would show, and only past its draw deadline, which the
/// caller checks.
pub(super) fn subagent_edge_ends(record: &SessionRecord, seen: bool) -> bool {
    if record.pending_input.is_none() {
        return seen;
    }
    if seen {
        record.pending_owner != PromptOwner::Main
    } else {
        record.pending_owner == PromptOwner::Subagent
            && record.status == SessionStatus::AwaitingInput
    }
}

/// [`apply_status`] for a status watcher's own write: leaving `AwaitingInput`
/// also drops the prompt it was waiting on, since no hook will (a prompt
/// restored on reattach, or one dismissed while hooks are not driving).
pub(super) fn apply_watcher_status(record: &mut SessionRecord, next: SessionStatus) -> bool {
    let was_awaiting = record.status == SessionStatus::AwaitingInput;
    let entered_awaiting = apply_status(record, next);
    if was_awaiting && record.status != SessionStatus::AwaitingInput {
        record.clear_pending();
    }
    entered_awaiting
}
