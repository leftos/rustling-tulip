//! The build gate: its slots, pools, claims and queue, and the history of its runs.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The host's gate slots as the Gates view shows them
/// ([`crate::DaemonMessage::GateState`]): the daemon's own types, converted from
/// the gate's dashboard state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateState {
    /// The moment the state describes.
    #[serde(default)]
    pub now: Option<DateTime<Utc>>,
    /// The machine's name.
    #[serde(default)]
    pub machine: String,
    /// The machine's logical processor count.
    #[serde(default)]
    pub processors: u32,
    /// The critical request: the gate holding the critical mutex, and the
    /// critical gates waiting for it.
    #[serde(default)]
    pub critical: Option<GateCriticalState>,
    /// The arrival tickets of the live gates waiting for a slot or for the
    /// machine, oldest first.
    #[serde(default)]
    pub queue: Vec<GateQueueTicket>,
    /// The heavy pool, then the light one.
    #[serde(default)]
    pub pools: Vec<GatePool>,
    /// The remote pool, whose slots the gate runs on a build box; `None`
    /// while the gate has no remote configuration and no remote claim.
    #[serde(default)]
    pub remote: Option<GateRemotePool>,
    /// Each builder's own remote pool.
    #[serde(default)]
    pub builders: Vec<GateBuilderPool>,
    /// The live gates running under a parent gate's slot, oldest first.
    #[serde(default)]
    pub covered: Vec<GateCoveredRun>,
}

/// A gate slot pool's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateSlotKind {
    Heavy,
    Light,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// What holds a gate slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateSlotState {
    /// No process has the slot's mutex open.
    Free,
    /// A live gate holds the slot and its claim names it.
    Busy,
    /// The slot's mutex is open but no live claim names its holder.
    Held,
    /// Forward-compat fallback: a state the current build doesn't know, or
    /// none sent.
    #[default]
    #[serde(other)]
    Unknown,
}

/// One local pool of gate slots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatePool {
    pub kind: GateSlotKind,
    /// The slots gates may take: the counts file's value, or `default`.
    #[serde(default)]
    pub count: u32,
    /// The count the processor count gives.
    #[serde(default)]
    pub default: u32,
    /// The counts file's valid value for the kind, or `None`.
    #[serde(default)]
    pub set: Option<u32>,
    /// Why the gate ignores the counts file or its value for the kind.
    #[serde(default)]
    pub problem: Option<String>,
    /// The slots `0..count`, plus any slot past the count that has a claim.
    #[serde(default)]
    pub slots: Vec<GateSlot>,
    /// The gates waiting for a slot of the kind, listed only when no slot
    /// within the count is free or a critical request bars the pool.
    #[serde(default)]
    pub waiting: Vec<GateWaiting>,
}

/// The remote pool: heavy gates the gate routes to a build box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateRemotePool {
    /// The slots gates may take; 0 when the remote configuration is absent
    /// or ignored.
    #[serde(default)]
    pub count: u32,
    /// The ssh destination of the builder the remote configuration names;
    /// `None` when it names none or the daemon could not read it.
    #[serde(default)]
    pub name: Option<String>,
    /// Why the remote configuration was ignored, or that it is absent while
    /// a remote claim exists.
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub slots: Vec<GateSlot>,
    /// The measuring run that has reserved the builder.
    #[serde(default)]
    pub hold: Option<GateBuilderHold>,
    /// The live runs of this machine waiting behind a hold or a drain of the
    /// builder, oldest first. One behind a drain may also hold a slot.
    #[serde(default)]
    pub held_back: Vec<GateHeldBackRun>,
    /// The builder's own slots; `None` while it has not said.
    #[serde(default)]
    pub own_slots: Option<GateBuilderSlots>,
}

/// A measuring run that has reserved a builder, so that no other run starts
/// there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateBuilderHold {
    /// The run's gate's process id.
    #[serde(default)]
    pub pid: u32,
    /// When the run reserved the builder.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// The run's repository.
    #[serde(default)]
    pub repo: Option<String>,
    /// The run's command.
    #[serde(default)]
    pub command: Option<String>,
    /// Whether the builder is the run's own; `false` while it waits for the
    /// runs still going there.
    #[serde(default)]
    pub measuring: bool,
    /// How many other runs the builder still held while the run waits for
    /// them; `None` when not known.
    #[serde(default)]
    pub still_going: Option<u32>,
}

