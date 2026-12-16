//! Status detection for PTY-driven sessions.
//!
//! An interactive agent session's status comes from its hooks and from its
//! screen. [`watch`] feeds the session's grid and, once output settles, reads
//! it with the session's agent's screen rules
//! ([`crate::screen::rules::CompiledRules::read`]). What the screen shows is
//! published behind hysteresis, a hold after any other writer's change, and a
//! guard that refuses the write once the record has moved since the read. A
//! quiet screen is never read as idle on its own: a spinner still on screen
//! keeps a turn `Working` however long the PTY is silent.
//!
//! A plain shell ([`watch_plain_shell`]) runs the same screen check while
//! an agent runs in it: while hooks drive it, or once its screen has shown
//! the agent for a whole confirmation window. Once the shell's prompt has been
//! back on the grid's last row for a whole window, the shell is handed back
//! to its heuristic classifier:
//! - an output-vs-input byte-volume comparison: command output outpaces
//!   keystroke echo and promotes to `working`
//! - a terminal-title heartbeat: a title change counts as activity (see
//!   [`crate::osc_title::TitleActivity`])
//! - an idle timeout with hysteresis: promotion to `working` happens on the
//!   first qualifying chunk, but demotion back to `idle` waits for
//!   [`SHELL_IDLE_AFTER`] of silence

mod agent_shown;
mod confirm;
mod screen_watch;
mod screen_write;
mod shell_watch;
mod status;

pub(crate) use agent_shown::promote_plain_shell;
pub use agent_shown::{AgentReading, agent_reading};
pub use shell_watch::{ShellLaunch, watch_plain_shell};
pub use status::{announce_awaiting_input, apply_status};

use crate::chat_mirror::ChatTap;
use crate::screen::SharedScreen;
use crate::screen::rules::CompiledRules;
use crate::session::SessionRegistry;
use crate::view_drive::{DRIVE_LIMIT, KEY_WAIT};
use protocol::AttentionReason;
use screen_watch::ScreenWatch;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Silence required before a plain shell classifier's `Working` settles back
/// to `Idle`. Deliberately asymmetric with promotion (which is immediate): a
/// command repainting once a second (an elapsed-time counter) must hold
/// `working` instead of flapping. 2.5 s clears a 1 Hz cadence with room for
/// scheduler jitter while still reading as "idle" promptly once the command
/// really stops.
const SHELL_IDLE_AFTER: Duration = Duration::from_millis(2500);

/// Sliding window used to compare input vs output byte volume. Chosen to be
/// long enough to smooth out inter-keystroke timing for slow typists, short
/// enough that the dot reacts to command output within a fraction of a second.
const VOLUME_WINDOW: Duration = Duration::from_millis(750);

/// Shells echo commands and prompts, but a real command's output should
/// outpace that echo quickly. PowerShell's `PSReadLine` drives this — one
/// keystroke can repaint the current line with syntax-highlighted colors,
/// emitting cursor-position escapes, color resets, and the redrawn line
/// (easily 60–200 bytes per char). Keep this loose enough for `ls`-class
/// commands but generous enough that typing doesn't flap the status dot.
const SHELL_ECHO_BUDGET_PER_INPUT_BYTE: u64 = 64;
const SHELL_MIN_WORKING_OUTPUT: u64 = 320;
const SHELL_MIN_WORKING_EXCESS: u64 = 256;

/// Quiet time after a chunk of output before a watcher reads the screen, so
/// a repaint split across chunks is read whole.
const CHECK_DEBOUNCE: Duration = Duration::from_millis(40);

/// The longest a check waits behind continuous output: a waiting dialog's
/// tool marker blinks every frame, which would otherwise defer it forever.
const CHECK_MAX_WAIT: Duration = Duration::from_millis(150);

/// The least time between two checks that both count toward a gated change.
const CONFIRM_SPACING: Duration = Duration::from_millis(150);

/// Agreeing checks a gated change needs before it publishes.
const CONFIRM_CHECKS: u8 = 3;

/// A gated change publishes on its first agreeing check this long after its
/// first one, however many have counted.
const CONFIRM_CAP: Duration = Duration::from_millis(700);

