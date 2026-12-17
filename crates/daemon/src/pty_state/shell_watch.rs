//! The plain shell's watcher: its output-volume classifier, and the screen
//! checks it runs while an agent runs in the shell.

use super::agent_shown::agent_shown_in_shell;
use super::screen_watch::{Checked, Mode, Moved, ScreenWatch};
use super::status::{StatusRead, apply_watcher_status, record_status};
use super::{
    AttentionEvent, LAUNCH_HOLD, SHELL_ECHO_BUDGET_PER_INPUT_BYTE, SHELL_IDLE_AFTER,
    SHELL_MIN_WORKING_EXCESS, SHELL_MIN_WORKING_OUTPUT, ShellStreams, Sight, VOLUME_WINDOW,
};
use crate::osc_title::TitleActivity;
use crate::session::SessionRegistry;
use protocol::SessionStatus;
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

/// The agent's exit output after a hook-reported end arrives within this window;
/// measured blips ended within 60 ms of the hook. During it the classifier
/// never promotes to `Working` and a screen sighting of the agent is ignored.
pub(super) const HOOK_END_HOLD: Duration = Duration::from_secs(2);

/// What a spawn did to a plain shell just before its watcher starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellLaunch {
    /// A plain shell, or a reattached session: nothing was typed into it, or
    /// whatever was typed is long over.
    Plain,
    /// The spawn has just typed an agent's launch line into this shell: its
    /// echo and the agent's first paint are not a command's work.
    AgentTyped,
}

/// Spawn a background task that sets a plain shell's status.
///
/// The task feeds the shell's grid from its PTY output, in every mode. While
/// an agent runs in the shell (hooks drive it, or its screen showed the agent
/// for a whole window without them), it runs the agent watcher's screen check
/// (see [`watch`]), and `attention_tx` receives one event each time the screen
/// moves the session into `AwaitingInput`. Once the grid's last non-empty row
/// has been the shell's prompt for a whole window, the agent has ended (its
/// last frame stays painted above the prompt): the shell is handed back to
/// its classifier (see [`hand_shell_back`]). A screen no agent rule matches,
/// or the agent's title alone, with no prompt back, keeps the agent running.
/// Without hooks, the shell enters that mode once settled output (read after
/// [`CHECK_DEBOUNCE`] of quiet, never inside a burst) has shown the agent's
/// screen, with no shell prompt under it, for a whole window.
///
/// A shell not running an agent keeps its classifier: command output sets the
/// status to `Working`, while echoed input and prompt redraws leave it
/// `Idle`, and [`SHELL_IDLE_AFTER`] of silence ends a `Working`. `initial` is
/// the status the session's record already carries; the classifier only
/// moves between `Idle` and `Working`, so any other stored status seeds
/// `Idle` (see [`State::seed_plain_shell`]). Output during the watcher's
/// starting [`FOREIGN_WRITE_HOLD`] (a reattached session's replay) only feeds
/// the grid. When hooks start or stop driving the shell, the classifier's
/// state is seeded again from the record and the screen is held off for
/// [`FOREIGN_WRITE_HOLD`]; on every return to the classifier, its volume
/// windows, title and silence start afresh. After a spawn typed an agent's
/// launch line into the shell (`launch` is [`ShellLaunch::AgentTyped`]), the
/// classifier and its idle tick stay off for [`LAUNCH_HOLD`] or until the
/// agent shows on screen, its hooks take over or it ends, so the line's echo
/// and the agent's first paint never read as a turn. After a hook-reported
/// agent end, the classifier never promotes and a screen sighting of the agent
/// is ignored for [`HOOK_END_HOLD`], while the idle tick still ends a stale
/// `Working`. `streams.rules` are the screen rules the check reads the screen
/// with: those of the session's agent.
pub fn watch_plain_shell(
    registry: &Arc<SessionRegistry>,
    session_id: String,
    streams: ShellStreams,
    attention_tx: mpsc::UnboundedSender<AttentionEvent>,
    initial: SessionStatus,
    launch: ShellLaunch,
) {
    let start = Instant::now();
    let ShellStreams {
        mut output,
        input_pulses,
        screen,
        rules,
        chat,
    } = streams;
    let sight = Sight {
        screen,
        rules,
        chat,
    };
    let watch = ScreenWatch::new(registry, session_id, sight, attention_tx);
    let mut watcher = ShellWatcher {
        replay_until: watch.confirm.hold_until,
        watch,
        input_pulses,
        state: State::seed_plain_shell(initial),
        quiet_from: start,
        idle_checked: false,
        in_window: VecDeque::new(),
        out_window: VecDeque::new(),
        title_activity: TitleActivity::new(),
        agent_on_screen: false,
        launching_until: match launch {
            ShellLaunch::AgentTyped => Some(start + LAUNCH_HOLD),
            ShellLaunch::Plain => None,
        },
        hook_end_until: None,
    };
    tokio::spawn(async move { watcher.run(&mut output).await });
}

