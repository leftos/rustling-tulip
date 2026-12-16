//! The watcher that feeds a session's grid and checks it: [`ScreenWatch`], the
//! turn end it holds, and the record changes that wake it.

use super::confirm::{Confirm, Target};
use super::screen_write::{
    ScreenWrite, apply_screen_background, apply_screen_status, clear_turn_end, hand_shell_back,
    record_background,
};
use super::status::{
    RaiseRead, StatusRead, hook_clock_now, moved_since, moves_status_or_background, reads_dialog,
    record_status, shows_agent, spared_background, subagent_edge_ends, written_background,
};
use super::{
    AttentionEvent, CHECK_DEBOUNCE, INTERRUPT_RULE, LANE_RETRY, Sight, TITLE_QUIET_LIMIT,
    VIEW_TURN_LIMIT,
};
use crate::chat_mirror::ChatTap;
use crate::pty::PtyHandle;
use crate::screen::SharedScreen;
use crate::screen::rules::{self, CompiledRules, Reading, ScreenState, Verdict};
use crate::session::{SessionEvent, SessionRegistry};
use crate::typing_lane::{Holder, TypingTurn};
use crate::view_drive::{KEY_WAIT, ReturnAction, ViewReturn};
use agent_api::ViewReading;
use protocol::{AgentId, ChatScreen, SessionStatus};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};
use tokio::time::{Instant, sleep_until};
use tracing::{debug, info, warn};

/// What a check reads the screen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// An agent session: the screen sets its status.
    Agent,
    /// A plain shell running an agent: the screen sets its status, until
    /// the agent's screen is gone.
    ShellAgent,
    /// A plain shell not running an agent: the screen is read only to spot
    /// one.
    Shell,
}

/// What a check found that its caller acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Checked {
    /// Nothing for the caller to do.
    Done,
    /// The record is gone.
    Gone,
    /// A shell's hook-driven flag moved since the last read.
    HooksFlipped,
    /// A shell's screen showed an agent for a whole window.
    AgentShown,
    /// The agent's screen was gone from a shell for a whole window, and the
    /// shell was handed back to its classifier.
    AgentEnded,
}

/// What a record change seen by the wake asks of the watcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Moved {
    /// A shell's hook-driven flag flipped; the shell watcher acts on it.
    HooksFlipped,
    /// The screen is held off.
    Held,
    /// Nothing: a shell not running an agent writes nothing from its screen.
    Ignored,
}

/// One session's screen check: its inputs, and the state of the check it has
/// scheduled and the change it is confirming. The agent watcher runs it alone;
/// the plain-shell watcher runs it beside its classifier.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of one check; a state machine would not describe them"
)]
pub(super) struct ScreenWatch {
    pub(super) registry: Arc<SessionRegistry>,
    pub(super) session_id: String,
    screen: SharedScreen,
    attention_tx: mpsc::UnboundedSender<AttentionEvent>,
    /// The screen rules of the session's agent.
    rules: Arc<CompiledRules>,
    /// Where each reading of an agent's screen goes for the chat.
    chat: ChatTap,
    pub(super) wake: RecordWake,
    pub(super) confirm: Confirm,
    /// When the last chunk of output arrived; a check at least
    /// [`CHECK_DEBOUNCE`] after it reads a settled frame.
    last_output: Option<Instant>,
    /// The grid's size at the last executed check.
    size: Option<(u16, u16)>,
    /// The verdict of the last executed check.
    last_verdict: Option<Verdict>,
    /// The rule the last executed check matched, kept for the `status_trace`
    /// line a status change writes.
    last_rule: Option<Arc<str>>,
    /// The last executed check read a title rule saying the turn runs.
    title_working: bool,
    /// Whether a dialog on screen may raise `AwaitingInput`: false from the
    /// moment the session enters or leaves a prompt that the screen still
    /// shows, until a check reads anything other than a dialog. A dialog left
    /// painted after a chat answer cleared it raises nothing.
    dialog_edge_armed: bool,
    /// The subagent in view at the last reading of a dialog; `None` for a
    /// dialog in main's view, once a settled reading in that view shows no
    /// dialog, and once nothing waits. Kept across a view change, so another
    /// subagent's view does not end its prompt.
    pub(super) subagent_dialog: Option<String>,
    /// True once a settled reading, or a hold's look at the grid, saw a
    /// dialog in any view since the record last had nothing waiting. While
    /// true, a subagent's view with no dialog of its own recorded ends no
    /// prompt: the dialog read may still be up out of sight. Cleared by a
    /// reading that finds nothing waiting and by this watcher's own end of
    /// the prompt.
    prompt_dialog_read: bool,
    /// The hook raise (its event time) the two fields above were read for;
    /// `None` for a prompt no hook raised. A read or look over another raise
    /// forgets them first ([`Self::key_dialog_memory`]).
    prompt_raise: Option<u128>,
    /// Whether the record's background flag is this watcher's own write: the
    /// screen clears only a flag it set. Another writer's move of the status,
    /// the flag, the turn end, the pending prompt or the chat answers, or an
    /// end of hook driving, drops it ([`moves_status_or_background`]); a move
    /// of the main hook stamp alone, or a start of hook driving, keeps it.
    /// A hook that writes the flag's current value keeps it too.
    screen_set_background: bool,
    /// What the checks have read of the turn end the record holds.
    turn_end: TurnEndWatch,
    /// [`TURN_END_CEILING`] dropped a held `Stop` on a working title over a
    /// body no rule reads: the turn did end, so the working title no longer
    /// holds the idle box ([`Self::title_holds_turn`]), which ends the turn
    /// after [`IDLE_WITHOUT_STOP`]. A drop on a spinner row leaves it false.
    /// Cleared by this watcher's next status write, by any other writer's
    /// move of the record, and by a new held turn end.
    stop_dropped: bool,
    /// [`TURN_END_CEILING`] found a held `Stop` over a spinner row while the
    /// terminal still wrote: the hold stays, and the ceiling's check waits for
    /// the terminal to be quiet for [`TITLE_QUIET_LIMIT`] ([`Self::next_check`]).
    /// Cleared with [`Self::stop_dropped`], by a dropped turn end, and while
    /// the record holds none.
    ceiling_waits_quiet: bool,
    /// Takes the terminal back to main for a prompt seen in an agent's view.
    view_return: ViewReturn,
    /// The session's typing lane, held by the view return from the reading
    /// it first acts on until one leaves it idle.
    view_turn: Option<TypingTurn>,
    /// When the view return took the typing lane it holds.
    view_turn_since: Option<Instant>,
    /// The record was seen with no PTY, and that was logged.
    no_pty_logged: bool,
    /// When the view return last typed a key, until a reading is handed to
    /// it again: a reading after new output, or the one at the key's
    /// deadline ([`KEY_WAIT`] after it), which every check re-arms.
    view_key_at: Option<Instant>,
}