/// How long an idle reading must hold to end a hook-driven turn that no `Stop`
/// has ended. While a task is in progress each model step opens on a spinner
/// row no rule reads for a little over a second, and a window of
/// [`CONFIRM_CAP`] would publish `Idle` under it. A `Stop` that was lost still
/// ends the turn once this has passed, unless a working title holds it past
/// that (see [`TITLE_QUIET_LIMIT`]). A `Stop` that came and was dropped at
/// [`TURN_END_CEILING`] on the title alone is not held by the title.
const IDLE_WITHOUT_STOP: Duration = Duration::from_secs(3);

/// How long a working title holds a turn no `Stop` has ended: a CLI that goes
/// quiet for this long hands the turn back, so a dead or hung one still reads
/// `Idle` without the owner doing anything.
const TITLE_QUIET_LIMIT: Duration = TURN_END_CEILING;

/// The rule that reads an Esc interrupt's row: an interrupted turn fires no
/// `Stop` and says so on screen, so it keeps the short window.
const INTERRUPT_RULE: &str = "idle_interrupted";

/// How long a watcher leaves the screen unread after another writer changes
/// the status or the hook stamp, and after it starts: the grid may still show
/// the frame from before the change.
const FOREIGN_WRITE_HOLD: Duration = Duration::from_millis(700);

/// How long after a hook raised a prompt the screen may not end it unless a
/// reading or a hold's look has seen a dialog for it: a dialog draws seconds
/// after its async hook, so the screen between the two still shows what came
/// before. The slowest measured draw took about 3 s; the deadline leaves room
/// for a loaded machine.
const DIALOG_DRAW_DEADLINE: Duration = Duration::from_secs(10);

/// How long a shell the spawn typed an agent's launch line into keeps its
/// classifier off, unless the agent shows on screen or its hooks take over
/// first: the injector's own limit for the agent to start.
const LAUNCH_HOLD: Duration = crate::inject::MIN_STARTUP_CAP;

/// The longest a turn end stays held. Past it a settled frame showing a turn
/// that runs by its title alone drops the turn end; a spinner row keeps it
/// while the terminal still writes, and lands `Idle` once it has been quiet
/// for [`TITLE_QUIET_LIMIT`]: the held `Stop` ended the turn, and the frozen
/// frame only lifts the spinner's veto. An overlay that hides the screen keeps
/// it until the overlay closes; anything else lands `Idle`. After a drop on
/// the title alone, the idle box that follows ends the turn after
/// [`IDLE_WITHOUT_STOP`] whatever the title says.
const TURN_END_CEILING: Duration = Duration::from_secs(60);

/// How soon the view switch reads the screen again after another writer
/// held the session's typing lane.
const LANE_RETRY: Duration = Duration::from_millis(500);

/// The longest the view switch holds the typing lane: two whole drives and a
/// key's wait. Past it the switch is abandoned and the lane given back.
const VIEW_TURN_LIMIT: Duration = DRIVE_LIMIT.saturating_mul(2).saturating_add(KEY_WAIT);

pub struct AttentionEvent {
    pub session_id: String,
    pub reason: AttentionReason,
}

/// What a plain shell's status watcher reads: the session's output, every
/// chunk of it, the byte counts of the user input forwarded to it, the grid it feeds that
/// output into and reads the agent's screen from, the agent's rules, and the
/// chat mirror's tap each reading of a running agent's screen goes to.
pub struct ShellStreams {
    /// The output's lossless tap ([`crate::pty::PtyOutput::subscribe_lossless`]).
    pub output: mpsc::UnboundedReceiver<Vec<u8>>,
    pub input_pulses: mpsc::UnboundedReceiver<usize>,
    pub screen: SharedScreen,
    pub rules: Arc<CompiledRules>,
    pub chat: ChatTap,
}

/// What an agent session's status watcher reads: the session's output, every
/// chunk of it, the grid it feeds that output into and reads the status from,
/// the agent's rules, and the chat mirror's tap each reading goes to.
pub struct AgentStreams {
    /// The output's lossless tap ([`crate::pty::PtyOutput::subscribe_lossless`]).
    pub output: mpsc::UnboundedReceiver<Vec<u8>>,
    pub screen: SharedScreen,
    pub rules: Arc<CompiledRules>,
    pub chat: ChatTap,
}