/// A live run waiting behind a builder's hold or drain.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateHeldBackRun {
    /// The run's gate's process id.
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub behind: GateBehind,
    /// When the run began to wait.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// The gated command.
    #[serde(default)]
    pub command_line: Option<String>,
}

/// What a held-back run waits behind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateBehind {
    /// A measuring run that has reserved the builder.
    Hold,
    /// The builder's drain.
    Drain,
    /// Forward-compat fallback: a reason the current build doesn't know, or
    /// none sent.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A builder's own slots across every PC that sends it runs, as its last
/// answer to this machine said.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateBuilderSlots {
    /// The minute of that answer.
    #[serde(default)]
    pub at: Option<DateTime<Utc>>,
    /// How many of the slots are taken.
    #[serde(default)]
    pub taken: u32,
    /// The builder's slot count; `None` when the builder could not say.
    #[serde(default)]
    pub count: Option<u32>,
}

/// One builder's own remote pool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateBuilderPool {
    /// The pool id the pool's slot mutex names carry.
    pub id: String,
    /// The builder's alias; `None` for a pooled claim no builder names.
    #[serde(default)]
    pub name: Option<String>,
    /// The builder's ssh destination; `None` as for `name`.
    #[serde(default)]
    pub host: Option<String>,
    /// The builder's operating system, `windows` or `macos`.
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub count: u32,
    /// Why the gate refuses the remote configuration, or the pool id no
    /// builder names.
    #[serde(default)]
    pub problem: Option<String>,
    /// Whether a pick may send a run to the builder; `false` for one only a
    /// pinned run reaches.
    #[serde(default)]
    pub routed: bool,
    #[serde(default)]
    pub slots: Vec<GateSlot>,
    /// As [`GateRemotePool::hold`].
    #[serde(default)]
    pub hold: Option<GateBuilderHold>,
    /// As [`GateRemotePool::held_back`].
    #[serde(default)]
    pub held_back: Vec<GateHeldBackRun>,
    /// As [`GateRemotePool::own_slots`].
    #[serde(default)]
    pub own_slots: Option<GateBuilderSlots>,
}

/// One gate slot's row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateSlot {
    /// The slot's index in its pool.
    pub index: u32,
    /// The slot's mutex name.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: GateSlotState,
    /// The claim of the live gate holding the slot, when it is busy.
    #[serde(default)]
    pub claim: Option<GateClaim>,
    /// A claim that is not live.
    #[serde(default)]
    pub stale: Option<GateClaim>,
    /// The number of processes under the holding gate, the gate excluded.
    #[serde(default)]
    pub processes: u32,
    /// The last non-blank line of the holding gate's log.
    #[serde(default)]
    pub last_line: Option<String>,
    /// True for a held pool slot while a gate holds or is taking the
    /// critical mutex: the critical gate holds it.
    #[serde(default)]
    pub critical: bool,
    /// For a pool's slot, true when it is past the pool's count and shown
    /// only because it has a claim; `None` for the critical row.
    #[serde(default)]
    pub extra: Option<bool>,
}

/// A slot's claim, as the gate holding it wrote it. Every field is optional,
/// since the claim is another program's file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateClaim {
    /// The holding gate's process id.
    #[serde(default)]
    pub pid: Option<u32>,
    /// When the gate took the slot.
    #[serde(default)]
    pub started: Option<DateTime<Utc>>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// The gated command.
    #[serde(default)]
    pub command: Option<String>,
    /// The gate's log file.
    #[serde(default)]
    pub log: Option<String>,
    /// The gate's ceiling for the command, in seconds.
    #[serde(default)]
    pub timeout_seconds: Option<f64>,
    /// `command` as the gate's journal normalizes it, the key of its
    /// [`GateCommandSummary`] row.
    #[serde(default)]
    pub command_key: Option<String>,
    /// The repo `cwd` belongs to, named as [`GateHistoryRun::repo`] names it.
    #[serde(default)]
    pub repo: Option<String>,
    /// The free text the gate was given as its reason for the run.
    #[serde(default)]
    pub reason: Option<String>,
    /// What the gate's durations store expected of the run.
    #[serde(default)]
    pub expected: Option<GateExpected>,
}

