//! The agent plugin seam.
//!
//! Each agent CLI the daemon knows how to spawn is an [`Agent`]: it describes
//! itself and its option schema with an [`AgentDescriptor`], builds the CLI's
//! argv from its typed options and a [`SpawnContext`], names the CLI's
//! executable, plans the hook files and argv its interactive spawns carry, and
//! turns the CLI's headless output into [`HeadlessEvent`]s the daemon applies
//! to the session.
//!
//! The registry holds every agent as the object-safe [`AgentPlugin`], which
//! this crate implements for every [`Agent`]: each call takes the spawn's
//! [`OptionValues`] and decodes them into the agent's typed options.
//! [`validate`] checks a set of values against an agent's schema, and
//! [`workspace_prelude`] is the workspace note a plugin hands its CLI for a
//! multi-member session.

pub mod accounts;
pub mod activity;
#[cfg(feature = "test-support")]
pub mod conformance;
pub mod dialogs;
pub mod hook_vocabulary;
pub mod screen_rules;
#[cfg(any(test, feature = "test-support"))]
pub mod test_agent;

pub use accounts::{
    AccountKindRow, AccountRef, AccountRow, AccountsConfig, AccountsError, AccountsFailure,
    AccountsFailureKind, AccountsService, AccountsSnapshot, AutoState, AutoSwitchRules,
    ExtraUsageRow, FleetRow, FleetWindowRow, LoginCapture, LoginCaptureOutcome, LoginCommand,
    ModelLimitRow, PollReport, PollScope, SwitchReport, UsageRow, UsageStatus, UsageWindowRow,
};
pub use activity::{
    ActivityReader, ActivitySnapshot, ActivitySource, BackgroundTask, ContextReading, EndedTask,
    MINUTE_COLUMNS, OpenCall, SubagentNode,
};
pub use dialogs::{
    ActivityRow, AnswerRecipe, AnswerRefusal, CompactionRow, DraftReading, Key, KeyHolder,
    QueueReading, QueuedItem, RecipeStep, ScreenExpect, ScreenWork, ViewGoal, ViewReading,
    ViewRefusal, ViewStep,
};
pub use screen_rules::{
    LineMatcher, ReadySignal, RuleError, ScreenRegion, ScreenRule, ScreenRules, ScreenVerdict,
};

use chrono::{DateTime, Utc};
use protocol::{AgentDescriptor, FieldKind, OptionField, OptionValue, OptionValues, SessionChip};
use protocol::{ChatAnswerKind, ChatEntry, ChatPrompt, ChatScreen};
use protocol::{PendingInput, SessionMember, SessionStatus};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::any::Any;
use std::fmt;
use std::path::{Path, PathBuf};
use tracing::error;

/// Env var an agent whose hooks the daemon injected carries, set to `1` by the
/// plugin's own injected settings so it reaches the agent and every process
/// it starts (its hooks and any nested agent) but never the shell hosting it;
/// a user-layer hook shim that sees it does nothing, so no event is posted twice.
pub const HOOKS_INJECTED_ENV: &str = "RUSTLING_TULIP_HOOKS_INJECTED";

/// The rule set of a plugin that reads no screen: every reading is no match,
/// so its sessions are read by their hooks alone.
static EMPTY_SCREEN_RULES: ScreenRules = ScreenRules { rules: Vec::new() };

/// Cross-agent spawn context bundled together so trait signatures stay
/// readable. Fields are borrowed from the daemon's in-flight spawn so the
/// caller doesn't have to clone anything to call a plugin method.
pub struct SpawnContext<'a> {
    /// `true` when the spawn has a prompt injector attached, in which case
    /// the plugin must NOT emit the initial prompt as a CLI arg — the
    /// injector delivers it through the PTY post-spawn instead. Ignored by
    /// headless paths.
    pub has_prompt_injector: bool,
    /// Conversation id the plugin passes its CLI on an interactive spawn
    /// (Claude's `--session-id`). Ignored by headless paths.
    pub conversation_id: Option<&'a str>,
    /// Conversation the CLI resumes (Claude's `--resume`), in place of the
    /// conversation id and any initial prompt.
    pub resume_conversation: Option<&'a str>,
    /// Directories a standalone target carries as extra folders. The plugin
    /// adds them after the extra members' worktrees; headless spawns ignore
    /// them.
    pub add_dirs: &'a [String],
    /// The argv the plugin's hooks add on an interactive spawn, fresh or
    /// resumed: [`Agent::hook_plan`]'s args with each `{file:<name>}` replaced
    /// by the path the daemon wrote for it. Empty for a spawn whose hook
    /// files could not be written, which stays on the terminal heuristic.
    /// Headless spawns never carry it.
    pub hook_args: &'a [String],
}

/// What a plugin builds its hook command from: the cached `rt-tracer.exe`
/// whose `hook` shim the hooks run, the session they report for, and the
/// daemon's config dir, where the shim reads the daemon's port and auth token.
pub struct HookShim<'a> {
    /// The cached tracer the session's spawn runs, so the hook command and the
    /// supervisor cannot disagree about which copy runs the shim.
    pub tracer_exe: &'a Path,
    /// The session the hooks report for.
    pub session_id: &'a str,
    /// The daemon's config dir.
    pub config_dir: &'a Path,
    /// The version the agent's CLI reported for this spawn's program, when the
    /// app learned one ([`Agent::version_probe`]); `None` when it is unknown.
    pub agent_version: Option<&'a str>,
}

/// How far an agent's user settings file holds the hooks the daemon installs
/// there, read from the file itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserHooksState {
    /// No event holds an entry of ours.
    Off,
    /// Every event holds our entry, running the current shim.
    On,
    /// Some events hold an entry of ours, some none.
    Partial,
    /// Every event holds an entry of ours, and some run another shim path.
    Stale,
}

/// One file of a [`HookPlan`], written into the session's own
/// `sessions/<id>/` directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookFile {
    /// The file's name inside the session directory: a plain `.json` file
    /// name, never a path.
    pub name: String,
    /// What the file holds.
    pub contents: String,
}

/// What a plugin's hooks need: the files the daemon writes into the session's
/// own directory, and the argv it appends to the spawn with each
/// `{file:<name>}` replaced by the written file's path. An empty plan means
/// the agent gets no hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookPlan {
    /// The files to write, in order.
    pub files: Vec<HookFile>,
    /// The argv to append, each `{file:<name>}` a placeholder for one of
    /// [`Self::files`].
    pub args: Vec<String>,
}

/// How a hook event changes a session's pending input.
#[derive(Debug, Clone, PartialEq)]
pub enum PendingUpdate {
    /// Drop what is pending.
    Clear,
    /// Replace what is pending.
    Set(PendingInput),
    /// Keep what is pending; when nothing is pending, use this.
    KeepOr(PendingInput),
    /// Change nothing.
    Keep,
}

/// What one hook event says about its session, as [`Agent::map_hook_event`]
/// reads it. The daemon orders it against the session's other events and
/// applies it to the record.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent fact one event reports, not states of one machine"
)]
pub struct HookReport {
    /// The status the event implies, or `None` when it says nothing about
    /// the status.
    pub status: Option<SessionStatus>,
    /// How the event changes what the session is waiting for.
    pub pending: PendingUpdate,
    /// The tool a `PostToolUse` or `PostToolUseFailure` just finished, named by
    /// its `tool_name`; `None` for every other event and for one that names no
    /// tool.
    pub finished_tool: Option<String>,
    /// The conversation the session moved to (a new conversation's start, or
    /// a resumed one's own id).
    pub conversation_id: Option<String>,
    /// The assistant message the turn ended with, untrimmed and uncapped.
    pub last_message: Option<String>,
    /// The recent-actions line a failed turn leaves.
    pub failure: Option<String>,
    /// The spawn's permission mode and the one the agent reported, when they
    /// differ.
    pub permission_mismatch: Option<(String, String)>,
    /// The agent ended (a `/clear` ends only its conversation).
    pub agent_ended: bool,
    /// The agent started a new run.
    pub agent_started: bool,
    /// A subagent fired the event, not the main agent.
    pub subagent: bool,
    /// The subagent that fired the event, by its payload's non-empty
    /// `agent_id`; `None` for the main agent's event and for a payload that
    /// names no agent.
    pub agent_id: Option<String>,
    /// A subagent ended (`SubagentStop`); [`Self::agent_id`] names it when
    /// the payload does.
    pub subagent_stopped: bool,
    /// Whether work runs on beside an idle turn, when the main agent's turn
    /// end says so: the payload's own rule (any running background task or
    /// any one-shot cron), so true even for an element [`Self::stop_work`]
    /// drops as one it cannot describe.
    pub background: Option<bool>,
    /// The work the main agent's turn end reports still running beside the
    /// idle turn, `Some` exactly when [`Self::background`] is `Some`. The
    /// lists ride along so the daemon can keep them on its record, stamping
    /// and timing each one; an agent that reports none sends an empty one.
    pub stop_work: Option<hook_vocabulary::StopWork>,
    /// An idle the agent reports while it may still be waiting on a prompt,
    /// which leaves a pending prompt alone.
    pub weak_idle: bool,
    /// The event is the agent's CLI delivering its own background result as a
    /// prompt, not input from the owner: a non-empty `source` on the prompt,
    /// or a prompt opening with a delivered task notice or poll event. It
    /// never ends a waiting prompt.
    pub delivered: bool,
    /// The prompt an owner-typed `UserPromptSubmit` begins, by its non-empty
    /// prompt id; `None` for a delivered result's submit, for a submit that
    /// names no prompt and for every other event. The daemon keeps the live
    /// lines of the turn it names.
    pub turn_prompt: Option<String>,
    /// The conversation the turn [`Self::turn_prompt`] begins is in: the
    /// submit's own `session_id`, when it names one; `None` whenever
    /// `turn_prompt` is.
    pub turn_conversation: Option<String>,
    /// The event is a `SessionStart` that goes on in the same conversation
    /// (a compaction's), whose prompt ids survive it; false for every other
    /// event, whatever [`Self::agent_started`] says.
    pub conversation_kept: bool,
    /// A conversation the agent's own background host runs under this
    /// session, with the session's injected hooks: it can outlive the
    /// session's process, so the daemon stops it with the session.
    pub background_copy: Option<String>,
}

impl HookReport {
    /// The report of an event that says one thing: the agent's background
    /// host runs conversation `id` under this session.
    #[must_use]
    pub fn background_copy_only(id: String) -> Self {
        Self {
            status: None,
            pending: PendingUpdate::Keep,
            finished_tool: None,
            conversation_id: None,
            last_message: None,
            failure: None,
            permission_mismatch: None,
            agent_ended: false,
            agent_started: false,
            subagent: false,
            agent_id: None,
            subagent_stopped: false,
            background: None,
            stop_work: None,
            weak_idle: false,
            delivered: false,
            turn_prompt: None,
            turn_conversation: None,
            conversation_kept: false,
            background_copy: Some(id),
        }
    }

    /// Whether the report says nothing beyond its background copy, as
    /// [`Self::background_copy_only`] builds it.
    #[must_use]
    pub fn is_background_copy_only(&self) -> bool {
        self.background_copy
            .clone()
            .is_some_and(|id| *self == Self::background_copy_only(id))
    }

    /// Whether the event leaves a waiting prompt alone: a subagent's event, a weak idle, or a delivered result.
    #[must_use]
    pub fn spares_pending(&self) -> bool {
        self.subagent || self.weak_idle || self.delivered
    }
}

/// A piece of the answer the agent is writing, as one of its hook events
/// reports it while the answer is still on screen, before its transcript
/// holds it. It says nothing about the session's status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveLine {
    /// The text, as the agent displayed it.
    pub text: String,
    /// Where the text sits in its message: pieces can arrive out of order,
    /// and this places them.
    pub index: u64,
    /// The key that groups the pieces of one message, when the event names
    /// one.
    pub message_key: Option<String>,
    /// The key of the prompt whose turn wrote the message, when the event
    /// names one; the agent's transcript stamps the prompt's own record with
    /// it.
    pub prompt_key: Option<String>,
}

