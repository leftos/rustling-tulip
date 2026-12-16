//! Writes of what the screen shows to the session record, each refused once
//! the record has moved since the read.

use super::AttentionEvent;
use super::status::{
    StatusRead, announce_awaiting_input, apply_watcher_status, moved_since, status_read,
};
use crate::session::SessionRegistry;
use protocol::SessionStatus;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, info};

/// A status the screen asks for, and the background reading of the frame that
/// asks for it.
#[derive(Clone, Copy)]
pub(super) struct ScreenWrite {
    pub(super) next: SessionStatus,
    pub(super) shown: bool,
}

/// Write the status the screen shows, refused when the record moved since
/// `from` was read (see [`moved_since`]; under a held turn end its `Stop`
/// stands in for the hook stamp) or is stopped or failed; answers whether it
/// wrote.
///
/// A hook event, a chat answer or an exit that landed after `from` was read
/// wins. A refused write neither broadcasts nor touches the sidecar. A write
/// that lands goes through [`apply_watcher_status`], so it clears
/// `background` and, leaving `AwaitingInput`, the pending prompt; it never
/// writes `hook_driven` or the hook stamp. On entry to `AwaitingInput` the
/// one [`AttentionEvent`] is sent after the registry update returns.
///
/// A write of `Idle` carries the background work `write.shown` on the frame that
/// asks for it and consumes a held turn end in the same update: either's flag
/// lands beside the status, since a broadcast of `Idle` without it would arm
/// a client's Finished hold, and the alert follows that update's broadcast.
/// Leaving `AwaitingInput`, it also keeps the flag a spared main `Stop` wrote
/// beside the wait ([`spared_background`]).
pub(super) fn apply_screen_status(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    from: StatusRead,
    write: ScreenWrite,
    attention_tx: &mpsc::UnboundedSender<AttentionEvent>,
) -> bool {
    let ScreenWrite { next, shown } = write;
    let mut wrote = false;
    let mut entered_awaiting = false;
    registry.update_if_changed_then(session_id, |rec| {
        if moved_since(rec, from) {
            return None;
        }
        let held = rec.turn_end.take_if(|_| next == SessionStatus::Idle);
        let before = (rec.status, rec.background, rec.turn_unconfirmed);
        entered_awaiting = apply_watcher_status(rec, next);
        wrote = rec.status == next;
        if !wrote {
            return None;
        }
        if next == SessionStatus::Working && before.0 != SessionStatus::Working {
            rec.turn_unconfirmed = promoted_unconfirmed(before);
        }
        if next == SessionStatus::Idle {
            let spared = before.0 == SessionStatus::AwaitingInput && before.1;
            rec.background = shown || spared || held.as_ref().is_some_and(|held| held.background);
        }
        Some(
            held.and_then(|held| held.alert)
                .map(|alert| alert.event(session_id)),
        )
    });
    if entered_awaiting {
        announce_awaiting_input(session_id, attention_tx);
    }
    wrote
}

/// What the screen's promotion into `Working` leaves in
/// `turn_unconfirmed`, from the record's `(status, background,
/// turn_unconfirmed)` before the write. From `Idle` with no background work
/// pending no hook has said a turn started (a `/compact`'s spinner, also after
/// a reattach, before any hook drives the session; the snapshot hides it
/// while none does). From `Idle` holding background work, the work's release
/// still counts as its Finished. From `AwaitingInput` the turn the prompt
/// paused goes on, so the value stands.
fn promoted_unconfirmed((status, background, unconfirmed): (SessionStatus, bool, bool)) -> bool {
    match status {
        SessionStatus::Idle => !background,
        SessionStatus::AwaitingInput => unconfirmed,
        _ => false,
    }
}

/// Forget the turn end `from` held, refused unless the record still holds
/// what `from` read; answers whether it wrote. Only the turn end changes, so
/// the update raises no Attention and leaves the status as it stands.
pub(super) fn clear_turn_end(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    from: StatusRead,
) -> bool {
    let mut wrote = false;
    registry.update_if_changed(session_id, |rec| {
        if moved_since(rec, from) {
            return false;
        }
        rec.turn_end = None;
        wrote = true;
        true
    });
    wrote
}