/// What a screen check reads and hands its reading to: the grid, the agent's
/// rules and the chat mirror's tap.
struct Sight {
    screen: SharedScreen,
    rules: Arc<CompiledRules>,
    chat: ChatTap,
}

/// Spawn a background task that feeds an agent session's grid from its PTY
/// output and sets the session's status from what the grid shows.
///
/// Each chunk is fed into `streams.screen`; a check then reads the screen
/// [`CHECK_DEBOUNCE`] after the output pauses, or [`CHECK_MAX_WAIT`] into a
/// burst. Entering `AwaitingInput` from `Idle` or `Working`, and a spinner
/// promoting `Idle` to `Working`, publish without a window, but only from a
/// settled frame: a check after output paused for [`CHECK_DEBOUNCE`], or two
/// executed checks in a row that agree. A dialog raises `AwaitingInput` only
/// on its edge: once the session has entered or been taken off a prompt the
/// screen still shows, a dialog raises nothing until a check has read
/// something else (a chat answer leaves the answered dialog painted until
/// the agent redraws). Every other change (leaving
/// `AwaitingInput`, `Working` to `Idle`) publishes only after
/// [`CONFIRM_CHECKS`] agreeing checks at least [`CONFIRM_SPACING`] apart, or on
/// the first agreeing check [`CONFIRM_CAP`] after the window opened, all read
/// against the same record. A reading taken from the title alone, an overlay,
/// or a screen no rule matches never writes. In an agent session it breaks
/// any open window, as an overlay does in a shell running an agent; there a
/// title-only or unmatched frame parks the window instead ([`Confirm::park`]),
/// which keeps its count until a check can read it again.
///
/// Beside an `Idle` record whose screen body reads `Idle`, the agent's
/// background rules ([`CompiledRules::read_background`]) set the record's
/// `background` flag after the same window, and clear it after one only when
/// this watcher set it: a flag a hook set, or one set before another writer
/// moved the status, the flag, the turn end, the pending prompt or the chat
/// answers or ended hook driving, is left for its own writer to clear. A hook
/// event that only moves the main hook stamp, or starts hook driving, leaves
/// the flag the screen's own.
///
/// When another writer (a hook event, a chat answer, an exit) changes the
/// record's status, hook stamp or hook-driven flag, the screen is left unread
/// for [`FOREIGN_WRITE_HOLD`], and so it is when the watcher starts (while a
/// reattached session's replay lands) and when a check finds the grid
/// resized; the screen is read again once the hold ends, output or not. The
/// write itself is refused unless the record still holds the status, hook stamp and hook-driven flag the window
/// read (see [`apply_screen_status`]).
///
/// A main `Stop` on this record is held as its `turn_end`, the status staying
/// `Working`, and the watcher alone resolves it: the first settled frame after
/// the hold that shows no sign of hooks lands `Idle` at once, and a frame
/// showing the agent idle lands it through the usual window. A main hook event
/// or a later `Stop` is the other way out. At [`TURN_END_CEILING`], on a
/// settled frame, a spinner drops it, a dialog drops it and raises
/// `AwaitingInput` unless the status already is, an overlay keeps it, and
/// anything else lands `Idle`.
///
/// `attention_tx` receives one event each time the screen moves the session
/// into `AwaitingInput`. `streams.rules` are the screen rules of the session's
/// agent.
pub fn watch(
    registry: &Arc<SessionRegistry>,
    session_id: String,
    streams: AgentStreams,
    attention_tx: mpsc::UnboundedSender<AttentionEvent>,
) {
    let AgentStreams {
        mut output,
        screen,
        rules,
        chat,
    } = streams;
    let sight = Sight {
        screen,
        rules,
        chat,
    };
    let mut watcher = ScreenWatch::new(registry, session_id, sight, attention_tx);
    tokio::spawn(async move { watcher.run_agent(&mut output).await });
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests;