/// A model switch the agent's own command reported: the new model's label as
/// the agent printed it, and the effort when the switch named one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSwitch {
    /// The new model's label, as the agent printed it; the model's id comes
    /// only with the next reply.
    pub label: String,
    /// The effort the switch named, when it named one.
    pub effort: Option<String>,
}

/// A change to the queue of messages the user has waiting for the agent, as a
/// transcript line records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueChange {
    /// The user queued this message, its text as the chat shows it.
    Added(String),
    /// This message left the queue.
    Removed(String),
    /// The user pulled messages back out of the queue to edit them.
    Pulled,
}

/// What the chat needs of one transcript line beyond its entries: which
/// prompt's turn it belongs to, and which background tasks it reports ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about one line, not a state machine"
)]
pub struct TranscriptLineFacts {
    /// The id the agent stamps on the line's prompt, the same key a
    /// [`LiveLine::prompt_key`] carries.
    pub prompt_id: Option<String>,
    /// Whether the line is a prompt sent to the agent, which starts a turn.
    pub is_user_prompt: bool,
    /// Whether the line is the agent's notice that the user interrupted a
    /// turn: it ends the turn's live answers like a prompt does, but starts
    /// no turn.
    pub is_interrupt: bool,
    /// The line's own time, from the transcript record.
    pub timestamp: Option<DateTime<Utc>>,
    /// The ids of the background tasks the line reports ended, the same ids
    /// a turn end's task list carries.
    pub ended_tasks: Vec<String>,
    /// The model the session's main agent answered with on this line: set
    /// only for the main thread's own reply, never a subagent's or one the
    /// agent wrote itself.
    pub model: Option<String>,
    /// The effort the session's main agent answered with on this line: set
    /// only on the main thread's own reply, as `model` is.
    pub effort: Option<String>,
    /// A model switch this line records, from the agent's own command output
    /// on the main thread; the model's id comes only with the next reply.
    pub model_switch: Option<ModelSwitch>,
    /// Whether the line is the agent's own record that the conversation was
    /// rewound (a Restore) to an earlier point, which drops the turns after
    /// that point: the chat mirror then goes back to the restored turn.
    pub rewound: bool,
    /// Whether the line is the agent's own record that a compaction of the
    /// conversation ended: done, canceled or failed.
    pub ends_compaction: bool,
    /// Whether the line carries an answer the agent never sent as live lines:
    /// it takes the place of no [`LiveLine`] message, so it must not be
    /// counted among the turn's streamed answers.
    pub unstreamed_answer: bool,
    /// The id of the transcript record the line is, when the agent writes
    /// one on the main thread's records: none for a subagent's record or a
    /// line with no id.
    pub uuid: Option<String>,
    /// The id of the record this one follows in the conversation: after a
    /// rewind, the re-sent prompt follows the record the dropped turns hung
    /// from. None where `uuid` is none, or for the conversation's first
    /// record.
    pub parent_uuid: Option<String>,
    /// The change to the user's queued messages the line records: none for a
    /// queued item that is not the user's own message.
    pub queue: Option<QueueChange>,
    /// The card of a call the line says has started, before the record that
    /// carries the call: the same card that record gives, under the same id.
    pub started_call: Option<Box<ChatEntry>>,
}

/// One change a plugin read from a line of its CLI's headless output, for the
/// daemon to apply to the session's record in order.
#[derive(Debug, Clone, PartialEq)]
pub enum HeadlessEvent {
    /// The session's new status.
    Status(SessionStatus),
    /// A line for the session's recent-actions list.
    RecentAction(String),
    /// Usage figures; each `Some` replaces the session's current figure and
    /// each `None` leaves it as it is.
    Metrics {
        cost_usd: Option<f64>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
    },
    /// The CLI's own conversation id, read from its first line.
    SessionId(String),
}

/// How an interactive spawn's conversation id is decided, as the plugin plans
/// it.
#[derive(Debug, Clone, Default)]
pub enum ConversationPlan {
    /// The plugin chose the id the CLI starts its conversation under.
    Minted(String),
    /// The CLI continues this existing conversation.
    Resumed(String),
    /// The app runs the agent's program with `args` before the spawn and
    /// reads the new conversation's id from its output with `parse`.
    PreCreate {
        args: Vec<String>,
        parse: fn(&str) -> Option<String>,
    },
    /// The app looks the conversation up with
    /// [`Agent::find_conversations`] once the CLI runs.
    DiscoverAfterLaunch,
    /// The spawn records no conversation.
    #[default]
    None,
}

/// How the app learns the version of an agent's CLI: the arguments that make
/// the agent's program print its version and exit, and the parser that reads
/// the version from its stdout so far, `None` until the version is whole.
#[derive(Debug, Clone)]
pub struct VersionProbe {
    /// The arguments, after the program's own leading ones.
    pub args: Vec<String>,
    /// The version in the output read so far, once it is whole.
    pub parse: fn(&str) -> Option<String>,
}

/// What [`Agent::find_conversations`] is asked: the conversations recorded
/// for `folder`, either the one `known_id` names or those active inside
/// `window`.
pub struct ConversationQuery<'a> {
    /// The folder the session ran in.
    pub folder: &'a Path,
    /// The span, both ends included, a conversation must have been active in.
    pub window: Option<(DateTime<Utc>, DateTime<Utc>)>,
    /// The conversation the session recorded, when it recorded one.
    pub known_id: Option<&'a str>,
    /// The session's environment rows, so a plugin honours a session's own
    /// home variable.
    pub rows: &'a ResolvedRows,
}

/// One conversation an agent recorded for a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundConversation {
    /// The conversation id, as the CLI resumes it.
    pub id: String,
    /// When the conversation was last written.
    pub last_active: DateTime<Utc>,
    /// The conversation's title, tidied for display, when it has one.
    pub title: Option<String>,
}

/// One agent process the agent's own records list as running, background
/// copy or not, with the conversation it holds and, when recorded, when it
/// was created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProcess {
    /// The process id.
    pub pid: u32,
    /// The conversation the process holds; for a background copy, the id its
    /// stop names.
    pub conversation_id: String,
    /// Whether the process is a background copy.
    pub background: bool,
    /// The creation stamp the records give, as the platform's process API
    /// reports it (the creation `FILETIME` read as one number on Windows);
    /// `None` when none is recorded.
    pub started: Option<u64>,
}

/// One agent process the agent's own records say is running, with the
/// conversation it holds and the folder it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningConversation {
    /// The agent process's id.
    pub pid: u32,
    /// The conversation id, as the CLI resumes it.
    pub id: String,
    /// The folder the agent runs in, which its transcripts are filed under.
    pub folder: PathBuf,
}

/// Whether `id` is a plain conversation id: non-empty ASCII letters, digits,
/// `-` and `_` only, so it can become a file-name stem or a CLI argument
/// without naming a path.
#[must_use]
pub fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// An environment value whose text is never printed: no `Display`, no
/// `Serialize`, and a `Debug` that shows `Secret(<redacted>)`.
pub struct Secret(String);

impl Secret {
    /// Wrap a value so it redacts its text wherever it is printed.
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The value's text, for the one place that needs it: the environment a
    /// child process is spawned with.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Where a resolved value came from, so a log line can say so without the
/// value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The daemon's own process environment.
    Process,
    /// The user's persistent environment (`HKCU\Environment` on Windows).
    UserScope,
    /// The machine's environment (`HKLM\...\Session Manager\Environment` on
    /// Windows).
    SystemScope,
}

/// The app's lookup of a named variable the way the user set it, read at
/// each spawn and never stored. Any `Fn(&str) -> Option<(Secret, Origin)>`
/// is one.
pub trait KeyLookup {
    /// `name`'s value and where it came from, or `None` when it is unset.
    fn key(&self, name: &str) -> Option<(Secret, Origin)>;
}

impl<F: Fn(&str) -> Option<(Secret, Origin)>> KeyLookup for F {
    fn key(&self, name: &str) -> Option<(Secret, Origin)> {
        self(name)
    }
}

/// A spawn's environment rows after the app resolved their `${env:}` and
/// `${secret:}` references: values included, never stored. Names match
/// case-insensitively, as Windows environment names do.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ResolvedRows(Vec<(String, String)>);

impl ResolvedRows {
    /// The rows, in the order the spawn sent them.
    #[must_use]
    pub fn new(rows: Vec<(String, String)>) -> Self {
        Self(rows)
    }

    /// Every row as `(name, value)`, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// The value of the last row named `name`: the one the child gets when
    /// the spawn sends a name twice.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Whether a row names `name`.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}

/// Shows the row names only: the values hold resolved secrets.
impl fmt::Debug for ResolvedRows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(k, _)| k))
            .finish()
    }
}

/// What a plugin checks about a spawn request before anything is sealed,
/// written or checked out.
pub struct SpawnCheck<'a> {
    /// The session's mode.
    pub mode: protocol::SessionMode,
    /// The request's environment rows as sent, references unresolved; only
    /// their names may be read.
    pub rows: &'a [(String, String)],
    /// The app's lookup, for a key whose presence the plugin requires.
    pub keys: &'a dyn KeyLookup,
}

/// A plugin refused a spawn: the modal the user sees, naming variables and
/// never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub title: String,
    pub detail: String,
    pub hint: Option<String>,
}

/// The plugin's part of a spawn's environment: `set` goes on top of the
/// app's keep-list and the resolved rows, and every name in `remove` is
/// taken away from the child.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct EnvPlan {
    /// Variables the child gets, in order, each name once.
    pub set: Vec<(String, String)>,
    /// Variables the child must not get, even when the daemon has them.
    pub remove: Vec<String>,
}

/// Shows the variable names only: `set` holds resolved secrets and keys.
impl fmt::Debug for EnvPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let set_keys: Vec<&str> = self.set.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("EnvPlan")
            .field("set_keys", &set_keys)
            .field("remove", &self.remove)
            .finish()
    }
}

/// What [`Agent::summarizer`] is asked: the JSON Schema the reply must follow
/// and a reader of the daemon's environment.
#[derive(Clone, Copy)]
pub struct SummarizerRequest<'a> {
    /// The JSON Schema of the reply object, as JSON text.
    pub schema: &'a str,
    /// The daemon's value of an environment variable, `None` when unset.
    pub read_env: &'a dyn Fn(&str) -> Option<String>,
}

/// Shows the schema only: the reader answers secrets.
impl fmt::Debug for SummarizerRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SummarizerRequest")
            .field("schema", &self.schema)
            .finish_non_exhaustive()
    }
}

/// A summarizer call through an agent's CLI: the daemon runs the agent's own
/// program with `args`, the prompt on stdin and `env` as its whole
/// environment, in an empty folder, and reads its stdout with
/// `parse_output`.
#[derive(Clone)]
pub struct SummarizerSpec {
    /// The arguments after the program.
    pub args: Vec<String>,
    /// The child's whole environment, each name once.
    pub env: Vec<(String, String)>,
    /// The provider picker's name for this summarizer.
    pub label: String,
    /// The provider picker's line on where summaries go.
    pub privacy: String,
    /// The reply's text and cost from the program's stdout, or why the call
    /// failed.
    pub parse_output: fn(&str) -> Result<SummaryOutput, String>,
}

/// Shows the variable names only: `env` holds credentials.
impl fmt::Debug for SummarizerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let env_keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("SummarizerSpec")
            .field("args", &self.args)
            .field("env_keys", &env_keys)
            .field("label", &self.label)
            .field("privacy", &self.privacy)
            .finish_non_exhaustive()
    }
}

/// What a summarizer call answered: the reply's text, which the daemon reads
/// the summary from, and what the call cost.
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryOutput {
    /// The reply object as text, possibly fenced or after prose.
    pub text: String,
    /// US dollars; 0 when the program reported none.
    pub cost_usd: f64,
}

/// What [`Agent::recovery_options`] is asked: the options a session recorded
/// when it ran, if the app has them.
#[derive(Debug, Clone, Copy)]
pub struct RecoveredRun<'a> {
    /// The options the session ran with, as the app recorded them; `None`
    /// when it recorded none.
    pub recorded: Option<&'a OptionValues>,
}

impl RecoveredRun<'_> {
    /// The recorded options as `O`, or `None` when none were recorded. The
    /// [`AgentPlugin`] adapter refuses recorded options that do not decode
    /// before an agent sees them, so a typed agent reads a decode failure
    /// as none.
    #[must_use]
    pub fn recorded_as<O: DeserializeOwned>(&self) -> Option<O> {
        let values = self.recorded?;
        serde_json::to_value(values)
            .and_then(serde_json::from_value)
            .ok()
    }
}