/// What a watcher's checks have read of the turn end the record holds.
#[derive(Default)]
struct TurnEndWatch {
    /// The `Stop` these readings belong to.
    event_time: Option<u128>,
    /// A check read the hooks row.
    hooks_seen: bool,
    /// A check read a settled frame.
    read: bool,
}

impl TurnEndWatch {
    /// Start afresh when `event_time` names a different `Stop`.
    fn track(&mut self, event_time: u128) {
        if self.event_time != Some(event_time) {
            *self = Self {
                event_time: Some(event_time),
                ..Self::default()
            };
        }
    }
}

/// What a reading says about a held turn end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TurnEndSign {
    /// The hooks row.
    Hooks,
    /// A spinner, or the title of a turn that runs.
    Spinner,
    /// The agent idle or asking: the screen's own write resolves it.
    Settled,
    /// An overlay, an unmatched screen, or the title alone.
    Nothing,
}

impl TurnEndSign {
    fn of(reading: &Reading) -> Self {
        match reading.verdict {
            Verdict::HooksRunning => Self::Hooks,
            Verdict::State(ScreenState::Working) => Self::Spinner,
            Verdict::State(_) if reading.from_title => Self::Nothing,
            Verdict::State(ScreenState::Idle | ScreenState::AwaitingInput) => Self::Settled,
            Verdict::Keep | Verdict::Background | Verdict::NoMatch => Self::Nothing,
        }
    }
}

/// What one screen check read from one frame.
struct ScreenRead {
    reading: Reading,
    /// A title rule of the agent's table matches the frame: the title says a
    /// turn runs, whatever rule the body gave.
    title_working: bool,
    /// The background rule that fires on the frame.
    background: Option<Arc<str>>,
    /// The last non-empty row is a shell's prompt.
    prompt: bool,
    /// The plugin's view reading of an agent's screen, taken whichever
    /// conversation is in view and whether or not the view return asks.
    agent_view: Option<ViewReading>,
    /// The plugin's view and chat readings, when asked for.
    view: Option<(ViewReading, Option<ChatScreen>)>,
}

impl ScreenWatch {
    /// The next check due. A held turn end's ceiling waits for the frame to
    /// settle and for any hold to end, so a ceiling already past never spins;
    /// one that found a spinner while the terminal wrote waits for it to be
    /// quiet for [`TITLE_QUIET_LIMIT`] ([`Self::ceiling_waits_quiet`]), and
    /// output before then asks for a check itself. An overlay on screen skips
    /// it: the check would keep the hold and write nothing, and the output
    /// that closes the overlay asks for a check itself.
    pub(super) fn next_check(&self) -> Option<Instant> {
        let overlay = self.last_verdict == Some(Verdict::Keep);
        let settle = if self.ceiling_waits_quiet {
            TITLE_QUIET_LIMIT
        } else {
            CHECK_DEBOUNCE
        };
        let ceiling = self.wake.ceiling().filter(|_| !overlay).map(|ceiling| {
            let settled = self.last_output.map_or(ceiling, |at| at + settle);
            ceiling.max(settled).max(self.confirm.hold_until)
        });
        self.confirm.next_check(ceiling)
    }

    /// Subscribe to the registry before the watcher's task starts, and hold
    /// the screen unread for [`FOREIGN_WRITE_HOLD`] from now.
    pub(super) fn new(
        registry: &Arc<SessionRegistry>,
        session_id: String,
        sight: Sight,
        attention_tx: mpsc::UnboundedSender<AttentionEvent>,
    ) -> Self {
        let wake = RecordWake::new(registry, &session_id);
        Self {
            registry: Arc::clone(registry),
            session_id,
            screen: sight.screen,
            attention_tx,
            rules: sight.rules,
            chat: sight.chat,
            wake,
            confirm: Confirm::new(Instant::now()),
            last_output: None,
            size: None,
            last_verdict: None,
            last_rule: None,
            title_working: false,
            dialog_edge_armed: true,
            subagent_dialog: None,
            prompt_dialog_read: false,
            prompt_raise: None,
            screen_set_background: false,
            turn_end: TurnEndWatch::default(),
            stop_dropped: false,
            ceiling_waits_quiet: false,
            view_return: ViewReturn::default(),
            view_turn: None,
            view_turn_since: None,
            no_pty_logged: false,
            view_key_at: None,
        }
    }

    pub(super) async fn run_agent(&mut self, output: &mut mpsc::UnboundedReceiver<Vec<u8>>) {
        loop {
            let next_check = self.next_check();
            // In arm order: output is fed before a due check reads the grid,
            // and a check already due runs inline, since this biased select
            // would otherwise starve the timer arm under continuous output.
            tokio::select! {
                biased;
                msg = output.recv() => match msg {
                    Some(bytes) => {
                        let now = Instant::now();
                        if self.feed(&bytes, now) && self.check(now, Mode::Agent) == Checked::Gone {
                            return;
                        }
                    }
                    None => return,
                },
                event = self.wake.events.recv(), if self.wake.open => {
                    let before = self.wake.seen;
                    if self.wake.changed(&self.registry, &self.session_id, event) {
                        self.record_moved(before, Mode::Agent, Instant::now());
                    }
                },
                () = sleep_until(next_check.unwrap_or_else(Instant::now)), if next_check.is_some() => {
                    if self.check(Instant::now(), Mode::Agent) == Checked::Gone {
                        return;
                    }
                }
            }
        }
    }

    /// Feed one chunk of output into the grid and schedule the check it asks
    /// for; answers whether that check is already due.
    pub(super) fn feed(&mut self, bytes: &[u8], now: Instant) -> bool {
        crate::sync::lock(&self.screen).feed(bytes);
        self.last_output = Some(now);
        self.confirm.schedule(now)
    }

    /// One check of the screen; then, while a view key is outstanding, the
    /// next read is due no later than the key's deadline, so a check that
    /// handed no reading to the view return never drops the read the key is
    /// owed.
    pub(super) fn check(&mut self, now: Instant, mode: Mode) -> Checked {
        self.mind_view_turn(now, mode);
        let checked = self.check_frame(now, mode);
        if let Some(deadline) = self
            .view_key_at
            .map(|at| at + KEY_WAIT)
            .filter(|&deadline| deadline > now)
        {
            self.confirm.read_by(deadline);
        }
        checked
    }