/// One plain shell's status watcher: the screen check it runs while an agent
/// runs in the shell, and the classifier it runs otherwise.
struct ShellWatcher {
    watch: ScreenWatch,
    /// The end of the watcher's starting hold: output before it is a
    /// reattached session's replay, not shell activity.
    replay_until: Instant,
    input_pulses: mpsc::UnboundedReceiver<usize>,
    /// The classifier's own view of the status.
    state: State,
    /// When the current stretch of silence began: the last output, or the
    /// last record change.
    quiet_from: Instant,
    /// The idle tick fires once per stretch of silence.
    idle_checked: bool,
    in_window: VecDeque<(Instant, u32)>,
    out_window: VecDeque<(Instant, u32)>,
    title_activity: TitleActivity,
    /// Whether the screen showed an agent for a whole window while hooks were
    /// not driving the shell: the agent started without hooks.
    agent_on_screen: bool,
    /// The end of the launch hold of a shell the spawn typed an agent's
    /// launch line into ([`ShellLaunch::AgentTyped`]): until then, or until
    /// the agent shows on screen, its hooks take over or it ends, the
    /// classifier and the idle tick stay off. `None` once the launch is over,
    /// and for a [`ShellLaunch::Plain`] shell.
    launching_until: Option<Instant>,
    /// The end of the hold after a hook-reported agent end: until then the
    /// classifier never promotes to `Working` and a screen sighting of the
    /// agent is ignored, while the idle tick still ends a stale `Working`.
    /// `None` outside that hold.
    hook_end_until: Option<Instant>,
}

impl ShellWatcher {
    /// Whether an agent runs in the shell: hooks drive it, or its screen
    /// showed one.
    fn mode(&self) -> Mode {
        let hooks = self.watch.wake.seen.is_some_and(|read| read.hook_driven);
        if hooks || self.agent_on_screen {
            Mode::ShellAgent
        } else {
            Mode::Shell
        }
    }

    /// Whether the agent the spawn typed into the shell is still starting at
    /// `now`: its launch line's echo and first paint are not shell activity.
    fn launching(&self, now: Instant) -> bool {
        self.launching_until.is_some_and(|until| now < until) && self.mode() == Mode::Shell
    }

    /// Whether the hook-end hold covers `now`, clearing it once it has passed.
    fn in_hook_end_hold(&mut self, now: Instant) -> bool {
        if self.hook_end_until.is_some_and(|until| now >= until) {
            self.hook_end_until = None;
        }
        self.hook_end_until.is_some()
    }

    async fn run(&mut self, output: &mut mpsc::UnboundedReceiver<Vec<u8>>) {
        loop {
            let mode = self.mode();
            let next_check = self.watch.next_check();
            let next_idle_check = self.quiet_from + SHELL_IDLE_AFTER;
            let idle_due = mode == Mode::Shell
                && !self.launching(Instant::now())
                && !self.idle_checked
                && plain_shell_idle_due(&self.watch.registry, &self.watch.session_id, self.state);
            // In arm order: output is fed before a due check reads the grid,
            // and a record change re-arms the idle deadline before a stale
            // deadline can fire.
            tokio::select! {
                biased;
                msg = output.recv() => match msg {
                    Some(bytes) => {
                        if self.on_output(&bytes, mode).is_break() {
                            return;
                        }
                    }
                    None => return,
                },
                pulse = self.input_pulses.recv() => {
                    if let Some(n) = pulse {
                        let now = Instant::now();
                        push_window(&mut self.in_window, now, n);
                        trim_window(&mut self.in_window, now);
                    }
                },
                event = self.watch.wake.events.recv(), if self.watch.wake.open => {
                    let before = self.watch.wake.seen;
                    if self.watch.wake.changed(&self.watch.registry, &self.watch.session_id, event) {
                        self.record_moved(before, mode);
                    }
                },
                () = sleep_until(next_check.unwrap_or_else(Instant::now)), if next_check.is_some() => {
                    if self.check(Instant::now(), mode).is_break() {
                        return;
                    }
                },
                () = sleep_until(next_idle_check), if idle_due => {
                    // A record change whose broadcast is still on its way
                    // starts a new stretch instead of meeting the old deadline.
                    let before = self.watch.wake.seen;
                    if self.watch.wake.reread(&self.watch.registry, &self.watch.session_id) {
                        self.record_moved(before, mode);
                    } else {
                        self.idle_checked = true;
                        on_plain_shell_idle(
                            &self.watch.registry,
                            &self.watch.session_id,
                            &mut self.state,
                        );
                    }
                }
            }
        }
    }