/// One run a tracer log describes, as [`Agent::import_tracer_run`] reads it:
/// the program the tracer started, its arguments and its working folder.
#[derive(Debug, Clone, Copy)]
pub struct TracerRun<'a> {
    /// The program, as the log names it (a bare name or a path).
    pub program: &'a str,
    /// Its arguments, in order.
    pub args: &'a [String],
    /// The folder it ran in.
    pub cwd: &'a str,
}

/// A run an agent recognised as its own in a tracer log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedRun<O> {
    /// The program name the imported session is listed under.
    pub program_name: String,
    /// The folders the run had on top of its working folder.
    pub extra_dirs: Vec<String>,
    /// The options the run's arguments show.
    pub options: O,
}

/// A plugin's stand-in for its CLI, which the live test tier runs in place
/// of the real program.
#[cfg(feature = "test-support")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeCli {
    /// The platform's shim that starts the fake, relative to the workspace
    /// root, which the harness joins onto the checkout it runs from: the file
    /// [`Agent::program_env_var`] is pointed at.
    pub shim_in_repo: PathBuf,
    /// A variable the harness points at a fresh, empty home folder per test,
    /// so the agent never reads or writes the user's own.
    pub home_env: Option<&'static str>,
    /// A program name the harness shadows on `PATH` with a stub, so a shell
    /// the daemon starts never runs the user's real CLI.
    pub path_stub: Option<&'static str>,
}

/// What a catalog entry is invoked as in the chat's `/` catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogKind {
    /// A command the agent runs.
    Command,
    /// A skill the agent loads.
    Skill,
}

/// Where a catalog entry was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogSource {
    /// A command the agent ships itself.
    BuiltIn,
    /// A command or skill the user saved under the agent's own home.
    User,
    /// A command or skill the session's own folders carry.
    Project,
}

/// One entry of a session's command and skill catalog, which the chat's `/`
/// composer lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    /// The name the entry is invoked by.
    pub name: String,
    /// Whether the entry is a command or a skill.
    pub kind: CatalogKind,
    /// The one-line description shown beside the name, when the entry has one.
    pub description: Option<String>,
    /// Where the entry was read from.
    pub source: CatalogSource,
    /// Whether invoking the entry opens an overlay or dialog in the terminal
    /// that the chat cannot answer, so the chat must send the user there.
    pub opens_terminal: bool,
}

/// The folders a session's catalog is read from: the session's worktree
/// roots (or its working folder when it has none) and the daemon user's home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogContext<'a> {
    /// The session's worktree roots, or its working folder when it has none.
    pub roots: &'a [PathBuf],
    /// The daemon user's home folder, when it is known.
    pub home: Option<&'a Path>,
}