    /// Read the record, then the screen, and act on what the screen shows
    /// when the rules allow it.
    fn check_frame(&mut self, now: Instant, mode: Mode) -> Checked {
        let (read, quiet) = match self.read_record(now, mode) {
            Ok(found) => found,
            Err(checked) => return checked,
        };
        // A frame read after a view key but before any output came is the
        // frame the key was pressed on: it is read again only at KEY_WAIT.
        let view_due = self.view_key_at.is_none_or(|at| {
            self.last_output.is_some_and(|output| output > at) || now >= at + KEY_WAIT
        });
        let view_agent = if mode == Mode::Shell {
            None
        } else {
            self.session_agent()
        };
        let target = if quiet && view_due && mode != Mode::Shell {
            self.view_target()
        } else {
            None
        };
        let Some(ScreenRead {
            mut reading,
            title_working,
            mut background,
            prompt,
            agent_view,
            view,
        }) = self.read_screen(mode, view_agent.as_ref(), target.is_some())
        else {
            self.confirm.hold(now);
            return Checked::Done;
        };
        // Another agent's conversation in view is an overlay: the screen shows
        // that agent's turn, not the main one's, so it writes neither the
        // status nor the background flag, and the windows it would confirm
        // reset. A dialog is the one exception: either agent's dialog needs
        // the user, and the view return never goes back to main while one is
        // up. A held turn end lands through its own path only while no hooks
        // row was read first; one still held at `TURN_END_CEILING` stays held
        // while this overlay is up, and `turn_end_ceiling` writes no `Idle`.
        if agent_view
            .as_ref()
            .is_some_and(|view| view.agent_in_view.is_some())
        {
            if reading.verdict != Verdict::State(ScreenState::AwaitingInput) {
                reading.verdict = Verdict::Keep;
                reading.rule = Some(Arc::from("agent_in_view"));
            }
            background = None;
        }
        self.follow_subagent_dialog(read, &reading, agent_view.as_ref(), quiet);
        if let (Some((pty, agent)), Some((view, chat))) = (&target, &view) {
            self.drive_view(pty, agent, view, chat.as_ref(), now);
        }
        debug!(
            session_id = %self.session_id,
            rule = ?reading.rule,
            verdict = ?reading.verdict,
            from_title = reading.from_title,
            title_working,
            background = ?background,
            prompt,
            status = ?read.status,
            ?mode,
            quiet,
            "pty_state screen check"
        );
        self.last_verdict = Some(reading.verdict);
        self.last_rule.clone_from(&reading.rule);
        self.title_working = title_working;
        self.dialog_edge_armed |= reading.verdict != Verdict::State(ScreenState::AwaitingInput);
        let back = |watch: &Self| mode == Mode::ShellAgent && prompt && watch.ceiling_waits_quiet;
        let calm = quiet && !back(self);
        if self.turn_end_ceiling(read, &reading, background.is_some(), calm, now) && !back(self) {
            return Checked::Done;
        }
        match mode {
            Mode::Shell => self.watch_for_agent(read, shows_agent(&reading) && !prompt, quiet, now),
            Mode::ShellAgent if prompt => self.watch_for_agent_end(read, now),
            Mode::Agent | Mode::ShellAgent
                if self.follow_turn_end(read, &reading, background.is_some(), quiet) =>
            {
                Checked::Done
            }
            Mode::ShellAgent if !shows_agent(&reading) => {
                // An agent screen no rule knows, or the agent's title alone, with
                // the shell's prompt not back: the agent may still run. Nothing
                // writes, and an open window is parked: it keeps its count, and
                // only the next output wakes the watcher to read it again, so a
                // frame it cannot count never re-runs the check on a timer.
                self.confirm.candidate = None;
                self.confirm.park();
                Checked::Done
            }
            Mode::Agent | Mode::ShellAgent => {
                self.follow_screen(read, &reading, background.is_some(), quiet, now);
                Checked::Done
            }
        }
    }

    /// End the prompt of a dialog a subagent's view has stopped showing. A
    /// subagent's hooks leave a pending prompt alone and its view writes no
    /// status, so this edge is what ends it: the last dialog was read in this
    /// same view, and this settled reading shows none. A prompt a subagent's
    /// hook raised whose dialog no reading saw (answered inside a hold or the
    /// debounce) ends on the first settled reading in any subagent's view;
    /// once a dialog was read in any view, only the same-view edge ends it.
    /// A half-drawn frame counts for nothing, a dialog on it included, so it
    /// neither records the dialog's view nor lifts the draw guard, in a
    /// subagent's view as in main's; and a dialog read in another
    /// subagent's view keeps its prompt: it may still be up, out of sight. An
    /// answered subagent dialog never ends a prompt main's hook raised. Only
    /// the rules start the edge, since the plugin's view also reads an
    /// overlay as a dialog, and a reading the plugin still calls a dialog
    /// keeps it: a footer no rule knows, its dialog still up. A clear refused
    /// because the record moved since `read` keeps the edge for the next
    /// reading. The dialog read is forgotten once nothing waits, and when
    /// `read` names another hook raise than the one it was read for. A
    /// hook-raised prompt with no dialog read ends here only once its draw
    /// deadline has passed ([`Self::undrawn`]); until then a read is due at
    /// that deadline.
    pub(super) fn follow_subagent_dialog(
        &mut self,
        read: StatusRead,
        reading: &Reading,
        agent_view: Option<&ViewReading>,
        quiet: bool,
    ) {
        let in_view = agent_view.and_then(|view| view.agent_in_view.as_deref());
        self.key_dialog_memory(read.raise);
        self.forget_spent_prompt(read);
        if reads_dialog(reading) {
            if quiet {
                self.subagent_dialog = in_view.map(str::to_owned);
                self.prompt_dialog_read = true;
            }
            return;
        }
        let Some(seen) = self.subagent_edge(in_view, quiet) else {
            return;
        };
        if agent_view.is_some_and(|view| view.dialog) {
            return;
        }
        if !seen && let Some(deadline) = self.undrawn(read, Instant::now()) {
            self.confirm.read_by(deadline);
            return;
        }
        let mut refused = false;
        let mut ended = false;
        self.registry
            .clear_answered_prompt_if(&self.session_id, "subagent view", |record| {
                refused = moved_since(record, read);
                ended = !refused && subagent_edge_ends(record, seen);
                ended
            });
        if !refused {
            self.subagent_dialog = None;
        }
        if ended {
            self.prompt_dialog_read = false;
        }
    }