/// A live gate's arrival ticket, kept while it waits for its slot; a
/// critical gate keeps its own to its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateQueueTicket {
    /// The slot the gate asked for: `heavy`, `light` or `critical`; a string
    /// because `critical` is not a [`GateSlotKind`].
    pub kind: String,
    /// True for a critical gate that holds the machine.
    #[serde(default)]
    pub holds: bool,
    /// True for a heavy gate routed to the remote pool and waiting for a
    /// remote slot.
    #[serde(default)]
    pub remote: bool,
    /// The id of the builder's pool the gate queues for.
    #[serde(default)]
    pub pool: Option<String>,
    /// The other remote pools the gate waits for at once, after `pool`: each
    /// a builder's pool id, or `host` for the remote pool.
    #[serde(default)]
    pub also_pools: Vec<String>,
    /// True for a run pinned to one builder.
    #[serde(default)]
    pub pinned: bool,
    /// The gate's process id.
    pub pid: u32,
    /// When the gate arrived.
    #[serde(default)]
    pub arrived: Option<DateTime<Utc>>,
    /// Whole seconds from the arrival to the state's `now`.
    #[serde(default)]
    pub age_seconds: f64,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub command_line: Option<String>,
    /// The free text the gate was given as its reason when it queued.
    #[serde(default)]
    pub reason: Option<String>,
    /// What the gate's durations store expected of the run as it queued.
    #[serde(default)]
    pub expected: Option<GateExpected>,
    /// `command_line` as the gate's journal normalizes it, the key of its
    /// [`GateCommandSummary`] row.
    #[serde(default)]
    pub command_key: Option<String>,
    /// The repo `cwd` belongs to, named as [`GateHistoryRun::repo`] names it.
    #[serde(default)]
    pub repo: Option<String>,
}

/// What a gate's durations store expected of a run as it queued.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateExpected {
    /// The median run time, in seconds.
    #[serde(default)]
    pub p50: Option<f64>,
    /// The 90th percentile run time, in seconds.
    #[serde(default)]
    pub p90: Option<f64>,
    /// The number of runs the figures come from.
    #[serde(default)]
    pub n: Option<u32>,
    /// The durations store's key for the command.
    #[serde(default)]
    pub key: Option<String>,
}

/// A gate waiting for a slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateWaiting {
    /// The waiting gate's process id.
    pub pid: u32,
    /// When it started; `None` when unknown.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub command_line: String,
    /// `command_line` as the gate's journal normalizes it, the key of its
    /// [`GateCommandSummary`] row.
    #[serde(default)]
    pub command_key: Option<String>,
    /// The repo `cwd` belongs to, named as [`GateHistoryRun::repo`] names it.
    #[serde(default)]
    pub repo: Option<String>,
}

/// A live gate a parent gate's slot covers: it takes no slot of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateCoveredRun {
    /// The covered gate's process id.
    pub pid: u32,
    /// The covered gate's process start.
    #[serde(default)]
    pub start: Option<DateTime<Utc>>,
    /// The process id of the parent gate whose slot covers it.
    #[serde(default)]
    pub parent_pid: u32,
    /// The gated command.
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub cwd: String,
    /// When the covered gate wrote its marker.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
}

/// The critical request: who holds the machine and who waits to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateCriticalState {
    /// The critical mutex's row: busy once its gate holds every slot, held
    /// while that gate waits for the slots' holders, free when there is none.
    #[serde(default)]
    pub holder: Option<GateSlot>,
    /// The critical gates that hold no live claim yet.
    #[serde(default)]
    pub waiting: Vec<GateWaiting>,
}

/// How a gate run stands ([`GateHistoryRun::state`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateRunState {
    /// Released with status 0.
    Ok,
    /// Released with a non-zero status, or failed before its command ran.
    Failed,
    /// Queued, then ended without a slot.
    Abandoned,
    /// Not ended, and its gate is still running.
    Running,
    /// Not ended, and its gate is gone.
    Unrecorded,
    /// Ran on its parent gate's slot, under the parent's run, which owns its
    /// time.
    Parent,
    /// Ran under a parent gate whose held slot covers its kind, taking no
    /// slot; the parent's run owns its time.
    Covered,
    /// Forward-compat fallback: a state the current build doesn't know, or
    /// none sent.
    #[default]
    #[serde(other)]
    Unknown,
}