/// Implemented once per supported CLI, over the agent's own typed options.
/// The daemon never calls it directly: it reaches every agent through the
/// [`AgentPlugin`] this crate implements for it, so the daemon doesn't need
/// to know which agent it is talking to.
pub trait Agent: Send + Sync + 'static {
    /// The agent's options, decoded from the spawn's [`OptionValues`]. Its
    /// serialized form must match the descriptor's fields: each field's id is
    /// a key, and every value the schema accepts must decode (the
    /// `conformance` check under the `test-support` feature proves it).
    type Options: DeserializeOwned + Serialize + Default;

    /// What the agent keeps between the lines of one chat's transcript,
    /// handed to each [`Agent::chat_entries`] call; `()` for an agent that
    /// reads each line alone. A chat makes a fresh one when it starts and
    /// whenever its transcript starts over.
    type ChatContext: Default + Send + 'static;

    /// The agent's id, names, look, capabilities and option schema.
    fn descriptor(&self) -> &AgentDescriptor;

    /// Environment-variable name that overrides the default executable name.
    /// Example: `"RUSTLING_TULIP_CLAUDE"`.
    fn program_env_var(&self) -> &'static str;

    /// Fallback executable name when [`Self::program_env_var`] is unset.
    /// This is the name looked up on `PATH`.
    fn default_program(&self) -> &'static str;

    /// Variables of the daemon's environment the agent's child gets on top
    /// of the app's keep-list, each when the daemon has it.
    fn passthrough_vars(&self) -> &'static [&'static str] {
        &[]
    }

    /// Variables a running session of the agent sets for its own children.
    /// A daemon started from inside such a session would pass them to every
    /// session it spawns, marking each as that session's child, so every PTY
    /// spawn removes them unless the spawn sets one itself.
    fn inherited_session_vars(&self) -> &'static [&'static str] {
        &[]
    }

    /// The flags the plugin's own argv carries, interactive or headless. A
    /// user's extra launch argument may not name one: the daemon refuses it
    /// when the launch command is saved.
    fn reserved_args(&self) -> &'static [&'static str] {
        &[]
    }

    /// The process names a session of this agent may run as, matched against
    /// a live process when a sidecar names no program.
    fn liveness_tokens(&self) -> &'static [&'static str];

    /// The options a recovered run spawns with, from what `run` recorded.
    fn recovery_options(&self, run: &RecoveredRun<'_>) -> Self::Options;

    /// The revision of this agent's tracer-log import; an older import of
    /// this agent is read again.
    fn import_rev(&self) -> u32 {
        0
    }

    /// The run `run` describes when it is this agent's, or `None` for a run
    /// of another program.
    fn import_tracer_run(&self, _run: &TracerRun<'_>) -> Option<ImportedRun<Self::Options>> {
        None
    }

    /// Refuse a spawn request before anything is sealed, written or checked
    /// out. Reads the rows' names only.
    ///
    /// # Errors
    ///
    /// The refusal the user sees, naming a variable and never a value.
    fn check_request(&self, opts: &Self::Options, req: &SpawnCheck<'_>) -> Result<(), Refusal>;

    /// The agent's part of the child's environment for a spawn whose
    /// resolved rows are `rows`, reading any key it needs through `keys`.
    ///
    /// # Errors
    ///
    /// The refusal the user sees, naming a variable and never a value.
    fn spawn_env(
        &self,
        opts: &Self::Options,
        rows: &ResolvedRows,
        keys: &dyn KeyLookup,
    ) -> Result<EnvPlan, Refusal>;

    /// Prepare the agent for a spawn that opens `folders` (folders the user
    /// registered with the app) as extra folders beside its start folder,
    /// with resolved rows `rows`. An agent that needs nothing does nothing.
    ///
    /// # Errors
    ///
    /// What could not be prepared; the spawn goes on without it.
    fn prepare_extra_folders(
        &self,
        _opts: &Self::Options,
        _rows: &ResolvedRows,
        _folders: &[PathBuf],
    ) -> Result<(), AgentError> {
        Ok(())
    }

    /// How an interactive spawn's conversation id is decided; `resume` is the
    /// conversation the spawn continues, when it continues one.
    fn conversation_plan(&self, opts: &Self::Options, resume: Option<&str>) -> ConversationPlan;

    /// How the app asks the agent's program for its CLI version before an
    /// interactive spawn, which reaches [`Agent::hook_plan`] as
    /// [`HookShim::agent_version`]. An agent that needs no version asks none.
    fn version_probe(&self) -> Option<VersionProbe> {
        None
    }

    /// The conversations the agent recorded for `query`'s folder: the one its
    /// known id names, else those active inside its window, newest first. An
    /// agent that keeps none finds none.
    fn find_conversations(&self, _query: &ConversationQuery<'_>) -> Vec<FoundConversation> {
        Vec::new()
    }

    /// The agent processes the agent's own records list as running, under
    /// the home `rows` give it: each one's process id, conversation and
    /// folder. The daemon matches them to a shell by process ancestry, which
    /// finds an agent typed into a shell whose folder the daemon never saw.
    /// An agent that keeps no such records lists none.
    fn running_conversations(&self, _rows: &ResolvedRows) -> Vec<RunningConversation> {
        Vec::new()
    }

    /// Every agent process the agent's own records list as running, under
    /// the home `rows` give it, background copy or not: each one's process
    /// id, conversation, kind and recorded creation stamp. The daemon ends a
    /// stopped copy's tasks from the background one whose conversation is the
    /// copy's id, sparing every other one listed. An agent that keeps no such
    /// records lists none.
    fn agent_processes(&self, _rows: &ResolvedRows) -> Vec<AgentProcess> {
        Vec::new()
    }

    /// The file the agent keeps conversation `conversation_id` in, for a
    /// session that ran in `folder` with resolved rows `rows`; `None` for an
    /// agent with no transcript to mirror, which then offers no chat.
    fn transcript_path(
        &self,
        _folder: &Path,
        _conversation_id: &str,
        _rows: &ResolvedRows,
    ) -> Option<PathBuf> {
        None
    }

    /// The arguments that make the agent's program stop background copy `id`
    /// (a [`HookReport::background_copy`]) of a session with resolved rows
    /// `rows`, for the program whose [`Agent::version_probe`] read `version`
    /// (`None` when it read none). `None` when the agent has no such copy on
    /// record, when that version may not know the stop, and for an agent with
    /// no background host: the program is then not run.
    fn background_stop_args(
        &self,
        _id: &str,
        _version: Option<&str>,
        _rows: &ResolvedRows,
    ) -> Option<Vec<String>> {
        None
    }

    /// The transcript of subagent `agent_id`, which conversation
    /// `conversation_id` launched for a session that ran in `folder` with
    /// resolved rows `rows`; `None` for an agent that keeps no subagent
    /// transcript, and for an id that could name a path rather than a file
    /// name.
    fn subagent_transcript_path(
        &self,
        _folder: &Path,
        _conversation_id: &str,
        _agent_id: &str,
        _rows: &ResolvedRows,
    ) -> Option<PathBuf> {
        None
    }

    /// The text of the result of tool call `tool_use_id` in transcript file
    /// `transcript`, as the chat shows a tool result before its cut, and
    /// whether the cut at [`protocol::TOOL_RESULT_FULL_CAP`] left any of it
    /// out; `None` for an agent that keeps no tool results, a missing or
    /// unreadable file, or an id the file holds no result for. Reads the
    /// file, so it runs off the async runtime.
    fn tool_result_text(&self, _transcript: &Path, _tool_use_id: &str) -> Option<(String, bool)> {
        None
    }

    /// What one complete transcript line adds to the chat, in order. `known`
    /// returns the entry already held under an id, so a record that completes
    /// an earlier entry (a tool result) answers with the whole updated entry.
    /// `context` is what the agent kept from the chat's earlier lines (such
    /// as which script a later call belongs to); the chat starts it over
    /// whenever its transcript does. A line that adds nothing or does not
    /// parse yields none.
    fn chat_entries(
        &self,
        _line: &str,
        _known: &dyn Fn(&str) -> Option<ChatEntry>,
        _context: &mut Self::ChatContext,
    ) -> Vec<ChatEntry> {
        Vec::new()
    }

    /// The prompt of one complete transcript line; none known
    /// for a line that does not parse, or for an agent with no transcript.
    fn chat_line_facts(&self, _line: &str) -> TranscriptLineFacts {
        TranscriptLineFacts::default()
    }

    /// A model id, as [`TranscriptLineFacts::model`] carries it, in the
    /// form a person reads; the id itself unless the agent knows a better one.
    fn model_label(&self, model: &str) -> String {
        model.to_owned()
    }

    /// The text that opens the agent's own model switcher when typed at its
    /// prompt; none when it has none.
    fn model_switch_command(&self) -> Option<&'static str> {
        None
    }

    /// The argv passed to the CLI for an interactive (PTY-attached) session.
    /// Does not include the executable name itself — that is resolved by
    /// [`AgentPlugin::resolve_program`].
    fn interactive_args(
        &self,
        opts: &Self::Options,
        ctx: &SpawnContext<'_>,
        members: &[SessionMember],
        initial_prompt: Option<&str>,
    ) -> Vec<String>;

    /// The argv passed to the CLI for a headless session, or `None` for an
    /// agent that has no headless mode.
    fn headless_args(
        &self,
        _opts: &Self::Options,
        _ctx: &SpawnContext<'_>,
        _members: &[SessionMember],
        _prompt: &str,
    ) -> Option<Vec<String>> {
        None
    }

    /// Read one raw stdout line emitted by a headless child into the changes
    /// it makes to the session, in order. A line that carries none, or that
    /// does not parse, yields no events.
    fn parse_headless_line(&self, _line: &str) -> Vec<HeadlessEvent> {
        Vec::new()
    }

    /// The folder where this agent's dispatch tool registers its live runs, one file per run, if it
    /// has one. The daemon watches it unless `RUSTLING_TULIP_DISPATCH_DIR` names another.
    fn live_runs_dir(&self) -> Option<PathBuf> {
        None
    }

    /// The hook files and argv an interactive spawn of this CLI carries, or an
    /// empty plan for a CLI that takes none. The daemon writes the plan's
    /// files into the session's own directory and appends the plan's args to
    /// the spawn with each `{file:<name>}` replaced by the written path.
    fn hook_plan(&self, _opts: &Self::Options, _shim: &HookShim<'_>) -> HookPlan {
        HookPlan::default()
    }

    /// The agent's user settings file, where the daemon installs its hooks for
    /// a session the user starts by hand, as the daemon's own environment
    /// resolves it; `None` for an agent with no user-hook support.
    fn user_settings_path(&self) -> Option<PathBuf> {
        None
    }

    /// The user settings file's new text with the daemon's hook entries
    /// present, each running `shim`; `existing` is the file's text, `None`
    /// when there is no file. Never touches the disk.
    ///
    /// # Errors
    ///
    /// One naming the agent when it has no user-hook support, or when
    /// `existing` is not in a shape the agent can edit.
    fn install_user_hooks(
        &self,
        _existing: Option<&str>,
        _shim: &Path,
    ) -> Result<String, AgentError> {
        Err(user_hooks_unsupported(self.descriptor()))
    }

    /// The user settings file's new text with exactly the daemon's hook
    /// entries gone, whichever shim path they run. Never touches the disk.
    ///
    /// # Errors
    ///
    /// One naming the agent when it has no user-hook support, or when
    /// `existing` is not in a shape the agent can edit.
    fn remove_user_hooks(&self, _existing: &str, _shim: &Path) -> Result<String, AgentError> {
        Err(user_hooks_unsupported(self.descriptor()))
    }

    /// How far the user settings file's text holds the daemon's hook entries
    /// running `shim`; `existing` is `None` when there is no file.
    ///
    /// # Errors
    ///
    /// One naming the agent when it has no user-hook support, or when
    /// `existing` is not in a shape the agent can read.
    fn user_hooks_state(
        &self,
        _existing: Option<&str>,
        _shim: &Path,
    ) -> Result<UserHooksState, AgentError> {
        Err(user_hooks_unsupported(self.descriptor()))
    }

    /// What one hook payload says about its session, or `None` for a payload
    /// the agent does not know. `spawn` is the session's spawn options, when
    /// the session has a record that carries them.
    fn map_hook_event(
        &self,
        _body: &serde_json::Value,
        _spawn: Option<&Self::Options>,
    ) -> Option<HookReport> {
        None
    }

    /// The live line one hook payload carries, or `None` for a payload that
    /// carries none. A payload that answers `Some` here says nothing about
    /// its session's status.
    fn map_live_line(&self, _body: &serde_json::Value) -> Option<LiveLine> {
        None
    }

    /// The program and its arguments, the program first, that a recovered
    /// shell types to resume conversation `conversation_id` in the agent,
    /// after the shell's spawn wrote the hook files `hook_files` from
    /// [`Self::hook_plan`] (empty when it wrote none), or `None` for an agent
    /// that cannot be resumed from a shell. The daemon quotes them for the
    /// shell the session runs in.
    ///
    /// # Errors
    ///
    /// The agent refuses to resume a conversation on these options from a
    /// shell; the spawn is refused with the message. A refusal depends on
    /// `opts` alone, never on `conversation_id` or `hook_files`, so the app
    /// may ask with any id to learn whether a shell recovery is allowed.
    fn shell_resume(
        &self,
        _opts: &Self::Options,
        _conversation_id: &str,
        _hook_files: &[PathBuf],
    ) -> Result<Option<Vec<String>>, AgentError> {
        Ok(None)
    }

    /// The rules the daemon reads this agent's rendered screen with, to tell
    /// whether a session is working, waits for an answer or is idle. A plugin
    /// that hands over none is read by its hooks alone.
    fn screen_rules(&self) -> &ScreenRules {
        &EMPTY_SCREEN_RULES
    }

    /// A reader of the transcript `source` names, which the daemon keeps and
    /// asks for the session's activity on each Dashboard tick. `None` for an
    /// agent with no transcript to read.
    fn activity_reader(&self, _source: &ActivitySource) -> Option<Box<dyn ActivityReader>> {
        None
    }

    /// The service over the account store `cfg` names, which the daemon keeps
    /// and calls off its async threads. `None` for an agent that keeps no
    /// accounts.
    fn accounts(&self, _cfg: &AccountsConfig) -> Option<std::sync::Arc<dyn AccountsService>> {
        None
    }

    /// The call that summarizes a session through this agent's CLI, its reply
    /// following `request`'s schema. `None` for an agent that offers none.
    fn summarizer(&self, _request: &SummarizerRequest<'_>) -> Option<SummarizerSpec> {
        None
    }

    /// How much output the daemon must see and how long it must then stay
    /// quiet before this agent's TUI counts as up, so a prompt can be typed
    /// into it.
    fn ready_signal(&self) -> ReadySignal {
        ReadySignal::default()
    }

    /// How a prompt names the repo-relative file `repo_relative` so this agent
    /// reads it. Defaults to the bare path.
    fn file_reference(&self, repo_relative: &str) -> String {
        repo_relative.to_owned()
    }

    /// The commands and skills a session with `ctx`'s roots and home can
    /// invoke, sorted by name with one entry per name. Defaults to an empty
    /// catalog, for an agent that lists none.
    fn command_catalog(&self, _ctx: &CatalogContext<'_>) -> Vec<CatalogEntry> {
        Vec::new()
    }

    /// What the agent's input box and dialog show on a rendered screen whose
    /// visible rows, top to bottom, are `rows`; `None` for an agent whose
    /// screen the chat does not mirror. The prompt's id is left empty: the
    /// daemon mints it.
    fn read_chat_screen(&self, _rows: &[String]) -> Option<ChatScreen> {
        None
    }

    /// [`Agent::read_chat_screen`] with the cells' style: `dim` is `rows`
    /// with every character not drawn dim replaced by a space. Defaults to
    /// the reading of `rows` alone.
    fn read_chat_screen_styled(&self, rows: &[String], _dim: &[String]) -> Option<ChatScreen> {
        self.read_chat_screen(rows)
    }

    /// The keys that give `answer` to `prompt`, as this agent's screen read
    /// it.
    ///
    /// # Errors
    ///
    /// Why the agent has no recipe for this answer to this prompt.
    fn answer_recipe(
        &self,
        _prompt: &ChatPrompt,
        _answer: &ChatAnswerKind,
    ) -> Result<AnswerRecipe, AnswerRefusal> {
        Err(AnswerRefusal::Unsupported)
    }

    /// Which conversation the screen whose visible rows, top to bottom, are
    /// `rows` shows, and where its keys go; `None` for an agent whose views
    /// the daemon does not switch.
    fn read_view(&self, _rows: &[String]) -> Option<ViewReading> {
        None
    }

    /// [`Agent::read_view`] with the cells' style: `dim` is `rows` with
    /// every character not drawn dim replaced by a space. Defaults to the
    /// reading of `rows` alone.
    fn read_view_styled(&self, rows: &[String], _dim: &[String]) -> Option<ViewReading> {
        self.read_view(rows)
    }

    /// The draft in the agent's prompt box on the screen whose visible rows,
    /// top to bottom, are `rows`; `None` for an agent whose box the daemon
    /// does not read, or a box holding no draft. `dim` has the meaning
    /// [`Agent::read_chat_screen_styled`] gives it.
    fn read_draft(&self, _rows: &[String], _dim: &[String]) -> Option<DraftReading> {
        None
    }

    /// The keys that clear the agent's prompt box holding `draft`.
    ///
    /// # Errors
    ///
    /// Why the agent has no recipe that clears this draft.
    fn clear_draft_recipe(&self, _draft: &DraftReading) -> Result<AnswerRecipe, AnswerRefusal> {
        Err(AnswerRefusal::Unsupported)
    }

    /// The running work the screen whose visible rows, top to bottom, are
    /// `rows` counts; `None` for an agent whose screen the daemon does not
    /// count, or a frame that shows no count (a dialog is up).
    fn read_work(&self, _rows: &[String]) -> Option<ScreenWork> {
        None
    }

    /// What the screen whose visible rows, top to bottom, are `rows` says
    /// of a running compaction; `None` for an agent whose screen does not
    /// tell, or a frame that does not say (a dialog is up, or a subagent is
    /// in view), which leaves what the daemon holds as it is.
    fn read_compaction(&self, _rows: &[String]) -> Option<CompactionRow> {
        None
    }

    /// What the spinner row of the screen whose visible rows, top to bottom,
    /// are `rows` says the agent is doing; `None` with the meaning
    /// [`Agent::read_compaction`] gives it.
    fn read_activity(&self, _rows: &[String]) -> Option<ActivityRow> {
        None
    }

    /// Whether `text`, sent to the agent, is the command that has it compact
    /// the conversation; false by default.
    fn is_compaction_command(&self, _text: &str) -> bool {
        false
    }

    /// The command that started the compaction the screen shows running, as
    /// the screen draws it, one cut short ending in `…`. `filled` has the
    /// meaning [`Agent::read_queue`] gives it. `None` for an agent whose
    /// screen does not tell, while no compaction runs, and for one the agent
    /// started by itself.
    fn read_compaction_command(&self, _rows: &[String], _filled: &[bool]) -> Option<String> {
        None
    }

    /// The queue of messages waiting for the agent that the screen shows. `dim`
    /// is `rows` with every character not drawn dim replaced by a space, and
    /// `filled` says of each row whether its first cell has a background of its
    /// own. `None` for an agent that shows no queue, or a frame that cannot
    /// say (a dialog is up).
    fn read_queue(
        &self,
        _rows: &[String],
        _dim: &[String],
        _filled: &[bool],
    ) -> Option<QueueReading> {
        None
    }

    /// The cards for work the agent's screen shows running before its
    /// transcript holds it; none by default.
    fn read_live_cards(&self, _rows: &[String]) -> Vec<ChatEntry> {
        Vec::new()
    }

    /// The text of the lowest reply the agent's screen shows whole that the
    /// agent sends no live line for; none by default.
    fn read_narrated_reply(&self, _rows: &[String]) -> Option<String> {
        None
    }

    /// The one key that moves the screen read as `reading` towards `goal`,
    /// [`ViewStep::Done`] once it is there, or why no key leads there.
    fn next_view_key(&self, _goal: ViewGoal, _reading: &ViewReading) -> ViewStep {
        ViewStep::Refuse(ViewRefusal::Unsupported)
    }

    /// The fake CLI the live test tier runs for this agent, or `None` for an
    /// agent that ships none.
    #[cfg(feature = "test-support")]
    fn fake_cli(&self) -> Option<FakeCli> {
        None
    }
}

/// An [`Agent`] as the registry holds it: object-safe, taking the spawn's
/// [`OptionValues`] where the typed trait takes its options. Every [`Agent`]
/// implements it; a method that builds a spawn decodes the values into the
/// agent's options and refuses the spawn with an [`AgentError`] naming the
/// agent when they do not decode.
pub trait AgentPlugin: Send + Sync {
    /// See [`Agent::descriptor`].
    fn descriptor(&self) -> &AgentDescriptor;

    /// See [`Agent::program_env_var`].
    fn program_env_var(&self) -> &'static str;

    /// See [`Agent::default_program`].
    fn default_program(&self) -> &'static str;