/// Write the background flag `on` the screen shows, refused unless the record
/// still holds the status, hook stamp and hook-driven flag of `from` and is
/// `Idle`; answers whether it wrote.
///
/// Only the flag changes: never the status or its time, the hook stamp,
/// `hook_driven` or the pending prompt, so it raises no Attention, and it never
/// reaches the sidecar, which holds no background flag.
pub(super) fn apply_screen_background(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    from: StatusRead,
    on: bool,
) -> bool {
    let mut wrote = false;
    registry.update_if_changed(session_id, |rec| {
        if moved_since(rec, from) || rec.status != SessionStatus::Idle || rec.background == on {
            return false;
        }
        rec.background = on;
        wrote = true;
        true
    });
    wrote
}

/// The record's background flag; `None` once the record is gone.
pub(super) fn record_background(registry: &Arc<SessionRegistry>, session_id: &str) -> Option<bool> {
    let arc = registry.get(session_id)?;
    let background = crate::sync::lock(&arc).background;
    Some(background)
}

/// Hand a shell whose agent has ended back to its own classifier: clear
/// `hook_driven` and `background` (the agent's background tasks ended with it),
/// and end a `Working` or `AwaitingInput` turn at `Idle` through
/// [`apply_watcher_status`] (an `Idle` stays as it is). Refused, like
/// [`apply_screen_status`], unless the record still holds what `from` read;
/// answers the record as written, or `None` when refused. It is the only
/// screen write of `hook_driven`. It raises the hook stamp to `floor`, the
/// hook-clock moment the shell's prompt came back (the confirm window's
/// opening), so an event the dead run had in flight is refused rather than
/// pinning the shell to its conversation again; an event stamped after the
/// prompt came back still applies, the next agent's or a live run's, even
/// when it arrives after this write. An agent
/// typed into its shell at spawn whose `SessionEnd` never came ends here, and
/// its end is announced once the update is broadcast. A held turn end's alert
/// follows that update; its background flag ended with the agent.
pub(super) fn hand_shell_back(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    from: StatusRead,
    floor: u128,
) -> Option<StatusRead> {
    let mut after = None;
    let mut agent_exited = false;
    let mut promoted = false;
    let mut written = None;
    registry.update_if_changed_then(session_id, |rec| {
        if moved_since(rec, from) {
            return None;
        }
        let in_turn = matches!(
            rec.status,
            SessionStatus::Working | SessionStatus::AwaitingInput
        );
        agent_exited = rec.end_agent_in_shell();
        if agent_exited {
            // The title the agent painted named it, not the shell it ran in;
            // one the shell set for itself is kept.
            crate::osc_title::clear_agent_title(&mut rec.terminal_title, &rec.agent);
        }
        promoted = rec.promoted_shell();
        let changed = rec.hook_driven || rec.background || in_turn || agent_exited;
        // An event the dead run's shim stamped before the prompt came back
        // is refused by the ordering check, so it cannot drive the shell
        // again.
        rec.last_hook_time = Some(rec.last_hook_time.map_or(floor, |last| last.max(floor)));
        rec.hook_driven = false;
        rec.background = false;
        let held = rec.turn_end.take();
        if held.is_some() {
            info!(session_id, how = "hand_back", "turn end landed");
        }
        if in_turn {
            apply_watcher_status(rec, SessionStatus::Idle);
            written = Some(rec.status);
        }
        after = Some(StatusRead {
            status: rec.status,
            hook_driven: false,
            main_hook_time: rec.main_hook_time,
            pending: rec.pending_input.is_some(),
            held: None,
            raise: status_read(rec).raise,
            chat_answers: rec.chat_answers,
            background: false,
        });
        let alert = held.and_then(|held| held.alert);
        changed.then(|| alert.map(|alert| alert.event(session_id)))
    });
    if let Some(to) = written {
        debug!(
            target: "status_trace",
            session = %session_id,
            from = ?from.status,
            to = ?to,
            "status changed by a shell hand-back"
        );
    }
    if agent_exited {
        // A promoted shell's waiter lives only while its agent runs.
        if promoted {
            registry.discovery().deregister(session_id);
        }
        registry.announce_agent_exited(session_id);
    }
    after
}