    /// Forget the dialogs read when `raise` names another prompt than the
    /// one they were read for, and key the memory to it.
    fn key_dialog_memory(&mut self, raise: Option<RaiseRead>) {
        let raise = raise.map(|raise| raise.event_time);
        if self.prompt_raise != raise {
            self.prompt_raise = raise;
            self.subagent_dialog = None;
            self.prompt_dialog_read = false;
        }
    }

    /// The draw deadline of a hook-raised `AwaitingInput` in `read` that no
    /// reading or hold's look has seen a dialog for, while `now` is before
    /// it; `None` once a dialog was seen, past the deadline, or for a wait
    /// no hook raised. Until then no screen reading ends the prompt: its
    /// dialog draws seconds after the hook.
    fn undrawn(&mut self, read: StatusRead, now: Instant) -> Option<Instant> {
        self.key_dialog_memory(read.raise);
        let raise = read
            .raise
            .filter(|_| read.status == SessionStatus::AwaitingInput)?;
        (!self.prompt_dialog_read && now < raise.deadline).then_some(raise.deadline)
    }

    /// Hold the screen off leaving `read`'s `AwaitingInput` while its prompt
    /// is [`Self::undrawn`]: drop any window and candidate and read again at
    /// the deadline. Answers whether it held.
    fn hold_undrawn_prompt(&mut self, read: StatusRead, now: Instant) -> bool {
        let Some(deadline) = self.undrawn(read, now) else {
            return false;
        };
        self.confirm.window = None;
        self.confirm.candidate = None;
        self.confirm.read_by(deadline);
        true
    }

    /// Forget the dialogs read once `read` shows nothing waiting: the prompt
    /// they belonged to has ended.
    fn forget_spent_prompt(&mut self, read: StatusRead) {
        if read.status != SessionStatus::AwaitingInput && !read.pending {
            self.subagent_dialog = None;
            self.prompt_dialog_read = false;
        }
    }

    /// Whether a reading in `in_view` may end a prompt, and if so whether the
    /// last dialog was read in this same view: `None` for a half-drawn frame,
    /// main's view, another subagent's view than the dialog's, or no dialog
    /// recorded in a subagent's view while one was read elsewhere (main's
    /// view), since that dialog may still be up.
    fn subagent_edge(&self, in_view: Option<&str>, quiet: bool) -> Option<bool> {
        let in_view = in_view.filter(|_| quiet)?;
        match self.subagent_dialog.as_deref() {
            None => (!self.prompt_dialog_read).then_some(false),
            Some(dialog) => (dialog == in_view).then_some(true),
        }
    }

    /// Note a dialog on the grid while a hold keeps the screen from being
    /// read: it counts as read, and one in a subagent's view answered inside
    /// the hold still has its edge. Anything else on the grid changes nothing
    /// until a reading.
    fn note_held_off_dialog(&mut self) {
        self.look_during_hold(false);
    }

    /// Look at the grid while a hold keeps it from being read: note a dialog
    /// on it ([`Self::note_held_off_dialog`]) and, with `feed_chat`, hand it
    /// to the chat mirror under the same lock, unless its size changed since
    /// the last executed check. Nothing else: no rule writes a status, and
    /// the size the next check compares against stays as it was.
    fn look_during_hold(&mut self, feed_chat: bool) {
        let agent = self.session_agent();
        let dialog = {
            let screen = crate::sync::lock(&self.screen);
            if feed_chat && self.size.is_none_or(|last| last == screen.size()) {
                self.chat.observe(&screen);
            }
            agent.and_then(|agent| {
                crate::screen::dialogs::read_view(&agent, &screen)
                    .filter(|_| reads_dialog(&self.rules.read(&screen)))
            })
        };
        let Some(view) = dialog else {
            return;
        };
        // The dialog counts for the prompt the record last showed, the raise
        // whose own hold this look may be in.
        self.key_dialog_memory(self.wake.seen.and_then(|seen| seen.raise));
        self.prompt_dialog_read = true;
        if view.agent_in_view.is_some() {
            self.subagent_dialog = view.agent_in_view;
        }
    }

    /// A check inside a hold: the next one is due when the output settles,
    /// or at the hold's end, whichever comes first. In a hold another
    /// writer's move started, an agent's screen goes to the chat mirror on
    /// every check, settled or at the burst's max wait, as a check outside a
    /// hold would read it. The status rules wait for the hold to end.
    fn check_during_hold(&mut self, quiet: bool, settled_at: Option<Instant>, mode: Mode) {
        let hold_until = self.confirm.hold_until;
        let settle = settled_at.filter(|_| !quiet);
        self.confirm.check_at = Some(settle.map_or(hold_until, |at| at.min(hold_until)));
        if mode != Mode::Shell {
            self.look_during_hold(self.confirm.chat_through_hold);
        }
    }

    /// The first half of a check: the record as it stands, and whether the
    /// output has settled. `Err` carries what ends the check before the screen
    /// is read: a hold, a gone or finished record, or a record another writer
    /// moved since the last read.
    fn read_record(&mut self, now: Instant, mode: Mode) -> Result<(StatusRead, bool), Checked> {
        self.confirm.check_at = None;
        // Output since the last chunk's debounce: the frame may be half drawn,
        // and the burst goes on, so the next max-wait counts from here.
        let settled_at = self.last_output.map(|at| at + CHECK_DEBOUNCE);
        let quiet = settled_at.is_none_or(|at| now >= at);
        self.confirm.burst_from = (!quiet).then_some(now);
        if now < self.confirm.hold_until {
            self.check_during_hold(quiet, settled_at, mode);
            return Err(Checked::Done);
        }
        self.confirm.chat_through_hold = false;
        let Some(read) = record_status(&self.registry, &self.session_id) else {
            return Err(Checked::Gone);
        };
        self.note_read(read, mode, now)?;
        if matches!(read.status, SessionStatus::Stopped | SessionStatus::Error) {
            self.confirm.window = None;
            self.confirm.candidate = None;
            return Err(Checked::Done);
        }
        if !quiet {
            // Read the frame again once it settles, should no output follow.
            self.confirm.check_at = settled_at;
        }
        Ok((read, quiet))
    }