    /// Feed one chunk into the grid and the volume windows, run the classifier
    /// on it while no agent is running, and run the screen check if it is
    /// due. A replay chunk only feeds the grid. Breaks once the record is gone.
    fn on_output(&mut self, bytes: &[u8], mode: Mode) -> ControlFlow<()> {
        let now = Instant::now();
        if now < self.replay_until {
            // The title the replay leaves is the one later chunks compare to.
            self.title_activity.feed(bytes);
            self.watch.feed(bytes, now);
            return ControlFlow::Continue(());
        }
        self.quiet_from = now;
        self.idle_checked = false;
        // Drain any input pulses that landed in our channel before (or
        // alongside) this output chunk so the echo budget is computed against
        // the right input volume: a fast typist's keystroke must not race
        // ahead of its own echo into the Working state.
        while let Ok(n) = self.input_pulses.try_recv() {
            push_window(&mut self.in_window, now, n);
        }
        push_window(&mut self.out_window, now, bytes.len());
        trim_window(&mut self.in_window, now);
        trim_window(&mut self.out_window, now);
        // A title change (e.g. a `cd` that repaints the cwd in the prompt)
        // counts as activity alongside command output.
        let title_changed = self.title_activity.feed(bytes);
        let due = self.watch.feed(bytes, now);
        if mode == Mode::Shell && !self.launching(now) {
            self.classify(title_changed, now);
        }
        if due {
            return self.check(now, mode);
        }
        ControlFlow::Continue(())
    }

    /// Run the shell classifier over the volume windows. During the hook-end
    /// hold it keeps the current state, so the agent's exit output and title
    /// activity never promote the shell.
    fn classify(&mut self, title_changed: bool, now: Instant) {
        let held = self.in_hook_end_hold(now);
        let registry = &self.watch.registry;
        let session_id = &self.watch.session_id;
        match record_status(registry, session_id) {
            Some(read) if read.hook_driven => {
                // Hooks have started driving the shell and their broadcast has
                // not arrived yet: a classifier promotion would overwrite a
                // hook-reported `AwaitingInput` with `Working`.
                self.state = State::seed_plain_shell(read.status);
            }
            Some(read) => {
                let in_sum = window_sum(&self.in_window);
                let out_sum = window_sum(&self.out_window);
                let working = !held && (shell_output_is_working(in_sum, out_sum) || title_changed);
                let next = if working { State::Working } else { self.state };
                on_plain_shell_transition(registry, session_id, &mut self.state, next, read);
            }
            // The record is gone; there is nothing to write.
            None => {}
        }
    }

    /// Run the screen check and act on what it found. Breaks once the record
    /// is gone.
    fn check(&mut self, now: Instant, mode: Mode) -> ControlFlow<()> {
        match self.watch.check(now, mode) {
            Checked::Gone => return ControlFlow::Break(()),
            Checked::Done => {}
            Checked::HooksFlipped => self.hooks_flipped(now),
            Checked::AgentShown => {
                if self.in_hook_end_hold(now) {
                    return ControlFlow::Continue(());
                }
                // Agent mode reads the screen at once, from a fresh window.
                self.launching_until = None;
                self.hook_end_until = None;
                self.agent_on_screen = true;
                self.watch.confirm.check_at = Some(now);
                agent_shown_in_shell(&self.watch.registry, &self.watch.session_id);
            }
            Checked::AgentEnded => {
                self.launching_until = None;
                self.hook_end_until = None;
                self.agent_on_screen = false;
                self.reseed();
                self.start_shell_mode(now);
            }
        }
        ControlFlow::Continue(())
    }

    /// The record moved from `before` to what the wake now holds: a new
    /// stretch of silence starts, and a hook-driven flip switches modes.
    fn record_moved(&mut self, before: Option<StatusRead>, mode: Mode) {
        let now = Instant::now();
        self.quiet_from = now;
        self.idle_checked = false;
        if self.watch.record_moved(before, mode, now) == Moved::HooksFlipped {
            self.hooks_flipped(now);
        }
    }

