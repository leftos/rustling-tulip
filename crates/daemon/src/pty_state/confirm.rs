//! The confirmation window a gated status change passes before it publishes.

use super::status::{StatusRead, hook_clock_now};
use super::{
    CHECK_DEBOUNCE, CHECK_MAX_WAIT, CONFIRM_CAP, CONFIRM_CHECKS, CONFIRM_SPACING,
    FOREIGN_WRITE_HOLD, IDLE_WITHOUT_STOP,
};
use protocol::SessionStatus;
use tokio::time::Instant;

/// When the next check runs, and the change it is confirming.
pub(super) struct Confirm {
    pub(super) window: Option<Window>,
    /// The next check scheduled by output or by a hold; `None` when none is
    /// pending.
    pub(super) check_at: Option<Instant>,
    /// When the current burst of output began, which bounds the debounce.
    pub(super) burst_from: Option<Instant>,
    /// Checks before this instant are skipped.
    pub(super) hold_until: Instant,
    /// Another writer's move started the hold that runs until `hold_until`:
    /// its checks still hand the grid to the chat mirror. False for the
    /// starting and resize holds, whose frames may be half drawn or
    /// reflowed.
    pub(super) chat_through_hold: bool,
    /// The record and status the last executed check asked to publish at
    /// once but could not, because output had not settled.
    pub(super) candidate: Option<(StatusRead, SessionStatus)>,
}

/// What a window confirms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// The status the screen shows.
    Status(SessionStatus),
    /// An agent's screen, in a shell not yet running one.
    AgentShown,
    /// The agent's screen gone, in a shell running an agent.
    AgentGone,
    /// The background flag the screen shows beside `Idle`.
    Background(bool),
}

/// A gated change being confirmed: what it would publish, the record it was
/// read against, and its agreeing checks so far.
pub(super) struct Window {
    target: Target,
    from: StatusRead,
    pub(super) agreeing: u8,
    opened: Instant,
    /// [`Self::opened`] on the hook clock (nanoseconds since the Unix epoch,
    /// as the hook shim stamps events), for a release that must refuse every
    /// event stamped before the screen showed the change.
    opened_hook: u128,
    /// When the last check that counted ran.
    counted: Instant,
    /// A check read a frame the window cannot count ([`Confirm::park`]):
    /// no timer wakes for its next confirmation until a check matches it
    /// again, and output still schedules checks as usual.
    parked: bool,
}

impl Confirm {
    pub(super) fn new(start: Instant) -> Self {
        Self {
            window: None,
            check_at: None,
            burst_from: None,
            hold_until: start + FOREIGN_WRITE_HOLD,
            chat_through_hold: false,
            candidate: None,
        }
    }

    /// Schedule the check a chunk of output asks for; answers whether it is
    /// already due, which happens once a burst has run past
    /// [`CHECK_MAX_WAIT`].
    pub(super) fn schedule(&mut self, now: Instant) -> bool {
        let burst_from = *self.burst_from.get_or_insert(now);
        let at = (now + CHECK_DEBOUNCE).min(burst_from + CHECK_MAX_WAIT);
        self.check_at = Some(at);
        at <= now
    }

    /// The next check due: the debounced one, the window's next confirmation
    /// unless it is parked, or a held turn end's `ceiling`, whichever comes
    /// first.
    pub(super) fn next_check(&self, ceiling: Option<Instant>) -> Option<Instant> {
        let confirm = self
            .window
            .as_ref()
            .filter(|window| !window.parked)
            .map(|window| window.counted + CONFIRM_SPACING);
        [self.check_at, confirm, ceiling]
            .into_iter()
            .flatten()
            .min()
    }

    /// Read the screen at `at` at the latest.
    pub(super) fn read_by(&mut self, at: Instant) {
        self.check_at = Some(self.check_at.map_or(at, |due| due.min(at)));
    }

    /// Drop the window and any candidate, leave the screen unread for
    /// [`FOREIGN_WRITE_HOLD`] from `now`, and read it once the hold ends. The
    /// chat mirror is not fed through it unless the caller says so after.
    pub(super) fn hold(&mut self, now: Instant) {
        self.window = None;
        self.candidate = None;
        self.chat_through_hold = false;
        self.hold_until = now + FOREIGN_WRITE_HOLD;
        self.check_at = Some(self.hold_until);
    }

    /// A check that read nothing the open window can count: the window stays
    /// open with its agreeing checks as they were, but no timer wakes for its
    /// next confirmation; the check the next output schedules reads it again.
    pub(super) fn park(&mut self) {
        if let Some(window) = self.window.as_mut() {
            window.parked = true;
        }
    }

    /// Count one check that reads `target` against `read`; answers whether
    /// the gated change publishes now. A check that disagrees with the open
    /// window, or reads a record that moved, opens a new one.
    pub(super) fn agree(&mut self, read: StatusRead, target: Target, now: Instant) -> bool {
        self.agree_after(read, target, now, false)
    }

    /// The hook-clock instant the open window for `target` against `read`
    /// opened, the window the next [`Self::agree`] on them would count;
    /// `None` when none is open.
    pub(super) fn opened_hook(&self, read: StatusRead, target: Target) -> Option<u128> {
        self.window
            .as_ref()
            .filter(|window| window.target == target && window.from == read)
            .map(|window| window.opened_hook)
    }

    /// [`Self::agree`]; with `no_stop`, the change ends a hook-driven turn no
    /// `Stop` has ended, and publishes only after [`IDLE_WITHOUT_STOP`],
    /// however many checks have counted.
    pub(super) fn agree_after(
        &mut self,
        read: StatusRead,
        target: Target,
        now: Instant,
        no_stop: bool,
    ) -> bool {
        let due = match self.window.as_mut() {
            Some(window) if window.target == target && window.from == read => {
                // A check that matches again takes the window off its park.
                window.parked = false;
                if now >= window.counted + CONFIRM_SPACING {
                    window.agreeing += 1;
                    window.counted = now;
                }
                if no_stop {
                    now >= window.opened + IDLE_WITHOUT_STOP
                } else {
                    window.agreeing >= CONFIRM_CHECKS || now >= window.opened + CONFIRM_CAP
                }
            }
            _ => {
                self.window = Some(Window {
                    target,
                    from: read,
                    agreeing: 1,
                    opened: now,
                    opened_hook: hook_clock_now(),
                    counted: now,
                    parked: false,
                });
                false
            }
        };
        if due {
            self.window = None;
        }
        due
    }
}