    /// Take `read` as the record last seen. `Err` carries what ends the check:
    /// another writer changed the record and its broadcast has not arrived
    /// yet, so the grid predates that change too.
    fn note_read(&mut self, read: StatusRead, mode: Mode, now: Instant) -> Result<(), Checked> {
        let before = self.wake.seen;
        if !self.wake.note(read) {
            return Ok(());
        }
        match self.record_moved(before, mode, now) {
            Moved::HooksFlipped => Err(Checked::HooksFlipped),
            Moved::Held => Err(Checked::Done),
            Moved::Ignored => Ok(()),
        }
    }

    /// Resolve a held turn end that has reached [`TURN_END_CEILING`], on a
    /// settled frame only: a half-drawn spinner must not land a false `Idle`.
    /// A spinner row is resolved by [`Self::ceiling_spinner`]. An overlay
    /// hides what the turn is doing, so it keeps the hold and writes nothing,
    /// and the reading after the overlay resolves it, or a weak idle lands it
    /// with its flag; meanwhile the check goes on, so a shell's prompt can
    /// still hand the shell back. A dialog never lands `Idle`: the agent asks
    /// (see [`Self::ceiling_dialog`]). Anything else lands `Idle`, with the
    /// flag the frame shows (`shown`). Answers whether that decided the check.
    fn turn_end_ceiling(
        &mut self,
        read: StatusRead,
        reading: &Reading,
        shown: bool,
        quiet: bool,
        now: Instant,
    ) -> bool {
        if !quiet
            || read.held.is_none_or(|held| now < held.ceiling)
            || reading.verdict == Verdict::Keep
        {
            return false;
        }
        self.confirm.window = None;
        self.confirm.candidate = None;
        // Set again only by a spinner hold this check keeps.
        self.ceiling_waits_quiet = false;
        if reads_dialog(reading) {
            self.ceiling_dialog(read);
            return true;
        }
        if TurnEndSign::of(reading) != TurnEndSign::Spinner {
            self.publish_as(read, SessionStatus::Idle, "ceiling", shown);
            return true;
        }
        self.ceiling_spinner(read, reading, shown, now);
        true
    }

    /// A spinner at the ceiling. A working title alone drops the held turn
    /// end, writing no status, and the idle box that follows is not held by
    /// the title ([`Self::stop_dropped`]). A spinner row keeps the hold while
    /// the terminal has written in the last [`TITLE_QUIET_LIMIT`], writing
    /// nothing, and the check waits for that quiet
    /// ([`Self::ceiling_waits_quiet`]), though a shell's prompt under the box
    /// still hands a shell-hosted agent's shell back: [`Self::check_frame`]
    /// goes on to it, and skips the ceiling while the hand-back's window
    /// confirms. Once the terminal has been quiet that
    /// long it lands `Idle` with the flag the frame shows (`shown`): the held
    /// `Stop` ended the turn, and the frozen frame only lifts the veto.
    fn ceiling_spinner(&mut self, read: StatusRead, reading: &Reading, shown: bool, now: Instant) {
        if reading.from_title {
            self.stop_dropped = self.drop_held_turn_end(read, "ceiling_spinner").is_some();
            return;
        }
        if self
            .last_output
            .is_none_or(|at| at + TITLE_QUIET_LIMIT <= now)
        {
            self.publish_as(read, SessionStatus::Idle, "ceiling_frozen", shown);
        } else {
            self.ceiling_waits_quiet = true;
        }
    }

    /// A dialog on screen at the ceiling: the agent asks, so the held turn
    /// end is dropped, never landed, and a status not yet `AwaitingInput` is
    /// raised to it past the dialog edge. One already `AwaitingInput` keeps
    /// its pending prompt and gets no write.
    fn ceiling_dialog(&mut self, read: StatusRead) {
        let Some(read) = self.drop_held_turn_end(read, "ceiling_dialog") else {
            return;
        };
        if read.status != SessionStatus::AwaitingInput {
            self.publish_as(read, SessionStatus::AwaitingInput, "ceiling_dialog", false);
        }
    }

    /// Forget the turn end `read` holds, logging `why`; answers the read with
    /// it gone, or `None` when the record moved first and nothing was written.
    fn drop_held_turn_end(&mut self, read: StatusRead, why: &'static str) -> Option<StatusRead> {
        self.ceiling_waits_quiet = false;
        if !clear_turn_end(&self.registry, &self.session_id, read) {
            return None;
        }
        // This watcher's own write, so its broadcast starts no hold.
        let read = StatusRead { held: None, ..read };
        self.wake.seen = Some(read);
        info!(session_id = %self.session_id, why, "turn end dropped");
        Some(read)
    }

    /// Follow a held turn end through one reading; answers whether that
    /// decided the check. Otherwise the reading goes the usual way, which
    /// writes nothing but what an idle or asking screen publishes. A spinner
    /// decides nothing: a blocked turn resolves by its next main hook event,
    /// and one between the hooks row and the idle box must keep what is held.
    fn follow_turn_end(
        &mut self,
        read: StatusRead,
        reading: &Reading,
        shown: bool,
        quiet: bool,
    ) -> bool {
        let Some(held) = read.held else {
            self.turn_end = TurnEndWatch::default();
            self.ceiling_waits_quiet = false;
            return false;
        };
        self.stop_dropped = false;
        self.ceiling_waits_quiet = false;
        self.turn_end.track(held.event_time);
        let sign = TurnEndSign::of(reading);
        let first_read = quiet && !self.turn_end.read;
        // A working title may outlive the turn: it uses up no read.
        self.turn_end.read |= quiet && !(reading.from_title && sign == TurnEndSign::Spinner);
        self.turn_end.hooks_seen |= sign == TurnEndSign::Hooks;
        if sign != TurnEndSign::Nothing || !first_read || self.turn_end.hooks_seen {
            return false;
        }
        self.confirm.window = None;
        self.confirm.candidate = None;
        self.publish_as(read, SessionStatus::Idle, "no_evidence", shown);
        true
    }