    /// Hooks started or stopped driving the shell: drop any window, seed the
    /// classifier from the record, and hold off the screen. The agent's
    /// launch, if one was typed, is over. When hooks stopped driving, the
    /// agent ended and the shell is back with its classifier: for
    /// [`HOOK_END_HOLD`] after the flip, exit output never promotes it and a
    /// screen sighting of the agent is ignored, while the idle tick still ends
    /// a stale `Working`.
    fn hooks_flipped(&mut self, now: Instant) {
        self.launching_until = None;
        self.hook_end_until = None;
        self.watch.confirm.hold(now);
        self.reseed();
        if self.mode() == Mode::Shell {
            self.hook_end_until = Some(now + HOOK_END_HOLD);
            self.start_shell_mode(now);
        }
    }

    /// The classifier takes the shell back: the volume, the title and the
    /// silence it saw while the agent ran are not the shell's activity.
    fn start_shell_mode(&mut self, now: Instant) {
        self.in_window.clear();
        self.out_window.clear();
        self.title_activity = TitleActivity::new();
        self.quiet_from = now;
        self.idle_checked = false;
    }

    /// Seed the classifier from the record the wake last saw.
    fn reseed(&mut self) {
        if let Some(read) = self.watch.wake.seen {
            self.state = State::seed_plain_shell(read.status);
        }
    }
}

/// Run a plain shell classifier's idle transition once a silence has lasted
/// [`SHELL_IDLE_AFTER`].
///
/// A record left `Working` by hooks that have ended is adopted first, so the
/// demotion writes even when no PTY chunk synced the local state since. A
/// record hooks drive is left to the screen check.
fn on_plain_shell_idle(registry: &Arc<SessionRegistry>, session_id: &str, state: &mut State) {
    if let Some(read) = record_status(registry, session_id).filter(|read| !read.hook_driven) {
        *state = State::seed_plain_shell(read.status);
        on_plain_shell_transition(registry, session_id, state, State::Idle, read);
    }
}

fn push_window(window: &mut VecDeque<(Instant, u32)>, now: Instant, bytes: usize) {
    let n = u32::try_from(bytes).unwrap_or(u32::MAX);
    window.push_back((now, n));
}

fn trim_window(window: &mut VecDeque<(Instant, u32)>, now: Instant) {
    let cutoff = now.checked_sub(VOLUME_WINDOW).unwrap_or(now);
    while let Some(&(t, _)) = window.front() {
        if t < cutoff {
            window.pop_front();
        } else {
            break;
        }
    }
}

fn window_sum(window: &VecDeque<(Instant, u32)>) -> u64 {
    window.iter().map(|(_, n)| u64::from(*n)).sum()
}

pub(super) fn shell_output_is_working(input_bytes: u64, output_bytes: u64) -> bool {
    let budget = input_bytes
        .saturating_mul(SHELL_ECHO_BUDGET_PER_INPUT_BYTE)
        .saturating_add(SHELL_MIN_WORKING_EXCESS);
    output_bytes >= SHELL_MIN_WORKING_OUTPUT && output_bytes > budget
}

/// A plain shell classifier's own view of its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Idle,
    Working,
}

impl State {
    /// The plain-shell classifier's starting point for a record already
    /// carrying `status`. The classifier only moves between `Idle` and
    /// `Working`, so every other stored status starts at `Idle`.
    pub(super) fn seed_plain_shell(status: SessionStatus) -> Self {
        match status {
            SessionStatus::Working => Self::Working,
            SessionStatus::Spawning
            | SessionStatus::Idle
            | SessionStatus::AwaitingInput
            | SessionStatus::Stopped
            | SessionStatus::Error => Self::Idle,
        }
    }
}

impl From<State> for SessionStatus {
    fn from(s: State) -> Self {
        match s {
            State::Idle => SessionStatus::Idle,
            State::Working => SessionStatus::Working,
        }
    }
}

/// Whether a plain shell classifier's idle tick is due: its own `Working`, or
/// a record still reporting `Working` when the PTY goes quiet (one whose
/// hooks have since ended). A record hooks drive is the screen check's.
fn plain_shell_idle_due(registry: &Arc<SessionRegistry>, session_id: &str, state: State) -> bool {
    match record_status(registry, session_id) {
        Some(read) => {
            !read.hook_driven && (state == State::Working || read.status == SessionStatus::Working)
        }
        None => state == State::Working,
    }
}

pub(super) fn on_plain_shell_transition(
    registry: &Arc<SessionRegistry>,
    session_id: &str,
    current: &mut State,
    next: State,
    read: StatusRead,
) {
    if next == *current {
        return;
    }
    *current = next;
    registry.update(session_id, |rec| {
        if rec.hook_driven != read.hook_driven || rec.main_hook_time != read.main_hook_time {
            return;
        }
        apply_watcher_status(rec, SessionStatus::from(next));
    });
}