    /// See [`Agent::passthrough_vars`].
    fn passthrough_vars(&self) -> &'static [&'static str];

    /// See [`Agent::inherited_session_vars`].
    fn inherited_session_vars(&self) -> &'static [&'static str];

    /// See [`Agent::reserved_args`].
    fn reserved_args(&self) -> &'static [&'static str];

    /// See [`Agent::liveness_tokens`].
    fn liveness_tokens(&self) -> &'static [&'static str];

    /// [`Agent::recovery_options`] as option values.
    ///
    /// # Errors
    ///
    /// One naming the agent when `run`'s recorded options do not decode.
    fn recovery_options(&self, run: &RecoveredRun<'_>) -> Result<OptionValues, AgentError>;

    /// See [`Agent::import_rev`].
    fn import_rev(&self) -> u32;

    /// [`Agent::import_tracer_run`] with the run's options as option values.
    fn import_tracer_run(&self, run: &TracerRun<'_>) -> Option<ImportedRun<OptionValues>>;

    /// [`Agent::check_request`] over `opts` decoded.
    ///
    /// # Errors
    ///
    /// The agent's refusal, or one naming the agent when `opts` do not
    /// decode.
    fn check_request(&self, opts: &OptionValues, req: &SpawnCheck<'_>) -> Result<(), Refusal>;

    /// [`Agent::spawn_env`] over `opts` decoded.
    ///
    /// # Errors
    ///
    /// The agent's refusal, or one naming the agent when `opts` do not
    /// decode.
    fn spawn_env(
        &self,
        opts: &OptionValues,
        rows: &ResolvedRows,
        keys: &dyn KeyLookup,
    ) -> Result<EnvPlan, Refusal>;

    /// [`Agent::prepare_extra_folders`] over `opts` decoded.
    ///
    /// # Errors
    ///
    /// The agent's error, or one naming the agent when `opts` do not decode.
    fn prepare_extra_folders(
        &self,
        opts: &OptionValues,
        rows: &ResolvedRows,
        folders: &[PathBuf],
    ) -> Result<(), AgentError>;

    /// [`Agent::conversation_plan`] over `opts` decoded; when they do not
    /// decode, an error is logged and the spawn records no conversation.
    fn conversation_plan(&self, opts: &OptionValues, resume: Option<&str>) -> ConversationPlan;

    /// See [`Agent::version_probe`].
    fn version_probe(&self) -> Option<VersionProbe>;

    /// See [`Agent::find_conversations`].
    fn find_conversations(&self, query: &ConversationQuery<'_>) -> Vec<FoundConversation>;

    /// See [`Agent::running_conversations`].
    fn running_conversations(&self, rows: &ResolvedRows) -> Vec<RunningConversation>;

    /// See [`Agent::agent_processes`].
    fn agent_processes(&self, rows: &ResolvedRows) -> Vec<AgentProcess>;

    /// See [`Agent::transcript_path`].
    fn transcript_path(
        &self,
        folder: &Path,
        conversation_id: &str,
        rows: &ResolvedRows,
    ) -> Option<PathBuf>;

    /// See [`Agent::background_stop_args`].
    fn background_stop_args(
        &self,
        id: &str,
        version: Option<&str>,
        rows: &ResolvedRows,
    ) -> Option<Vec<String>>;

    /// See [`Agent::subagent_transcript_path`].
    fn subagent_transcript_path(
        &self,
        folder: &Path,
        conversation_id: &str,
        agent_id: &str,
        rows: &ResolvedRows,
    ) -> Option<PathBuf>;

    /// See [`Agent::tool_result_text`].
    fn tool_result_text(&self, transcript: &Path, tool_use_id: &str) -> Option<(String, bool)>;

    /// A fresh [`Agent::ChatContext`] for one chat, type-erased.
    fn new_chat_context(&self) -> Box<dyn Any + Send>;

    /// See [`Agent::chat_entries`]. `context` is one this plugin's
    /// [`AgentPlugin::new_chat_context`] made; any other is read as a fresh
    /// one for this line alone.
    fn chat_entries(
        &self,
        line: &str,
        known: &dyn Fn(&str) -> Option<ChatEntry>,
        context: &mut dyn Any,
    ) -> Vec<ChatEntry>;

    /// See [`Agent::chat_line_facts`].
    fn chat_line_facts(&self, line: &str) -> TranscriptLineFacts;

    /// See [`Agent::model_label`].
    fn model_label(&self, model: &str) -> String;

    /// See [`Agent::model_switch_command`].
    fn model_switch_command(&self) -> Option<&'static str>;

    /// [`Agent::interactive_args`] over `opts` decoded.
    fn interactive_args(
        &self,
        opts: &OptionValues,
        ctx: &SpawnContext<'_>,
        members: &[SessionMember],
        initial_prompt: Option<&str>,
    ) -> Result<Vec<String>, AgentError>;

    /// [`Agent::headless_args`] over `opts` decoded; `Ok(None)` for an agent
    /// with no headless mode.
    fn headless_args(
        &self,
        opts: &OptionValues,
        ctx: &SpawnContext<'_>,
        members: &[SessionMember],
        prompt: &str,
    ) -> Result<Option<Vec<String>>, AgentError>;

    /// See [`Agent::parse_headless_line`].
    fn parse_headless_line(&self, line: &str) -> Vec<HeadlessEvent>;

    /// See [`Agent::live_runs_dir`].
    fn live_runs_dir(&self) -> Option<PathBuf>;

    /// [`Agent::hook_plan`] over `opts` decoded.
    ///
    /// # Errors
    ///
    /// One naming the agent when `opts` do not decode.
    fn hook_plan(&self, opts: &OptionValues, shim: &HookShim<'_>) -> Result<HookPlan, AgentError>;

    /// See [`Agent::user_settings_path`].
    fn user_settings_path(&self) -> Option<PathBuf>;

    /// See [`Agent::install_user_hooks`].
    ///
    /// # Errors
    ///
    /// As [`Agent::install_user_hooks`].
    fn install_user_hooks(&self, existing: Option<&str>, shim: &Path)
    -> Result<String, AgentError>;

    /// See [`Agent::remove_user_hooks`].
    ///
    /// # Errors
    ///
    /// As [`Agent::remove_user_hooks`].
    fn remove_user_hooks(&self, existing: &str, shim: &Path) -> Result<String, AgentError>;

    /// See [`Agent::user_hooks_state`].
    ///
    /// # Errors
    ///
    /// As [`Agent::user_hooks_state`].
    fn user_hooks_state(
        &self,
        existing: Option<&str>,
        shim: &Path,
    ) -> Result<UserHooksState, AgentError>;

    /// [`Agent::map_hook_event`] over `spawn` decoded; when they do not
    /// decode, an error is logged and the payload is mapped with no options.
    fn map_hook_event(
        &self,
        body: &serde_json::Value,
        spawn: Option<&OptionValues>,
    ) -> Option<HookReport>;

    /// [`Agent::map_live_line`].
    fn map_live_line(&self, body: &serde_json::Value) -> Option<LiveLine>;

    /// [`Agent::shell_resume`] over `opts` decoded.
    ///
    /// # Errors
    ///
    /// The agent's refusal, or one naming the agent when `opts` do not
    /// decode.
    fn shell_resume(
        &self,
        opts: &OptionValues,
        conversation_id: &str,
        hook_files: &[PathBuf],
    ) -> Result<Option<Vec<String>>, AgentError>;

    /// See [`Agent::screen_rules`].
    fn screen_rules(&self) -> &ScreenRules;

    /// See [`Agent::activity_reader`].
    fn activity_reader(&self, source: &ActivitySource) -> Option<Box<dyn ActivityReader>>;

    /// See [`Agent::accounts`].
    fn accounts(&self, cfg: &AccountsConfig) -> Option<std::sync::Arc<dyn AccountsService>>;

    /// See [`Agent::summarizer`].
    fn summarizer(&self, request: &SummarizerRequest<'_>) -> Option<SummarizerSpec>;

    /// See [`Agent::ready_signal`].
    fn ready_signal(&self) -> ReadySignal;

    /// See [`Agent::file_reference`].
    fn file_reference(&self, repo_relative: &str) -> String;

    /// See [`Agent::command_catalog`].
    fn command_catalog(&self, ctx: &CatalogContext<'_>) -> Vec<CatalogEntry>;

    /// See [`Agent::read_chat_screen`].
    fn read_chat_screen(&self, rows: &[String]) -> Option<ChatScreen>;

    /// See [`Agent::read_chat_screen_styled`].
    fn read_chat_screen_styled(&self, rows: &[String], dim: &[String]) -> Option<ChatScreen>;

    /// See [`Agent::answer_recipe`].
    ///
    /// # Errors
    ///
    /// Why the agent has no recipe for this answer to this prompt.
    fn answer_recipe(
        &self,
        prompt: &ChatPrompt,
        answer: &ChatAnswerKind,
    ) -> Result<AnswerRecipe, AnswerRefusal>;

    /// See [`Agent::read_view`].
    fn read_view(&self, rows: &[String]) -> Option<ViewReading>;

    /// See [`Agent::read_view_styled`].
    fn read_view_styled(&self, rows: &[String], dim: &[String]) -> Option<ViewReading>;

    /// See [`Agent::read_draft`].
    fn read_draft(&self, rows: &[String], dim: &[String]) -> Option<DraftReading>;

    /// See [`Agent::clear_draft_recipe`].
    ///
    /// # Errors
    ///
    /// Why the agent has no recipe that clears this draft.
    fn clear_draft_recipe(&self, draft: &DraftReading) -> Result<AnswerRecipe, AnswerRefusal>;

    /// See [`Agent::read_work`].
    fn read_work(&self, rows: &[String]) -> Option<ScreenWork>;

    /// See [`Agent::read_compaction`].
    fn read_compaction(&self, rows: &[String]) -> Option<CompactionRow>;

    /// See [`Agent::read_activity`].
    fn read_activity(&self, rows: &[String]) -> Option<ActivityRow>;

    /// See [`Agent::is_compaction_command`].
    fn is_compaction_command(&self, text: &str) -> bool;

    /// See [`Agent::read_compaction_command`].
    fn read_compaction_command(&self, rows: &[String], filled: &[bool]) -> Option<String>;

    /// See [`Agent::read_queue`].
    fn read_queue(&self, rows: &[String], dim: &[String], filled: &[bool]) -> Option<QueueReading>;

    /// See [`Agent::read_live_cards`].
    fn read_live_cards(&self, rows: &[String]) -> Vec<ChatEntry>;

    /// See [`Agent::read_narrated_reply`].
    fn read_narrated_reply(&self, rows: &[String]) -> Option<String>;

    /// See [`Agent::next_view_key`].
    fn next_view_key(&self, goal: ViewGoal, reading: &ViewReading) -> ViewStep;

    /// See [`Agent::fake_cli`].
    #[cfg(feature = "test-support")]
    fn fake_cli(&self) -> Option<FakeCli>;

    /// Resolve the executable path (the env-var override, or the default).
    /// Concrete `which`/shim resolution lives in the daemon's
    /// `resolve_agent_program`.
    fn resolve_program(&self) -> String {
        std::env::var(self.program_env_var()).unwrap_or_else(|_| self.default_program().to_string())
    }
}

impl<A: Agent> AgentPlugin for A {
    fn descriptor(&self) -> &AgentDescriptor {
        Agent::descriptor(self)
    }

    fn program_env_var(&self) -> &'static str {
        Agent::program_env_var(self)
    }

    fn default_program(&self) -> &'static str {
        Agent::default_program(self)
    }

    fn passthrough_vars(&self) -> &'static [&'static str] {
        Agent::passthrough_vars(self)
    }

    fn inherited_session_vars(&self) -> &'static [&'static str] {
        Agent::inherited_session_vars(self)
    }

    fn reserved_args(&self) -> &'static [&'static str] {
        Agent::reserved_args(self)
    }

    fn liveness_tokens(&self) -> &'static [&'static str] {
        Agent::liveness_tokens(self)
    }

    fn recovery_options(&self, run: &RecoveredRun<'_>) -> Result<OptionValues, AgentError> {
        if let Some(values) = run.recorded {
            decode_options(self, values)?;
        }
        encode_options(self, &Agent::recovery_options(self, run))
    }

    fn import_rev(&self) -> u32 {
        Agent::import_rev(self)
    }

    fn import_tracer_run(&self, run: &TracerRun<'_>) -> Option<ImportedRun<OptionValues>> {
        let imported = Agent::import_tracer_run(self, run)?;
        match encode_options(self, &imported.options) {
            Ok(options) => Some(ImportedRun {
                program_name: imported.program_name,
                extra_dirs: imported.extra_dirs,
                options,
            }),
            Err(err) => {
                error!(%err, "dropping an imported run whose options do not serialize");
                None
            }
        }
    }

    fn check_request(&self, opts: &OptionValues, req: &SpawnCheck<'_>) -> Result<(), Refusal> {
        let opts = decode_for_spawn(self, opts)?;
        Agent::check_request(self, &opts, req)
    }

    fn spawn_env(
        &self,
        opts: &OptionValues,
        rows: &ResolvedRows,
        keys: &dyn KeyLookup,
    ) -> Result<EnvPlan, Refusal> {
        let opts = decode_for_spawn(self, opts)?;
        Agent::spawn_env(self, &opts, rows, keys)
    }

    fn prepare_extra_folders(
        &self,
        opts: &OptionValues,
        rows: &ResolvedRows,
        folders: &[PathBuf],
    ) -> Result<(), AgentError> {
        let opts = decode_options(self, opts)?;
        Agent::prepare_extra_folders(self, &opts, rows, folders)
    }

    fn conversation_plan(&self, opts: &OptionValues, resume: Option<&str>) -> ConversationPlan {
        match decode_options(self, opts) {
            Ok(opts) => Agent::conversation_plan(self, &opts, resume),
            Err(err) => {
                error!(%err, "spawning without a recorded conversation");
                ConversationPlan::None
            }
        }
    }

    fn version_probe(&self) -> Option<VersionProbe> {
        Agent::version_probe(self)
    }

    fn find_conversations(&self, query: &ConversationQuery<'_>) -> Vec<FoundConversation> {
        Agent::find_conversations(self, query)
    }

    fn running_conversations(&self, rows: &ResolvedRows) -> Vec<RunningConversation> {
        Agent::running_conversations(self, rows)
    }

    fn agent_processes(&self, rows: &ResolvedRows) -> Vec<AgentProcess> {
        Agent::agent_processes(self, rows)
    }

    fn transcript_path(
        &self,
        folder: &Path,
        conversation_id: &str,
        rows: &ResolvedRows,
    ) -> Option<PathBuf> {
        Agent::transcript_path(self, folder, conversation_id, rows)
    }

    fn background_stop_args(
        &self,
        id: &str,
        version: Option<&str>,
        rows: &ResolvedRows,
    ) -> Option<Vec<String>> {
        Agent::background_stop_args(self, id, version, rows)
    }

    fn subagent_transcript_path(
        &self,
        folder: &Path,
        conversation_id: &str,
        agent_id: &str,
        rows: &ResolvedRows,
    ) -> Option<PathBuf> {
        Agent::subagent_transcript_path(self, folder, conversation_id, agent_id, rows)
    }

    fn tool_result_text(&self, transcript: &Path, tool_use_id: &str) -> Option<(String, bool)> {
        Agent::tool_result_text(self, transcript, tool_use_id)
    }

    fn new_chat_context(&self) -> Box<dyn Any + Send> {
        Box::new(A::ChatContext::default())
    }

    fn chat_entries(
        &self,
        line: &str,
        known: &dyn Fn(&str) -> Option<ChatEntry>,
        context: &mut dyn Any,
    ) -> Vec<ChatEntry> {
        match context.downcast_mut::<A::ChatContext>() {
            Some(context) => Agent::chat_entries(self, line, known, context),
            None => Agent::chat_entries(self, line, known, &mut A::ChatContext::default()),
        }
    }

    fn chat_line_facts(&self, line: &str) -> TranscriptLineFacts {
        Agent::chat_line_facts(self, line)
    }

    fn model_label(&self, model: &str) -> String {
        Agent::model_label(self, model)
    }

    fn model_switch_command(&self) -> Option<&'static str> {
        Agent::model_switch_command(self)
    }

    fn interactive_args(
        &self,
        opts: &OptionValues,
        ctx: &SpawnContext<'_>,
        members: &[SessionMember],
        initial_prompt: Option<&str>,
    ) -> Result<Vec<String>, AgentError> {
        let opts = decode_options(self, opts)?;
        Ok(Agent::interactive_args(
            self,
            &opts,
            ctx,
            members,
            initial_prompt,
        ))
    }

    fn headless_args(
        &self,
        opts: &OptionValues,
        ctx: &SpawnContext<'_>,
        members: &[SessionMember],
        prompt: &str,
    ) -> Result<Option<Vec<String>>, AgentError> {
        let opts = decode_options(self, opts)?;
        Ok(Agent::headless_args(self, &opts, ctx, members, prompt))
    }

    fn parse_headless_line(&self, line: &str) -> Vec<HeadlessEvent> {
        Agent::parse_headless_line(self, line)
    }

    fn live_runs_dir(&self) -> Option<PathBuf> {
        Agent::live_runs_dir(self)
    }

    fn hook_plan(&self, opts: &OptionValues, shim: &HookShim<'_>) -> Result<HookPlan, AgentError> {
        let opts = decode_options(self, opts)?;
        Ok(Agent::hook_plan(self, &opts, shim))
    }

    fn user_settings_path(&self) -> Option<PathBuf> {
        Agent::user_settings_path(self)
    }

    fn install_user_hooks(
        &self,
        existing: Option<&str>,
        shim: &Path,
    ) -> Result<String, AgentError> {
        Agent::install_user_hooks(self, existing, shim)
    }

    fn remove_user_hooks(&self, existing: &str, shim: &Path) -> Result<String, AgentError> {
        Agent::remove_user_hooks(self, existing, shim)
    }

    fn user_hooks_state(
        &self,
        existing: Option<&str>,
        shim: &Path,
    ) -> Result<UserHooksState, AgentError> {
        Agent::user_hooks_state(self, existing, shim)
    }

    fn map_hook_event(
        &self,
        body: &serde_json::Value,
        spawn: Option<&OptionValues>,
    ) -> Option<HookReport> {
        let opts = spawn.and_then(|values| match decode_options(self, values) {
            Ok(opts) => Some(opts),
            Err(err) => {
                error!(%err, "mapping a hook event without the spawn's options");
                None
            }
        });
        Agent::map_hook_event(self, body, opts.as_ref())
    }

    fn map_live_line(&self, body: &serde_json::Value) -> Option<LiveLine> {
        Agent::map_live_line(self, body)
    }

    fn shell_resume(
        &self,
        opts: &OptionValues,
        conversation_id: &str,
        hook_files: &[PathBuf],
    ) -> Result<Option<Vec<String>>, AgentError> {
        let opts = decode_options(self, opts)?;
        Agent::shell_resume(self, &opts, conversation_id, hook_files)
    }

    fn screen_rules(&self) -> &ScreenRules {
        Agent::screen_rules(self)
    }

    fn activity_reader(&self, source: &ActivitySource) -> Option<Box<dyn ActivityReader>> {
        Agent::activity_reader(self, source)
    }

    fn accounts(&self, cfg: &AccountsConfig) -> Option<std::sync::Arc<dyn AccountsService>> {
        Agent::accounts(self, cfg)
    }

    fn summarizer(&self, request: &SummarizerRequest<'_>) -> Option<SummarizerSpec> {
        Agent::summarizer(self, request)
    }

    fn ready_signal(&self) -> ReadySignal {
        Agent::ready_signal(self)
    }

    fn file_reference(&self, repo_relative: &str) -> String {
        Agent::file_reference(self, repo_relative)
    }

    fn command_catalog(&self, ctx: &CatalogContext<'_>) -> Vec<CatalogEntry> {
        Agent::command_catalog(self, ctx)
    }

    fn read_chat_screen(&self, rows: &[String]) -> Option<ChatScreen> {
        Agent::read_chat_screen(self, rows)
    }

    fn read_chat_screen_styled(&self, rows: &[String], dim: &[String]) -> Option<ChatScreen> {
        Agent::read_chat_screen_styled(self, rows, dim)
    }

    fn answer_recipe(
        &self,
        prompt: &ChatPrompt,
        answer: &ChatAnswerKind,
    ) -> Result<AnswerRecipe, AnswerRefusal> {
        Agent::answer_recipe(self, prompt, answer)
    }

    fn read_view(&self, rows: &[String]) -> Option<ViewReading> {
        Agent::read_view(self, rows)
    }

    fn read_view_styled(&self, rows: &[String], dim: &[String]) -> Option<ViewReading> {
        Agent::read_view_styled(self, rows, dim)
    }

    fn read_draft(&self, rows: &[String], dim: &[String]) -> Option<DraftReading> {
        Agent::read_draft(self, rows, dim)
    }

    fn clear_draft_recipe(&self, draft: &DraftReading) -> Result<AnswerRecipe, AnswerRefusal> {
        Agent::clear_draft_recipe(self, draft)
    }

    fn read_work(&self, rows: &[String]) -> Option<ScreenWork> {
        Agent::read_work(self, rows)
    }

    fn read_compaction(&self, rows: &[String]) -> Option<CompactionRow> {
        Agent::read_compaction(self, rows)
    }

    fn read_activity(&self, rows: &[String]) -> Option<ActivityRow> {
        Agent::read_activity(self, rows)
    }

    fn is_compaction_command(&self, text: &str) -> bool {
        Agent::is_compaction_command(self, text)
    }

    fn read_compaction_command(&self, rows: &[String], filled: &[bool]) -> Option<String> {
        Agent::read_compaction_command(self, rows, filled)
    }

    fn read_queue(&self, rows: &[String], dim: &[String], filled: &[bool]) -> Option<QueueReading> {
        Agent::read_queue(self, rows, dim, filled)
    }

    fn read_live_cards(&self, rows: &[String]) -> Vec<ChatEntry> {
        Agent::read_live_cards(self, rows)
    }

    fn read_narrated_reply(&self, rows: &[String]) -> Option<String> {
        Agent::read_narrated_reply(self, rows)
    }

    fn next_view_key(&self, goal: ViewGoal, reading: &ViewReading) -> ViewStep {
        Agent::next_view_key(self, goal, reading)
    }

    #[cfg(feature = "test-support")]
    fn fake_cli(&self) -> Option<FakeCli> {
        Agent::fake_cli(self)
    }
}