    /// The screen's reading, the background rule that fires on it, and
    /// whether its last non-empty row is a shell's prompt; `None` when the
    /// grid's size changed since the last executed check: the frame under the
    /// new size may be half drawn. A frame that is read, of an agent's
    /// screen (`mode` not [`Mode::Shell`]), goes to the chat mirror too.
    /// With `view_agent`, the same frame's view reading by that agent's
    /// plugin comes back too, and with `view_wanted` its chat reading beside
    /// it.
    fn read_screen(
        &mut self,
        mode: Mode,
        view_agent: Option<&AgentId>,
        view_wanted: bool,
    ) -> Option<ScreenRead> {
        let (size, resized, read) = {
            let screen = crate::sync::lock(&self.screen);
            let size = screen.size();
            let resized = self.size.is_some_and(|last| last != size);
            if !resized && mode != Mode::Shell {
                self.chat.observe(&screen);
            }
            let wanted = view_agent.filter(|_| !resized);
            let agent_view =
                wanted.and_then(|agent| crate::screen::dialogs::read_view(agent, &screen));
            let view = if view_wanted {
                wanted
                    .zip(agent_view.clone())
                    .map(|(agent, view)| (view, crate::screen::dialogs::read(agent, &screen)))
            } else {
                None
            };
            let read = ScreenRead {
                reading: self.rules.read(&screen),
                title_working: self.rules.title_reads_working(&screen),
                background: self.rules.read_background(&screen),
                prompt: rules::last_row_is_shell_prompt(&screen),
                agent_view,
                view,
            };
            (size, resized, read)
        };
        self.size = Some(size);
        (!resized).then_some(read)
    }

    /// Give back the typing lane when the session runs no agent, and when the
    /// view return has held it longer than [`VIEW_TURN_LIMIT`]: then its
    /// switch is abandoned too.
    fn mind_view_turn(&mut self, now: Instant, mode: Mode) {
        if mode == Mode::Shell {
            self.release_view_turn();
            return;
        }
        let Some(since) = self.view_turn_since else {
            return;
        };
        if now.duration_since(since) > VIEW_TURN_LIMIT {
            self.view_return.abandon();
            self.release_view_turn();
            warn!(
                session_id = %self.session_id,
                "the view switch held the typing lane too long; it is released"
            );
        }
    }

    fn release_view_turn(&mut self) {
        self.view_turn = None;
        self.view_turn_since = None;
    }

    /// The agent whose plugin reads this session's screen; `None` when the
    /// record is gone.
    fn session_agent(&self) -> Option<AgentId> {
        let arc = self.registry.get(&self.session_id)?;
        let agent = crate::sync::lock(&arc).agent.clone();
        Some(agent)
    }

    /// The session's PTY and agent, for the view return to type into and
    /// read with; `None` when the record is gone or has no PTY (logged
    /// once). Either way the view return gives back the typing lane.
    fn view_target(&mut self) -> Option<(Arc<PtyHandle>, AgentId)> {
        let Some(arc) = self.registry.get(&self.session_id) else {
            self.release_view_turn();
            return None;
        };
        let (pty, agent) = {
            let record = crate::sync::lock(&arc);
            (record.pty.clone(), record.agent.clone())
        };
        let Some(pty) = pty else {
            self.release_view_turn();
            if !self.no_pty_logged {
                self.no_pty_logged = true;
                info!(
                    session_id = %self.session_id,
                    "the session has no PTY; its terminal view is never switched"
                );
            }
            return None;
        };
        Some((pty, agent))
    }

    /// Hand one settled reading to the view return and carry out what it
    /// answers: its keys go to the PTY (never as the owner's input), its
    /// notices to the clients. After a key the screen is read again
    /// [`KEY_WAIT`] later even when no output comes.
    ///
    /// The view return acts only while it holds the session's typing lane:
    /// with another writer in it, the reading is skipped and the screen read
    /// again [`LANE_RETRY`] later. The lane is given back after a reading
    /// that pressed nothing and leaves no switch under way.
    fn drive_view(
        &mut self,
        pty: &PtyHandle,
        agent: &AgentId,
        view: &ViewReading,
        chat: Option<&ChatScreen>,
        now: Instant,
    ) {
        if self.view_turn.is_none() {
            let Some(turn) = pty.typing().try_take(Holder::ViewReturn) else {
                debug!(
                    session_id = %self.session_id,
                    holder = ?pty.typing().holder(),
                    "another writer holds the typing lane; the view return waits"
                );
                self.confirm.read_by(now + LANE_RETRY);
                return;
            };
            self.view_turn = Some(turn);
            self.view_turn_since = Some(now);
        }
        let mut pressed = false;
        for action in self.view_return.on_reading(agent, view, chat, now) {
            match action {
                ReturnAction::Press(key) => {
                    debug!(session_id = %self.session_id, ?key, "view return key");
                    if let Some(turn) = &self.view_turn {
                        turn.press(pty, key.to_bytes());
                    }
                    pressed = true;
                }
                ReturnAction::Notice(notice) => {
                    self.registry.announce_notice(&self.session_id, notice);
                }
                ReturnAction::Log(text) => info!(session_id = %self.session_id, "{text}"),
                ReturnAction::Warn(text) => warn!(session_id = %self.session_id, "{text}"),
            }
        }
        self.view_key_at = pressed.then_some(now);
        if !pressed && !self.view_return.busy() {
            self.release_view_turn();
        }
    }

    /// Publish the status the screen shows, at once or after its window;
    /// with no status to publish, follow the background work it shows
    /// (`background`). A hook-raised prompt whose dialog has not drawn yet
    /// is not left until its draw deadline ([`Self::hold_undrawn_prompt`]).
    fn follow_screen(
        &mut self,
        read: StatusRead,
        reading: &Reading,
        background: bool,
        quiet: bool,
        now: Instant,
    ) {
        let Some(target) = screen_target(reading).filter(|&target| target != read.status) else {
            self.confirm.candidate = None;
            self.follow_background(read, reading, background, now);
            return;
        };
        if read.status == SessionStatus::AwaitingInput && self.hold_undrawn_prompt(read, now) {
            return;
        }
        if publishes_at_once(read.status, target) {
            self.publish_at_once(read, target, quiet);
        } else {
            self.confirm.candidate = None;
            let no_stop = Self::turn_without_stop(read, reading, target);
            if no_stop && self.title_holds_turn(now) {
                self.confirm.window = None;
                return;
            }
            if self
                .confirm
                .agree_after(read, Target::Status(target), now, no_stop)
            {
                // The frame that publishes carries its own background flag.
                self.publish_as(read, target, "screen", background);
            }
        }
    }

    /// Whether `target` ends a hook-driven turn that no `Stop` has ended, and
    /// so waits for [`IDLE_WITHOUT_STOP`] before it publishes: a turn whose
    /// `Stop` was lost. An interrupt reads as its own end, so it keeps the
    /// short window.
    fn turn_without_stop(read: StatusRead, reading: &Reading, target: SessionStatus) -> bool {
        target == SessionStatus::Idle
            && read.status == SessionStatus::Working
            && read.hook_driven
            && read.held.is_none()
            && reading.rule.as_deref() != Some(INTERRUPT_RULE)
    }