/// One gate run from the gate's journal ([`crate::DaemonMessage::GateHistory`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateHistoryRun {
    /// The gated command, normalised.
    #[serde(default)]
    pub command: String,
    /// The folder the gate ran in.
    #[serde(default)]
    pub cwd: Option<String>,
    /// The repository the run's folder belongs to.
    #[serde(default)]
    pub repo: Option<String>,
    /// The gate's slot request: `heavy`, `light`, `critical` or `none`; a
    /// string because `critical` and `none` are not a [`GateSlotKind`].
    pub kind: String,
    /// The index of the first slot the run took; `None` when it took none.
    #[serde(default)]
    pub slot: Option<u32>,
    /// True for a run routed to the remote pool.
    #[serde(default)]
    pub remote: bool,
    /// The build box a remote run waits for or runs on.
    #[serde(default)]
    pub host: Option<String>,
    /// Why a remote run was sent back to the local queue, such as `full` or
    /// `unreachable`; `None` when it was not.
    #[serde(default)]
    pub fallback: Option<String>,
    /// The free text the run was given as its reason.
    #[serde(default)]
    pub reason: Option<String>,
    /// The run's own gate's process id; with `process_start` the run's key.
    pub pid: u32,
    /// The run's own gate's process start.
    #[serde(default)]
    pub process_start: Option<DateTime<Utc>>,
    /// The gate whose slot a `parent` or `covered` run ran on.
    #[serde(default)]
    pub parent_pid: Option<u32>,
    #[serde(default)]
    pub state: GateRunState,
    /// True while the run's own gate is live, whatever its state.
    #[serde(default)]
    pub running: bool,
    /// When the gate queued.
    #[serde(default)]
    pub queued: Option<DateTime<Utc>>,
    /// When the gate took its slot.
    #[serde(default)]
    pub started: Option<DateTime<Utc>>,
    /// How long the gate waited for its slot.
    #[serde(default)]
    pub waited_seconds: Option<f64>,
    /// How long the gate held its slot; for a `parent` or `covered` run, how
    /// long its parent's run held its slot. The status, verdict, wall and
    /// adjusted seconds follow the same rule.
    #[serde(default)]
    pub held_seconds: Option<f64>,
    /// The gate's exit status.
    #[serde(default)]
    pub status: Option<i64>,
    /// How the command ended, as the gate's release wrote it.
    #[serde(default)]
    pub verdict: Option<String>,
    /// The command's wall time.
    #[serde(default)]
    pub wall_seconds: Option<f64>,
    /// The command's load-adjusted seconds.
    #[serde(default)]
    pub adjusted_seconds: Option<f64>,
    /// The slots and journal mutex the run took from a gate that died
    /// holding them.
    #[serde(default)]
    pub abandoned: Vec<String>,
    /// The remote slot the run held before a fallback sent it back.
    #[serde(default)]
    pub remote_take: Option<GateRemoteTake>,
    /// Whether the run was routed to a builder with a cold work folder.
    #[serde(default)]
    pub cold: Option<bool>,
    /// The critical request's gate whose barrier sent this light run to a
    /// builder.
    #[serde(default)]
    pub critical_pid: Option<u32>,
    /// Why the run was kept on this machine rather than sent to a builder, in
    /// the gate's words; `None` for a remote run.
    #[serde(default)]
    pub not_routed: Option<String>,
    /// Each attempt on a builder that sent the run back, in order.
    #[serde(default)]
    pub fell_back: Vec<GateFellBack>,
    /// The run's log, a path on the daemon's host, as the gate's journal
    /// holds it; `None` for a run lent or covered before it queued, and from
    /// a daemon that does not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// Whether a later run has overwritten this run's log.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log_overwritten: bool,
}

/// One attempt on a builder that sent a run back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GateFellBack {
    /// Why the attempt sent the run back, as [`GateHistoryRun::fallback`].
    #[serde(default)]
    pub reason: String,
    /// The builder the attempt was on; `None` when the gate did not say.
    #[serde(default)]
    pub host: Option<String>,
}

/// The remote slot a routed run held before it fell back to run locally.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateRemoteTake {
    /// When the run took the remote slot.
    #[serde(default)]
    pub started: Option<DateTime<Utc>>,
    /// How long the run waited for the remote slot.
    #[serde(default)]
    pub waited_seconds: Option<f64>,
    /// When the run fell back.
    #[serde(default)]
    pub fell_back_at: Option<DateTime<Utc>>,
}

/// How long the passed runs of one command in one repository held their
/// slot over the last seven days, the remote runs apart from the local ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateCommandSummary {
    /// The command, normalised.
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub repo: Option<String>,
    /// True for the runs that held a remote slot.
    #[serde(default)]
    pub remote: bool,
    /// The runs counted.
    #[serde(default)]
    pub count: u32,
    /// The median held time, by nearest rank.
    #[serde(default)]
    pub p50_seconds: f64,
    /// The 90th percentile held time, by nearest rank.
    #[serde(default)]
    pub p90_seconds: f64,
    /// The longest held time.
    #[serde(default)]
    pub max_seconds: f64,
}