/// `values` as `agent`'s typed options.
fn decode_options<A: Agent>(agent: &A, values: &OptionValues) -> Result<A::Options, AgentError> {
    serde_json::to_value(values)
        .and_then(serde_json::from_value)
        .map_err(|err| AgentError {
            message: format!(
                "{} could not read the spawn's options: {err}",
                Agent::descriptor(agent).label
            ),
        })
}

/// `options` as option values, or an error naming the agent when they do not
/// serialize into a map.
fn encode_options<A: Agent>(agent: &A, options: &A::Options) -> Result<OptionValues, AgentError> {
    serde_json::to_value(options)
        .and_then(serde_json::from_value)
        .map_err(|err| AgentError {
            message: format!(
                "{} could not write its options: {err}",
                Agent::descriptor(agent).label
            ),
        })
}

/// `values` as `agent`'s typed options, or the refusal of a spawn naming the
/// agent when they do not decode.
fn decode_for_spawn<A: Agent>(agent: &A, values: &OptionValues) -> Result<A::Options, Refusal> {
    decode_options(agent, values).map_err(|err| Refusal {
        title: format!(
            "Couldn't start the {} session",
            Agent::descriptor(agent).label
        ),
        detail: err.to_string(),
        hint: None,
    })
}

/// The refusal of an agent with no user-hook support, naming it.
fn user_hooks_unsupported(descriptor: &AgentDescriptor) -> AgentError {
    AgentError::new(format!(
        "{}: user hooks are not supported",
        descriptor.label
    ))
}

/// An agent refused a call: the spawn's options did not decode into the
/// agent's options, or the agent itself refused. The message names the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentError {
    message: String,
}