    /// Whether a working title still holds a turn no `Stop` has ended: true
    /// until the terminal has been quiet for [`TITLE_QUIET_LIMIT`], when the
    /// check it schedules lets the idle screen's window open. Never once the
    /// ceiling dropped a held `Stop` on the title alone ([`Self::stop_dropped`]).
    fn title_holds_turn(&mut self, now: Instant) -> bool {
        let Some(limit) = self
            .last_output
            .map(|at| at + TITLE_QUIET_LIMIT)
            .filter(|&limit| self.title_working && !self.stop_dropped && now < limit)
        else {
            return false;
        };
        self.confirm.read_by(limit);
        true
    }

    /// Set the record's background flag after a window of checks showing
    /// background work (`shown`), or clear one this watcher set after a window
    /// showing none. Only an `Idle` record whose screen body reads `Idle`
    /// counts; anything else breaks the window.
    fn follow_background(
        &mut self,
        read: StatusRead,
        reading: &Reading,
        shown: bool,
        now: Instant,
    ) {
        let Some(on) = self.background_target(read, reading, shown) else {
            self.confirm.window = None;
            return;
        };
        if self.confirm.agree(read, Target::Background(on), now)
            && apply_screen_background(&self.registry, &self.session_id, read, on)
        {
            self.screen_set_background = on;
            // The write is this watcher's own: the next foreign move must not
            // read it as another writer's.
            if let Some(seen) = self.wake.seen.as_mut() {
                seen.background = on;
            }
        }
    }

    /// The background flag the screen asks the record for, or `None` when it
    /// asks for no change: the record or the screen body is not `Idle`, the
    /// flag already says what the screen shows, or the screen shows none and
    /// the flag is another writer's.
    fn background_target(&self, read: StatusRead, reading: &Reading, shown: bool) -> Option<bool> {
        let idle_body = reading.verdict == Verdict::State(ScreenState::Idle) && !reading.from_title;
        if !idle_body || read.status != SessionStatus::Idle {
            return None;
        }
        match (shown, record_background(&self.registry, &self.session_id)?) {
            (true, false) => Some(true),
            (false, true) if self.screen_set_background => Some(false),
            _ => None,
        }
    }

    /// In a shell not running an agent, count a settled check whose screen
    /// shows an agent with no shell prompt under it (`shown`); answers
    /// [`Checked::AgentShown`] once a whole window has. A check inside a
    /// burst of output neither counts nor breaks the window.
    fn watch_for_agent(
        &mut self,
        read: StatusRead,
        shown: bool,
        quiet: bool,
        now: Instant,
    ) -> Checked {
        if !quiet {
            return Checked::Done;
        }
        self.confirm.candidate = None;
        if !shown {
            self.confirm.window = None;
            return Checked::Done;
        }
        if self.confirm.agree(read, Target::AgentShown, now) {
            Checked::AgentShown
        } else {
            Checked::Done
        }
    }

    /// In a shell running an agent, count a check whose last row is the
    /// shell's prompt; once a whole window has, hand the shell back to its classifier
    /// (see [`hand_shell_back`]) and answer [`Checked::AgentEnded`]. A write
    /// that lands is this watcher's own, so its broadcast starts no hold.
    fn watch_for_agent_end(&mut self, read: StatusRead, now: Instant) -> Checked {
        self.confirm.candidate = None;
        // Read before the window confirms, since confirming closes it.
        let opened = self.confirm.opened_hook(read, Target::AgentGone);
        if !self.confirm.agree(read, Target::AgentGone, now) {
            return Checked::Done;
        }
        // A window that confirms was open, so the clock is only a fallback.
        let floor = opened.unwrap_or_else(hook_clock_now);
        match hand_shell_back(&self.registry, &self.session_id, read, floor) {
            Some(after) => {
                self.wake.seen = Some(after);
                self.screen_set_background = false;
                Checked::AgentEnded
            }
            None => Checked::Done,
        }
    }

    /// Publish a change that needs no window, once the frame is settled: read
    /// after output paused for [`CHECK_DEBOUNCE`], or by two executed checks
    /// in a row. Entering `AwaitingInput` also needs the dialog edge armed.
    fn publish_at_once(&mut self, read: StatusRead, target: SessionStatus, quiet: bool) {
        self.confirm.window = None;
        if target == SessionStatus::AwaitingInput && !self.dialog_edge_armed {
            self.confirm.candidate = None;
            return;
        }
        if quiet || self.confirm.candidate == Some((read, target)) {
            self.confirm.candidate = None;
            self.publish_as(read, target, "screen", false);
        } else {
            self.confirm.candidate = Some((read, target));
        }
    }

    /// Write `next` over `from`, with `shown` the background reading of the
    /// frame that asks for it, logging a turn end's landing as `how`; answers
    /// whether it wrote. A write that lands is this watcher's own, so its
    /// broadcast starts no hold; the flag written beside `Idle` is the screen's
    /// own only when no held turn end, nor a spared `Stop` beside the wait it
    /// leaves, also reported background work.
    fn publish_as(
        &mut self,
        from: StatusRead,
        next: SessionStatus,
        how: &'static str,
        shown: bool,
    ) -> bool {
        let wrote = apply_screen_status(
            &self.registry,
            &self.session_id,
            from,
            ScreenWrite { next, shown },
            &self.attention_tx,
        );
        if wrote {
            self.stop_dropped = false;
            self.ceiling_waits_quiet = false;
            debug!(
                target: "status_trace",
                session = %self.session_id,
                from = ?from.status,
                to = ?next,
                rule = ?self.last_rule,
                how,
                "status changed by a screen read"
            );
            // Leaving `AwaitingInput` cleared the prompt with the write
            // (`apply_watcher_status`), which is this watcher's own too.
            let left_prompt =
                from.status == SessionStatus::AwaitingInput && next != SessionStatus::AwaitingInput;
            self.wake.seen = Some(StatusRead {
                status: next,
                pending: from.pending && !left_prompt,
                held: None,
                raise: from.raise.filter(|_| !left_prompt),
                background: written_background(from, next, shown),
                ..from
            });
            self.screen_set_background = next == SessionStatus::Idle
                && shown
                && !spared_background(from)
                && !from.held.is_some_and(|held| held.background);
            if from.held.is_some() && next == SessionStatus::Idle {
                info!(session_id = %self.session_id, how, "turn end landed");
            }
            if next == SessionStatus::AwaitingInput {
                self.dialog_edge_armed = false;
            }
        }
        wrote
    }