/// The program extensions a row drops from a program's name, and that an
/// unquoted program path with spaces in it may end in; lower-case.
const PROGRAM_EXTENSIONS: [&str; 4] = [".exe", ".cmd", ".bat", ".com"];

/// `text` without its program extension, in any case, when it ends in one;
/// `None` when it ends in none.
fn without_program_extension(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    PROGRAM_EXTENSIONS
        .iter()
        .find(|ext| lower.ends_with(*ext))
        .and_then(|ext| text.get(..text.len() - ext.len()))
}

/// Whether `text` ends in a program extension, in any case.
fn has_program_extension(text: &str) -> bool {
    without_program_extension(text).is_some()
}

/// Splits `command` into its program and the rest. A quoted program runs
/// to its closing quote; an unquoted one runs to the first space, unless
/// the first word is a path and a longer prefix that ends at a space ends
/// in a program extension with a path separator after its first space
/// (`C:\Program Files\...\pwsh.exe`).
fn split_program(command: &str) -> (&str, &str) {
    if let Some(quoted) = command.strip_prefix('"') {
        return match quoted.find('"') {
            Some(end) => (&quoted[..end], &quoted[end + 1..]),
            None => (quoted, ""),
        };
    }
    let mut ends = command
        .char_indices()
        .filter(|(_, c)| c.is_whitespace())
        .map(|(at, _)| at)
        .chain(std::iter::once(command.len()));
    let first = ends.next().unwrap_or(command.len());
    if command[..first].contains(['\\', '/']) {
        // A prefix past the first word counts only when a separator follows
        // its first space, so the space sits inside the path rather than
        // before an argument.
        let program = std::iter::once(first).chain(ends).find(|&end| {
            let inside_path = end == first || command[first..end].contains(['\\', '/']);
            inside_path && has_program_extension(&command[..end])
        });
        if let Some(end) = program {
            return (&command[..end], &command[end..]);
        }
    }
    (&command[..first], &command[first..])
}

/// A command as a row shows it: the program's file name with no folder and
/// no program extension (`.exe`, `.cmd`, `.bat`, `.com`; any other dot
/// stays), then a space and the rest unchanged; a quoted program loses
/// its quotes, and an empty command stays empty.
#[must_use]
pub fn short_command(command: &str) -> String {
    let (program, rest) = split_program(command.trim_start());
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    let name = without_program_extension(name).unwrap_or(name);
    let rest = rest.trim_start();
    if rest.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {rest}")
    }
}

#[cfg(test)]
mod tests {
    use super::short_command;

    #[test]
    fn short_command_drops_the_programs_folder_and_extension() {
        assert_eq!(
            short_command(r"C:\Program Files\PowerShell\7\pwsh.exe -NoProfile -File x.ps1"),
            "pwsh -NoProfile -File x.ps1"
        );
        assert_eq!(
            short_command(r#""C:\Program Files\Git\bin\git.exe" status --short"#),
            "git status --short",
            "a quoted first word loses its quotes"
        );
        assert_eq!(short_command("cargo nextest run"), "cargo nextest run");
        assert_eq!(short_command(r"C:\tools\gate.exe"), "gate", "one word");
        assert_eq!(short_command("cargo"), "cargo");
        assert_eq!(short_command(""), "");
    }

    #[test]
    fn short_command_keeps_a_path_programs_arguments_out_of_it() {
        assert_eq!(
            short_command(r"C:\Program Files\PowerShell\7\pwsh.exe -NoProfile"),
            "pwsh -NoProfile",
            "the space sits inside the path"
        );
        assert_eq!(
            short_command("/usr/bin/cargo run tool.exe --x"),
            "cargo run tool.exe --x",
            "an argument ending in .exe is no part of the program"
        );
        assert_eq!(
            short_command(r"C:\tools\cargo run x.exe"),
            "cargo run x.exe"
        );
    }

    #[test]
    fn short_command_strips_only_a_program_extension() {
        assert_eq!(short_command("python3.11 -c x"), "python3.11 -c x");
        assert_eq!(short_command(r"C:\Tools\PWSH.EXE"), "PWSH", "any case");
        assert_eq!(short_command("node.js-runner"), "node.js-runner");
    }
}