impl AgentError {
    /// An agent's own refusal, shown as `message`, which names the agent.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AgentError {}

/// A set of option values an agent's schema refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    /// The key whose value was refused.
    pub field: String,
    /// What is wrong with it, for people.
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ValidationError {}

/// Check `values` against `descriptor`'s option schema and answer the values
/// a spawn runs with: every field's value, its default where `values` names
/// none, without the fields a `when` rule hides.
///
/// Refuses a key the schema has no field for, a toggle's value that is not a
/// bool, a choice's value that is not one of its choices (no value only when
/// the field's default is no value), and a text or model value that is
/// neither text nor no value.
pub fn validate(
    descriptor: &AgentDescriptor,
    values: &OptionValues,
) -> Result<OptionValues, ValidationError> {
    if let Some(key) = values
        .keys()
        .find(|key| !descriptor.fields.iter().any(|field| &field.id == *key))
    {
        return Err(ValidationError {
            field: key.clone(),
            message: format!("{} has no option `{key}`", descriptor.label),
        });
    }
    let mut checked = OptionValues::new();
    for field in &descriptor.fields {
        let value = values.get(&field.id).unwrap_or(&field.default);
        if !accepts(field, value) {
            return Err(ValidationError {
                field: field.id.clone(),
                message: format!(
                    "{}'s option `{}` does not take {}",
                    descriptor.label,
                    field.id,
                    describe(value)
                ),
            });
        }
        checked.insert(field.id.clone(), value.clone());
    }
    let hidden: Vec<&str> = descriptor
        .fields
        .iter()
        .filter(|field| is_hidden(field, &checked))
        .map(|field| field.id.as_str())
        .collect();
    for id in hidden {
        checked.remove(id);
    }
    Ok(checked)
}

/// Whether `field` takes `value`. A kind from a newer peer takes anything.
fn accepts(field: &OptionField, value: &OptionValue) -> bool {
    match (&field.kind, value) {
        (FieldKind::Toggle, OptionValue::Bool(_))
        | (
            FieldKind::Text { .. } | FieldKind::Model { .. },
            OptionValue::Text(_) | OptionValue::Null,
        )
        | (FieldKind::Unknown, _) => true,
        (FieldKind::Choice { choices, .. }, OptionValue::Text(text)) => {
            choices.iter().any(|choice| &choice.value == text)
        }
        (FieldKind::Choice { .. }, OptionValue::Null) => field.default == OptionValue::Null,
        _ => false,
    }
}

/// Whether one of `field`'s rules hides it while the fields hold `values`.
fn is_hidden(field: &OptionField, values: &OptionValues) -> bool {
    field.when.iter().any(|rule| {
        rule.then.hidden == Some(true) && values.get(&rule.if_field) == Some(&rule.equals)
    })
}

/// The chips a session whose agent options hold `options` shows: one per
/// chip rule of `descriptor` whose field holds a value other than no value
/// and the rule's `hide_when`. A chip's text is the label of the choice the
/// field holds, else the value itself; its tip is the rule's.
#[must_use]
pub fn session_chips(descriptor: &AgentDescriptor, options: &OptionValues) -> Vec<SessionChip> {
    descriptor
        .chips
        .iter()
        .filter_map(|rule| {
            let value = options.get(&rule.field)?;
            if *value == rule.hide_when {
                return None;
            }
            let raw = match value {
                OptionValue::Bool(flag) => flag.to_string(),
                OptionValue::Text(text) => text.clone(),
                OptionValue::Null => return None,
            };
            Some(SessionChip {
                text: choice_label(descriptor, &rule.field, value).unwrap_or(raw),
                tip: Some(rule.tip.clone()),
            })
        })
        .collect()
}

/// The label of the choice `value` is, when `field_id` names a choice field
/// of `descriptor` that offers it.
fn choice_label(
    descriptor: &AgentDescriptor,
    field_id: &str,
    value: &OptionValue,
) -> Option<String> {
    let field = descriptor
        .fields
        .iter()
        .find(|field| field.id == field_id)?;
    match (&field.kind, value) {
        (FieldKind::Choice { choices, .. }, OptionValue::Text(text)) => choices
            .iter()
            .find(|choice| &choice.value == text)
            .map(|choice| choice.label.clone()),
        _ => None,
    }
}

/// `value` as an error message names it.
fn describe(value: &OptionValue) -> String {
    match value {
        OptionValue::Bool(flag) => flag.to_string(),
        OptionValue::Text(text) => format!("\"{text}\""),
        OptionValue::Null => "no value".to_string(),
    }
}

/// Build a workspace-context prelude for the agent. Returns `Some` only when
/// the session has 2+ members. The note maps each member's repo name to its
/// per-session worktree path so the agent doesn't try to navigate to
/// original-repo paths referenced in its `instruction_files` that no longer
/// match where the session is rooted. The note is one line holding no LF and
/// no `->`, so a program run through cmd.exe can take it as an argument.
#[must_use]
pub fn workspace_prelude(members: &[SessionMember], instruction_files: &[&str]) -> Option<String> {
    if members.len() < 2 {
        return None;
    }
    let member_paths = members
        .iter()
        .map(|m| format!("{}: {}", m.repo_name, m.worktree_path))
        .collect::<Vec<_>>()
        .join("; ");
    Some(format!(
        "Workspace member paths for this session (use these for cross-repo file access, as they \
         override any absolute paths referenced in {}): {member_paths}",
        instruction_files.join(" / ")
    ))
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::test_agent::{DESCRIPTOR, TestAgent};

    fn text(value: &str) -> OptionValue {
        OptionValue::Text(value.to_string())
    }

    fn values(pairs: &[(&str, OptionValue)]) -> OptionValues {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), value.clone()))
            .collect()
    }

    #[test]
    fn a_test_agent_with_no_override_returns_an_empty_catalog() {
        let agent = TestAgent::new(crate::ConversationPlan::None);
        let ctx = CatalogContext {
            roots: &[],
            home: None,
        };
        assert_eq!(Agent::command_catalog(&agent, &ctx), Vec::new());
        assert_eq!(AgentPlugin::command_catalog(&agent, &ctx), Vec::new());
    }

    /// An agent that keeps every default the trait offers.
    struct Bare;

    impl Agent for Bare {
        type Options = crate::test_agent::TestOptions;
        type ChatContext = ();

        fn descriptor(&self) -> &AgentDescriptor {
            &DESCRIPTOR
        }

        fn program_env_var(&self) -> &'static str {
            "RUSTLING_TULIP_BARE_AGENT"
        }

        fn default_program(&self) -> &'static str {
            "bare-agent"
        }

        fn liveness_tokens(&self) -> &'static [&'static str] {
            &["bare-agent"]
        }

        fn recovery_options(&self, _run: &RecoveredRun<'_>) -> Self::Options {
            crate::test_agent::TestOptions::default()
        }

        fn check_request(
            &self,
            _opts: &Self::Options,
            _req: &SpawnCheck<'_>,
        ) -> Result<(), Refusal> {
            Ok(())
        }

        fn spawn_env(
            &self,
            _opts: &Self::Options,
            _rows: &ResolvedRows,
            _keys: &dyn KeyLookup,
        ) -> Result<EnvPlan, Refusal> {
            Ok(EnvPlan::default())
        }

        fn conversation_plan(
            &self,
            _opts: &Self::Options,
            _resume: Option<&str>,
        ) -> ConversationPlan {
            ConversationPlan::None
        }

        fn interactive_args(
            &self,
            _opts: &Self::Options,
            _ctx: &SpawnContext<'_>,
            _members: &[SessionMember],
            _initial_prompt: Option<&str>,
        ) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn find_conversations_defaults_to_none_found() {
        let plugin: &dyn AgentPlugin = &Bare;
        let rows = ResolvedRows::default();
        let query = ConversationQuery {
            folder: Path::new(r"D:\proj"),
            window: None,
            known_id: Some("abc"),
            rows: &rows,
        };
        assert_eq!(plugin.find_conversations(&query), []);
    }

    #[test]
    fn running_conversations_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &Bare;
        assert_eq!(plugin.running_conversations(&ResolvedRows::default()), []);
    }

    #[test]
    fn prepare_extra_folders_defaults_to_nothing() {
        let plugin: &dyn AgentPlugin = &Bare;
        let rows = ResolvedRows::default();
        let folders = [PathBuf::from(r"D:\proj"), PathBuf::from(r"D:\other")];
        let opts = encode_options(&Bare, &crate::test_agent::TestOptions::default())
            .expect("the test agent's default options encode");
        assert_eq!(plugin.prepare_extra_folders(&opts, &rows, &folders), Ok(()));
    }

    #[test]
    fn chat_methods_default_to_no_transcript_and_no_entries() {
        let plugin: &dyn AgentPlugin = &Bare;
        let rows = ResolvedRows::default();
        assert_eq!(
            plugin.transcript_path(Path::new(r"D:\proj"), "abc", &rows),
            None
        );
        let line = r#"{"type":"user","uuid":"u1","message":{"content":"hi"}}"#;
        let mut context = plugin.new_chat_context();
        assert_eq!(plugin.chat_entries(line, &|_| None, context.as_mut()), []);
        assert_eq!(plugin.chat_entries(line, &|_| None, &mut 7_u8), []);
        assert_eq!(plugin.chat_line_facts(line), TranscriptLineFacts::default());
    }

    #[test]
    fn compaction_methods_default_to_no_command() {
        let plugin: &dyn AgentPlugin = &Bare;
        assert!(!plugin.is_compaction_command("/compact"));
        let rows = ["❯ /compact".to_owned()];
        assert_eq!(plugin.read_compaction_command(&rows, &[true]), None);
    }

    #[test]
    fn the_model_label_defaults_to_the_id() {
        let plugin: &dyn AgentPlugin = &Bare;
        assert_eq!(plugin.model_label("model-7"), "model-7");
    }

    #[test]
    fn adapter_plans_no_conversation_when_options_do_not_decode() {
        let plugin: &dyn AgentPlugin = &TestAgent::new(ConversationPlan::Minted("m-1".to_string()));
        let good = values(&[("mode", text("slow")), ("sandbox", OptionValue::Bool(true))]);
        assert!(
            matches!(plugin.conversation_plan(&good, None), ConversationPlan::Minted(id) if id == "m-1")
        );
        let bad = values(&[("mode", text("slow")), ("sandbox", text("yes"))]);
        assert!(matches!(
            plugin.conversation_plan(&bad, Some("r-1")),
            ConversationPlan::None
        ));
    }

    #[test]
    fn test_agent_answers_the_conversations_it_was_given() {
        let found = FoundConversation {
            id: "c-1".to_string(),
            last_active: chrono::DateTime::UNIX_EPOCH,
            title: Some("hello".to_string()),
        };
        let agent = TestAgent::default();
        agent.set_found(r"D:\proj", vec![found.clone()]);
        let plugin: &dyn AgentPlugin = &agent;
        let rows = ResolvedRows::default();
        let query = ConversationQuery {
            folder: Path::new(r"D:\proj"),
            window: None,
            known_id: None,
            rows: &rows,
        };
        assert_eq!(plugin.find_conversations(&query), [found]);
    }

    #[test]
    fn get_returns_the_last_of_two_same_named_rows() {
        let rows = ResolvedRows::new(vec![
            ("CLAUDE_CONFIG_DIR".to_string(), "first".to_string()),
            ("OTHER".to_string(), "x".to_string()),
            ("claude_config_dir".to_string(), "last".to_string()),
        ]);
        assert_eq!(rows.get("Claude_Config_Dir"), Some("last"));
        assert!(rows.contains("other"));
        assert_eq!(rows.get("MISSING"), None);
    }

    #[test]
    fn is_plain_id_takes_only_file_name_stems() {
        assert!(is_plain_id("0f1e2d3c-4b5a_x"));
        for bad in ["", "..", r"..\x", "a/b", "a b", "a.jsonl"] {
            assert!(!is_plain_id(bad), "{bad}");
        }
    }

    fn no_key(_name: &str) -> Option<(Secret, Origin)> {
        None
    }

    #[test]
    fn shell_resume_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let good = values(&[("mode", text("slow")), ("sandbox", OptionValue::Bool(true))]);
        let files = [std::path::PathBuf::from("C:/rt/sessions/s-1/hooks.json")];
        assert_eq!(plugin.shell_resume(&good, "c-1", &files), Ok(None));
        let bad = values(&[("mode", text("slow")), ("sandbox", text("yes"))]);
        let err = plugin
            .shell_resume(&bad, "c-1", &files)
            .expect_err("options that do not decode refuse the resume");
        assert!(err.to_string().contains("Test agent"), "{err}");
    }

    #[test]
    fn recovery_options_defaults_to_replaying_the_recorded_options() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let recorded = values(&[("mode", text("slow")), ("sandbox", OptionValue::Bool(true))]);
        let replayed = plugin.recovery_options(&RecoveredRun {
            recorded: Some(&recorded),
        });
        assert_eq!(
            replayed,
            Ok(values(&[
                ("mode", text("slow")),
                ("sandbox", OptionValue::Bool(true)),
                ("profile", OptionValue::Null),
            ]))
        );
        let fresh = plugin.recovery_options(&RecoveredRun { recorded: None });
        assert_eq!(
            fresh,
            Ok(values(&[
                ("mode", text("")),
                ("sandbox", OptionValue::Bool(false)),
                ("profile", OptionValue::Null),
            ]))
        );
    }

    #[test]
    fn recovery_options_decode_failure_is_an_agent_error() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let bad = values(&[("mode", text("slow")), ("sandbox", text("yes"))]);
        let err = plugin
            .recovery_options(&RecoveredRun {
                recorded: Some(&bad),
            })
            .expect_err("recorded options that do not decode refuse the recovery");
        assert!(err.to_string().contains("Test agent"), "{err}");
    }

    #[test]
    fn import_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let args = ["--model".to_string(), "opus".to_string()];
        let run = TracerRun {
            program: "test-agent.exe",
            args: &args,
            cwd: r"D:\proj",
        };
        assert_eq!(plugin.import_tracer_run(&run), None);
    }

    #[test]
    fn import_rev_defaults_to_zero() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        assert_eq!(plugin.import_rev(), 0);
    }

    #[test]
    fn liveness_tokens_reach_the_adapter() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        assert_eq!(plugin.liveness_tokens(), [] as [&str; 0]);
        let bare: &dyn AgentPlugin = &Bare;
        assert_eq!(bare.liveness_tokens(), ["bare-agent"]);
    }

    #[test]
    fn user_hooks_default_to_unsupported() {
        let plugin: &dyn AgentPlugin = &Bare;
        assert_eq!(plugin.user_settings_path(), None);
        let shim = Path::new("rt-hook");
        let errors = [
            plugin.install_user_hooks(None, shim).err(),
            plugin.remove_user_hooks("{}", shim).err(),
            plugin.user_hooks_state(None, shim).err(),
        ];
        for error in errors {
            let message = error.expect("unsupported").to_string();
            assert!(
                message.contains("user hooks are not supported"),
                "{message}"
            );
            assert!(message.contains(DESCRIPTOR.label.as_str()), "{message}");
        }
    }

    #[test]
    fn passthrough_vars_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        assert_eq!(plugin.passthrough_vars(), [] as [&str; 0]);
    }

    #[test]
    fn reserved_args_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        assert_eq!(plugin.reserved_args(), [] as [&str; 0]);
    }

    #[test]
    fn adapter_refuses_check_request_and_spawn_env_when_options_do_not_decode() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let check = SpawnCheck {
            mode: protocol::SessionMode::Interactive,
            rows: &[],
            keys: &no_key,
        };
        let rows = ResolvedRows::new(Vec::new());
        let good = values(&[("mode", text("slow")), ("sandbox", OptionValue::Bool(true))]);
        assert_eq!(plugin.check_request(&good, &check), Ok(()));
        let plan = plugin
            .spawn_env(&good, &rows, &no_key)
            .expect("decoded options build a plan");
        assert_eq!(plan.set, [("TEST_MODE".to_string(), "slow".to_string())]);
        let bad = values(&[("mode", text("slow")), ("sandbox", text("yes"))]);
        for refusal in [
            plugin
                .check_request(&bad, &check)
                .expect_err("options that do not decode refuse the check"),
            plugin
                .spawn_env(&bad, &rows, &no_key)
                .expect_err("options that do not decode refuse the environment"),
        ] {
            assert_eq!(refusal.title, "Couldn't start the Test agent session");
            assert!(refusal.detail.contains("Test agent"), "{}", refusal.detail);
            assert_eq!(refusal.hint, None);
        }
    }

    fn context() -> SpawnContext<'static> {
        SpawnContext {
            has_prompt_injector: false,
            conversation_id: None,
            resume_conversation: None,
            add_dirs: &[],
            hook_args: &[],
        }
    }

    #[test]
    fn a_plugin_without_hooks_plans_nothing() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let good = values(&[
            ("mode", text("slow")),
            ("sandbox", OptionValue::Bool(true)),
            ("profile", OptionValue::Null),
        ]);
        let shim = HookShim {
            tracer_exe: Path::new("C:/rt/binaries/rt-tracer.exe"),
            session_id: "s-1",
            config_dir: Path::new("C:/rt/config"),
            agent_version: None,
        };
        assert_eq!(plugin.hook_plan(&good, &shim), Ok(HookPlan::default()));
    }

    #[test]
    fn validate_fills_defaults_and_drops_hidden() {
        assert_eq!(
            validate(&DESCRIPTOR, &OptionValues::new()),
            Ok(values(&[
                ("mode", text("fast")),
                ("profile", OptionValue::Null),
                ("sandbox", OptionValue::Bool(false)),
            ]))
        );
        let hidden = values(&[
            ("sandbox", OptionValue::Bool(true)),
            ("profile", text("work")),
        ]);
        assert_eq!(
            validate(&DESCRIPTOR, &hidden),
            Ok(values(&[
                ("mode", text("fast")),
                ("sandbox", OptionValue::Bool(true)),
            ]))
        );
    }

    #[test]
    fn validate_refuses_unknown_key() {
        let err = validate(&DESCRIPTOR, &values(&[("colour", text("red"))]))
            .expect_err("an unknown key refuses");
        assert_eq!(err.field, "colour");
        assert!(err.to_string().contains("colour"), "{err}");
    }

    #[test]
    fn validate_refuses_value_outside_choices() {
        for bad in [text("medium"), OptionValue::Null, OptionValue::Bool(true)] {
            let err = validate(&DESCRIPTOR, &values(&[("mode", bad.clone())]))
                .expect_err("a value outside the choices refuses");
            assert_eq!(err.field, "mode", "{bad:?}");
            assert!(err.to_string().contains("mode"), "{err}");
        }
        let err = validate(&DESCRIPTOR, &values(&[("sandbox", text("yes"))]))
            .expect_err("a toggle takes only a bool");
        assert_eq!(err.field, "sandbox");
    }

    /// A descriptor with a provider choice and a profile text field, each
    /// with a chip rule.
    fn chip_descriptor() -> AgentDescriptor {
        let choice = |value: &str, label: &str| protocol::Choice {
            value: value.to_string(),
            label: label.to_string(),
        };
        let mut provider = DESCRIPTOR.fields[0].clone();
        provider.id = "provider".to_string();
        provider.kind = FieldKind::Choice {
            choices: vec![
                choice("anthropic", "Anthropic"),
                choice("deepseek", "DeepSeek"),
            ],
            style: protocol::ChoiceStyle::Segmented,
        };
        let mut profile = DESCRIPTOR.fields[0].clone();
        profile.id = "profile".to_string();
        profile.kind = FieldKind::Text { placeholder: None };
        let rule = |field: &str, hide_when: OptionValue, tip: &str| protocol::ChipRule {
            field: field.to_string(),
            hide_when,
            tip: tip.to_string(),
        };
        AgentDescriptor {
            fields: vec![provider, profile],
            chips: vec![
                rule("provider", text("anthropic"), "Runs on another provider"),
                rule("profile", text(""), "Profile"),
            ],
            ..DESCRIPTOR.clone()
        }
    }

    #[test]
    fn session_chips_show_the_choice_label_and_tip() {
        assert_eq!(
            session_chips(
                &chip_descriptor(),
                &values(&[("provider", text("deepseek"))])
            ),
            vec![SessionChip {
                text: "DeepSeek".to_string(),
                tip: Some("Runs on another provider".to_string()),
            }]
        );
    }

    #[test]
    fn session_chips_hide_a_value_in_hide_when() {
        let descriptor = chip_descriptor();
        for options in [
            values(&[("provider", text("anthropic")), ("profile", text(""))]),
            values(&[
                ("provider", OptionValue::Null),
                ("profile", OptionValue::Null),
            ]),
            OptionValues::new(),
        ] {
            assert_eq!(
                session_chips(&descriptor, &options),
                Vec::<SessionChip>::new(),
                "{options:?}"
            );
        }
    }

    #[test]
    fn session_chips_fall_back_to_the_raw_value() {
        assert_eq!(
            session_chips(
                &chip_descriptor(),
                &values(&[("provider", text("mistral")), ("profile", text("work"))])
            ),
            vec![
                SessionChip {
                    text: "mistral".to_string(),
                    tip: Some("Runs on another provider".to_string()),
                },
                SessionChip {
                    text: "work".to_string(),
                    tip: Some("Profile".to_string()),
                },
            ]
        );
    }

    #[test]
    fn adapter_refuses_options_that_do_not_decode() {
        let plugin: &dyn AgentPlugin = &TestAgent::default();
        let good = values(&[
            ("mode", text("slow")),
            ("sandbox", OptionValue::Bool(true)),
            ("profile", OptionValue::Null),
        ]);
        assert_eq!(
            plugin.interactive_args(&good, &context(), &[], None),
            Ok(vec!["slow".to_string(), "true".to_string()])
        );
        assert_eq!(plugin.headless_args(&good, &context(), &[], "hi"), Ok(None));
        let bad = values(&[("mode", text("slow")), ("sandbox", text("yes"))]);
        let err = plugin
            .interactive_args(&bad, &context(), &[], None)
            .expect_err("options that do not decode refuse the spawn");
        assert!(err.to_string().contains("Test agent"), "{err}");
        plugin
            .headless_args(&bad, &context(), &[], "hi")
            .expect_err("options that do not decode refuse a headless spawn");
    }

    #[test]
    fn option_value_round_trips_untagged() {
        let map = values(&[
            ("a", OptionValue::Bool(true)),
            ("b", text("x")),
            ("c", OptionValue::Null),
        ]);
        let json = serde_json::to_string(&map).expect("option values serialize");
        assert_eq!(json, r#"{"a":true,"b":"x","c":null}"#);
        let back: OptionValues = serde_json::from_str(&json).expect("option values parse");
        assert_eq!(back, map);
    }

    fn member(name: &str, path: &str) -> SessionMember {
        SessionMember {
            repo_id: format!("id-{name}"),
            repo_name: name.to_string(),
            branch: "main".to_string(),
            worktree_path: path.to_string(),
            start_sha: None,
        }
    }

    #[test]
    fn workspace_prelude_names_the_instruction_files() {
        let files = ["CLAUDE.md", "AGENTS.md"];
        let two = [member("a", "X:/wt/a"), member("longer", "X:/wt/longer")];
        assert_eq!(
            workspace_prelude(&two, &files).as_deref(),
            Some(
                "Workspace member paths for this session (use these for cross-repo file access, \
                 as they override any absolute paths referenced in CLAUDE.md / AGENTS.md): a: \
                 X:/wt/a; longer: X:/wt/longer"
            )
        );
        assert_eq!(workspace_prelude(&two[..1], &files), None);
    }

    #[test]
    fn activity_reader_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &Bare;
        let source = ActivitySource {
            folder: PathBuf::from(r"D:\proj"),
            conversation_id: "abc".to_string(),
            rows: ResolvedRows::default(),
            process_started_at: None,
        };

        assert!(plugin.activity_reader(&source).is_none());
    }

    #[test]
    fn accounts_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &Bare;
        let cfg = AccountsConfig::new(PathBuf::from(r"D:\accounts"));

        assert!(Agent::accounts(&Bare, &cfg).is_none());
        assert!(plugin.accounts(&cfg).is_none());
    }

    #[test]
    fn summarizer_defaults_to_none() {
        let plugin: &dyn AgentPlugin = &Bare;
        let read_env = |_: &str| Some("set".to_owned());
        let request = SummarizerRequest {
            schema: r#"{"type":"object"}"#,
            read_env: &read_env,
        };

        assert!(plugin.summarizer(&request).is_none());
    }
}