    /// The record moved from `before` to what the wake now holds. A shell's
    /// hook-driven flip is left to the shell watcher; a shell not running
    /// an agent ignores any other move; otherwise the screen is held off.
    /// Whichever, a background flag the screen set stays its own only when
    /// the move touched neither the status nor the flag
    /// ([`moves_status_or_background`]).
    pub(super) fn record_moved(
        &mut self,
        before: Option<StatusRead>,
        mode: Mode,
        now: Instant,
    ) -> Moved {
        self.stop_dropped = false;
        self.ceiling_waits_quiet = false;
        if moves_status_or_background(before, self.wake.seen) {
            self.screen_set_background = false;
        }
        let hooks = |read: Option<StatusRead>| read.is_some_and(|read| read.hook_driven);
        if mode != Mode::Agent && hooks(before) != hooks(self.wake.seen) {
            return Moved::HooksFlipped;
        }
        if mode == Mode::Shell {
            return Moved::Ignored;
        }
        self.foreign_write(before, now);
        Moved::Held
    }

    /// Another writer moved the record from `before` to what the wake last
    /// saw: hold off the screen, which drops any check already scheduled, so
    /// a subagent's dialog on the grid is noted now. A move off
    /// `AwaitingInput` while the screen showed the dialog sets the dialog
    /// edge: a chat answer's (the record's [`SessionRecord::chat_answers`]
    /// moved with it) disarms it, since the dialog stays painted until the
    /// agent redraws; any other move (a hook ending the wait) arms it, so a
    /// dialog still on screen raises `AwaitingInput` again, whether a hook or
    /// the screen raised the wait. The count is compared between this read
    /// and the one before, so a chat answer never applies to a later move.
    /// The chat mirror still gets the grid at the next settle point inside
    /// the hold: at once when the output is already quiet.
    fn foreign_write(&mut self, before: Option<StatusRead>, now: Instant) {
        self.stop_dropped = false;
        self.ceiling_waits_quiet = false;
        self.note_held_off_dialog();
        let awaiting = |read: Option<StatusRead>| {
            read.is_some_and(|read| read.status == SessionStatus::AwaitingInput)
        };
        let answers = |read: Option<StatusRead>| read.map(|read| read.chat_answers);
        let chat_answered = answers(before) != answers(self.wake.seen);
        let dialog_shown = self.last_verdict == Some(Verdict::State(ScreenState::AwaitingInput));
        if awaiting(before) && !awaiting(self.wake.seen) && dialog_shown {
            self.dialog_edge_armed = !chat_answered;
        }
        self.confirm.hold(now);
        self.confirm.chat_through_hold = true;
        let settled = self
            .last_output
            .map_or(now, |at| (at + CHECK_DEBOUNCE).max(now));
        self.confirm.read_by(settled);
    }
}

/// The status a screen reading asks for, or `None` when it asks for none: an
/// overlay, an unmatched screen, or a state read from the title alone, which
/// never writes.
fn screen_target(reading: &Reading) -> Option<SessionStatus> {
    match reading.verdict {
        Verdict::State(_) if reading.from_title => None,
        Verdict::State(ScreenState::Working) => Some(SessionStatus::Working),
        Verdict::State(ScreenState::AwaitingInput) => Some(SessionStatus::AwaitingInput),
        Verdict::State(ScreenState::Idle) => Some(SessionStatus::Idle),
        Verdict::Keep | Verdict::HooksRunning | Verdict::Background | Verdict::NoMatch => None,
    }
}

/// Whether the screen's change from `from` to `to` publishes on one check:
/// a spinner promoting `Idle`, and a dialog raising `AwaitingInput`. Every
/// other change waits for its window.
fn publishes_at_once(from: SessionStatus, to: SessionStatus) -> bool {
    matches!(
        (from, to),
        (SessionStatus::Idle, SessionStatus::Working)
            | (
                SessionStatus::Idle | SessionStatus::Working,
                SessionStatus::AwaitingInput
            )
    )
}

/// The registry's session events, read for one session: a hook event or
/// another writer changes the record's status, hook stamp or hook-driven flag
/// without any PTY byte, and the watcher has to react to that change (it
/// holds off reading its screen; a plain shell also restarts its idle
/// deadline, and switches modes when the hook-driven flag flips).
pub(super) struct RecordWake {
    pub(super) events: broadcast::Receiver<SessionEvent>,
    /// False once the registry's event stream has closed.
    pub(super) open: bool,
    /// The record last seen; `None` once the record is gone.
    pub(super) seen: Option<StatusRead>,
}

impl RecordWake {
    /// Subscribe before the watcher task starts, so an event that lands
    /// before its first poll is not missed.
    fn new(registry: &Arc<SessionRegistry>, session_id: &str) -> Self {
        Self {
            events: registry.subscribe(),
            open: true,
            seen: record_status(registry, session_id),
        }
    }

    /// Take one registry event; answers whether this session's record changed
    /// since the last one seen. A lagged stream re-reads the record, since the
    /// missed events may have changed it.
    pub(super) fn changed(
        &mut self,
        registry: &Arc<SessionRegistry>,
        session_id: &str,
        event: Result<SessionEvent, broadcast::error::RecvError>,
    ) -> bool {
        match event {
            Ok(SessionEvent::Updated(snapshot, _)) if snapshot.id == session_id => {
                self.reread(registry, session_id)
            }
            Ok(_) => false,
            Err(broadcast::error::RecvError::Lagged(_)) => self.reread(registry, session_id),
            Err(broadcast::error::RecvError::Closed) => {
                self.open = false;
                false
            }
        }
    }

    /// Re-read the record; answers whether it moved since the last one seen.
    /// The idle tick calls it too, since a registry update writes the record
    /// before it broadcasts the change.
    pub(super) fn reread(&mut self, registry: &Arc<SessionRegistry>, session_id: &str) -> bool {
        let mark = record_status(registry, session_id);
        let changed = mark != self.seen;
        self.seen = mark;
        changed
    }

    /// When the turn end last seen reaches [`TURN_END_CEILING`].
    fn ceiling(&self) -> Option<Instant> {
        Some(self.seen?.held?.ceiling)
    }

    /// [`Self::reread`] over a read the caller has already taken.
    fn note(&mut self, read: StatusRead) -> bool {
        let changed = Some(read) != self.seen;
        self.seen = Some(read);
        changed
    }
}
