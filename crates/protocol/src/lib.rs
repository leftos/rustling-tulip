//! Wire protocol between the rustling-tulip daemon and its clients.
//!
//! All messages are JSON-encoded. Both directions are tagged enums (`type` field)
//! so that adding a new variant is backward-compatible: older peers either match a
//! known variant or surface an `Error` for the unknown one.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

pub mod env_rows;
pub mod error_codes;

mod plan;
pub use plan::*;

include!(concat!(env!("OUT_DIR"), "/protocol_version.rs"));

/// The version this build reports to the other side of a connection: the
/// daemon sends it as `Welcome.build_version`, a client as
/// `Hello.client_version`. Every crate in the workspace shares the version, so
/// this is the one string both sides of a connection compare.
pub const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");

/// `Welcome.features` entry: the daemon keeps a per-agent launch command
/// ([`ClientMessage::SetAgentCommand`], [`DaemonMessage::AgentCommands`]). A
/// client offers the launch-command rows only when the connected daemon lists
/// it.
pub const FEATURE_AGENT_COMMANDS: &str = "agent_commands";

/// `Welcome.features` entry: the daemon pairs tailnet devices — an unpaired
/// device asks ([`ClientMessage::DevicePairRequest`]), the owner's local
/// client approves ([`ClientMessage::ApproveDevice`]), and the device redeems
/// a one-time code for its token ([`DaemonMessage::DeviceToken`]). A client
/// offers the pairing flow only when the connected daemon lists it.
pub const FEATURE_DEVICE_PAIRING: &str = "device_pairing";

/// `Welcome.features` entry: blocking a device ([`ClientMessage::RevokeDevice`])
/// or forgetting it ([`ClientMessage::ForgetDevice`]) ends its live tailnet
/// connections at once, a block holds until the device is forgotten, and
/// [`DeviceInfo::connected`] counts each device's live connections. A client
/// offers Block only when the connected daemon lists it.
pub const FEATURE_DEVICE_BLOCK: &str = "device_block";

/// `Welcome.features` entry: the daemon names itself with a stable id
/// (`Welcome.daemon_id`), kept across restarts, so a client can tell two
/// connections to the same daemon apart from connections to two daemons.
pub const FEATURE_DAEMON_ID: &str = "daemon_id";

/// `Welcome.features` entry: the daemon follows a file it can read for a
/// session ([`ClientMessage::TailFile`], [`DaemonMessage::FileTail`],
/// [`ClientMessage::UntailFile`]). A client offers a tail only when the
/// connected daemon lists it.
pub const FEATURE_FILE_TAIL: &str = "file_tail";

/// `Welcome.features` entry: the daemon's log filter is reloadable at runtime
/// ([`ClientMessage::SetDetailedLogging`], [`DaemonMessage::DetailedLogging`]).
/// A client offers the Detailed logging switch only when the connected daemon
/// lists it.
pub const FEATURE_DETAILED_LOGGING: &str = "detailed_logging";

/// `Welcome.features` entry: the daemon sends a folder of a repo or worktree
/// as one archive ([`ClientMessage::FetchFolder`]) and says what a path
/// names ([`ClientMessage::StatPath`]). A client offers a folder fetch only
/// when the connected daemon lists it.
pub const FEATURE_FOLDER_FETCH: &str = "folder_fetch";

/// `Welcome.features` entry: the daemon answers [`ClientMessage::StatPaths`]
/// with one [`DaemonMessage::PathStats`]. A client sends it only when the
/// connected daemon lists it.
pub const FEATURE_STAT_BATCH: &str = "stat_batch";

/// The most targets one [`ClientMessage::StatPaths`] is answered for: a
/// request naming more answers every entry [`PathKind::Missing`].
pub const MAX_STAT_TARGETS: usize = 64;

/// `Welcome.features` entry: the daemon lists the folders a session's link
/// paths may lie in ([`ClientMessage::ListSessionFolders`]) and serves
/// `FetchFile`, `FetchFolder` and `StatPath` from every git worktree of a
/// registered repo. A client asks only when the connected daemon lists it.
pub const FEATURE_SESSION_FOLDERS: &str = "session_folders";

/// `Welcome.features` entry: the host serves
/// [`ClientMessage::FetchHostFile`], [`ClientMessage::FetchHostFolder`] and
/// [`ClientMessage::StatHostPath`]: any absolute path its user can read. A
/// client sends them only when the connected daemon lists it.
pub const FEATURE_HOST_PATHS: &str = "host_paths";

/// `Welcome.features` entry: the host answers [`ClientMessage::GetHostInfo`]
/// with its OS, home folder and roots, and lists any folder its user can
/// read by its absolute host path ([`ClientMessage::ListDir`]). A client
/// sends them only when the connected daemon lists it.
pub const FEATURE_HOST_BROWSE: &str = "host_browse";

/// `Welcome.features` entry: the daemon keeps a default shell for plain-shell
/// sessions and for the shell that hosts an interactive agent
/// ([`ClientMessage::SetDefaultShell`], [`DaemonMessage::DefaultShell`]) and
/// lists the shells its host has ([`ClientMessage::ListShellChoices`],
/// [`DaemonMessage::ShellChoices`]). A client offers the Default shell row
/// only when the connected daemon lists it.
pub const FEATURE_DEFAULT_SHELL: &str = "default_shell";

/// `Welcome.features` entry: the daemon keeps a host setting for how a
/// session's finished subagents are listed
/// ([`ClientMessage::SetSubagentListing`], [`DaemonMessage::SubagentListing`]).
/// A client offers the Finished subagents rows only when the connected daemon
/// lists it.
pub const FEATURE_SUBAGENT_LISTING: &str = "subagent_listing";

/// `Welcome.features` entry: the daemon reads, installs and removes its hooks
/// in an agent's user settings file ([`ClientMessage::GetAgentUserHooks`],
/// [`ClientMessage::SetAgentUserHooks`], [`DaemonMessage::AgentUserHooks`]),
/// so a session the user starts by hand reports too. A client offers the
/// Hooks switch only when the connected daemon lists it.
pub const FEATURE_AGENT_USER_HOOKS: &str = "agent_user_hooks";
/// `Welcome.features` entry: the daemon answers [`ClientMessage::ListAccounts`]
/// with [`DaemonMessage::Accounts`] and may broadcast
/// [`DaemonMessage::AccountsUpdated`]. A client asks for the accounts only
/// when the connected daemon lists it.
pub const FEATURE_ACCOUNTS: &str = "accounts";

/// `Welcome.features` entry: the daemon answers [`ClientMessage::GetCosts`]
/// with [`DaemonMessage::Costs`]. Listed exactly where [`FEATURE_ACCOUNTS`]
/// is. A client shows the costs only when the connected daemon lists it.
pub const FEATURE_COSTS: &str = "costs";

/// `Welcome.features` entry: the daemon broadcasts
/// [`DaemonMessage::AccountEvent`] when something happens to the host's
/// accounts that a client may tell the user of, such as a switch.
pub const FEATURE_ACCOUNT_EVENTS: &str = "account_events";

/// `Welcome.features` entry: the host takes
/// [`ClientMessage::SetAccountMaySpendCredits`] and sends
/// `AccountSnapshot.prepaid` and `may_spend_credits`.
pub const FEATURE_ACCOUNT_SPEND_CREDITS: &str = "account_spend_credits";

/// `Welcome.features` entry: the daemon pushes [`DaemonMessage::GateState`]
/// and answers [`ClientMessage::SetGateSlotCount`] and
/// [`ClientMessage::GateHistory`]. A client shows the Gates view only when
/// the connected daemon lists it.
pub const FEATURE_GATE_STATE: &str = "gate_state";

/// `Welcome.features` entry: the daemon answers [`ClientMessage::WatchPerf`]
/// and sends a subscribed connection one [`DaemonMessage::Perf`] sample per
/// interval. A client shows the performance monitor only when the connected
/// daemon lists it.
pub const FEATURE_PERF_MONITOR: &str = "perf_monitor";

/// `Welcome.features` entry: the daemon answers
/// [`ClientMessage::ListHostLayouts`] with [`DaemonMessage::HostLayouts`],
/// listing its own hostname and every other client's non-empty layout on it.
/// A client asks a host for its layouts only when the host's daemon lists it.
pub const FEATURE_HOST_LAYOUTS: &str = "host_layouts";

/// `Welcome.features` entry: the daemon watches the dispatch tool's live-run
/// folder and sends [`DaemonMessage::DispatchRuns`],
/// [`DaemonMessage::DispatchRunUpdated`] and
/// [`DaemonMessage::DispatchRunRemoved`]. A client draws dispatch runs only
/// when the connected daemon lists it.
pub const FEATURE_DISPATCH_RUNS: &str = "dispatch_runs";

/// `Welcome.features` entry: the daemon sends relay pushes to `apns` and
/// `fcm` subscriptions ([`PushRegistration`]). A daemon lists it once it sends relay pushes.
pub const FEATURE_RELAY_PUSH: &str = "relay_push";

/// `Welcome.features` entry: the daemon answers a local
/// [`ClientMessage::SendFallbackPush`] by sending every phone registered for
/// relay push one push its notification extension cannot open.
pub const FEATURE_FALLBACK_PUSH: &str = "fallback_push";

/// `Welcome.features` entry: the daemon saves a file a client sends into a
/// session's folder ([`ClientMessage::UploadFile`]).
pub const FEATURE_UPLOAD_FILE: &str = "upload_file";

/// `Welcome.features` entry: the daemon records whether its owner is at the
/// desk from [`ClientMessage::ReportPresence`], and while one live connection
/// reports `active` it holds a push to a subscription whose `hold_at_desk` is
/// on: a Needs you push arrives when the owner leaves, if the session still
/// needs the user, and a Finished push is dropped. A client sends a report
/// only to a daemon that lists it.
pub const FEATURE_CLIENT_PRESENCE: &str = "client_presence";

/// `Welcome.features` entry: the daemon accepts the typed answers
/// [`PromptChoice::TypeSomething`] and [`PromptChoice::DenyWithText`] in
/// [`ClientMessage::AnswerPrompt`]. A client offers a typed answer only when
/// the connected daemon lists it.
pub const FEATURE_TYPED_PROMPT_ANSWERS: &str = "typed_prompt_answers";

/// `Welcome.features` entry: the daemon pulls the draft in a session's
/// terminal prompt box into the chat ([`ClientMessage::ChatPullDraft`],
/// answered with [`DaemonMessage::ChatDraft`]) and sends it as it stands
/// ([`ClientMessage::ChatSendDraft`]). A client offers Pull only on a host
/// that lists it.
pub const FEATURE_CHAT_DRAFT: &str = "chat_draft";

/// `Welcome.features` entry: the daemon clears the draft in a session's
/// terminal prompt box ([`ClientMessage::ChatClearDraft`]). A client offers
/// Clear only on a host that lists it.
pub const FEATURE_CHAT_CLEAR_DRAFT: &str = "chat_clear_draft";

/// `Welcome.features` entry: the daemon searches a session's folder for the
/// files a chat composer's `@` mention names ([`ClientMessage::SearchFiles`],
/// answered with [`DaemonMessage::FileMatches`]). A client offers its mention
/// popup only on a host that lists it.
pub const FEATURE_FILE_SEARCH: &str = "file_search";

/// `Welcome.features` entry: the daemon lists the commands and skills a
/// session's agent can invoke, for a chat composer's `/` catalog
/// ([`ClientMessage::ListCatalog`], answered with [`DaemonMessage::Catalog`]).
/// A client offers its `/` catalog only on a host that lists it.
pub const FEATURE_CHAT_CATALOG: &str = "chat_catalog";

/// `Welcome.features` entry: the daemon answers [`ClientMessage::GetToolResult`]
/// with a tool result's whole text from the session's transcript
/// ([`DaemonMessage::ToolResult`]). A client offers to show the rest of a
/// cut tool result only on a host that lists it.
pub const FEATURE_CHAT_TOOL_RESULT: &str = "chat_tool_result";

/// `Welcome.features` entry: the daemon tells a session's chat loaders which
/// model the session's main agent answers with ([`DaemonMessage::ChatModel`]).
pub const FEATURE_CHAT_MODEL: &str = "chat_model";

/// `Welcome.features` entry: the daemon detects Linear issue identifiers in
/// terminal text: it sends [`DaemonMessage::LinearContext`] at connect and
/// again whenever any of it changes, and answers
/// [`ClientMessage::GetLinearIssues`] with [`DaemonMessage::LinearIssues`].
/// A client detects Linear issues only on a host that lists it.
pub const FEATURE_LINEAR_LINKS: &str = "linear_links";

/// `Welcome.features` entry: the daemon keeps a Linear API key in its secret
/// store and an on/off switch for Linear: it takes
/// [`ClientMessage::SetLinearKey`], [`ClientMessage::SetLinearEnabled`] and
/// [`ClientMessage::TestLinear`], and sends [`DaemonMessage::LinearStatus`] at
/// connect and whenever any of it changes. A client offers its Linear
/// settings page only on a host that lists it.
pub const FEATURE_LINEAR_SETTINGS: &str = "linear_settings";

/// `Welcome.features` entry: the daemon serves the Plan board to a client
/// that sends [`ClientMessage::WatchPlan`]: it sends
/// [`DaemonMessage::PlanBoard`] at subscribe and on each change, and takes
/// [`ClientMessage::GetPlanBacklog`], [`ClientMessage::GetPlanIssue`] and
/// [`ClientMessage::SetRepoLinearTeam`]. A client offers its Plan tab only on
/// a host that lists it.
pub const FEATURE_PLAN_BOARD: &str = "plan_board";

/// `Welcome.features` entry: the daemon resumes a session from one
/// [`ClientMessage::ResumeSession`], choosing by the session's state how. A
/// client talking to a daemon without it sends the older recipe:
/// [`ClientMessage::DuplicateSession`] with `carry_busy_excluded` and
/// `same_checkout` for a parked or stopped session, and
/// [`ClientMessage::ResumeAbandoned`] for an abandoned one.
pub const FEATURE_RESUME_SESSION: &str = "resume_session";

/// `Welcome.features` entry: the daemon launches a repo's or workspace's last
/// spawn config from one [`ClientMessage::LaunchLast`].
pub const FEATURE_LAUNCH_LAST: &str = "launch_last";

/// `Welcome.features` entry: the daemon starts an interactive session in a
/// repo or workspace from one [`ClientMessage::NewSession`].
pub const FEATURE_NEW_SESSION: &str = "new_session";

/// `Welcome.features` entry: the daemon reads [`SpawnRequest::extra_args`],
/// passes them to an interactive agent spawn and saves them in its
/// [`SpawnConfig`]. A daemon without it drops the field unread, so a client
/// sends no extra arguments to it.
pub const FEATURE_SPAWN_EXTRA_ARGS: &str = "spawn_extra_args";

/// `Welcome.features` entry: the daemon answers a [`ClientMessage::LaunchPreset`]
/// whose `job_id` names a job it still holds a snapshot of with that job's latest
/// [`DaemonMessage::PresetLaunchJobUpdated`], to the sender only, and starts no
/// second job, so a client may resend an unanswered launch with its job id.
pub const FEATURE_PRESET_JOB_REPEAT: &str = "preset_job_repeat";

/// `Welcome.features` entry: the daemon answers [`ClientMessage::RemoteUpdate`]:
/// it updates itself to the newest release, or says why it cannot.
pub const FEATURE_REMOTE_UPDATE: &str = "remote_update";

/// What a daemon's `AuthFailed.reason` starts with when the client's `Hello`
/// shares no protocol version with it. Clients of older releases match on
/// it to tell a host that moved past their protocol, so the text never
/// changes.
pub const NO_COMMON_PROTOCOL_REASON: &str = "no compatible protocol version";

/// `Welcome.features` entry: the daemon tells its connected clients to update
/// themselves ([`ClientMessage::UpdateConnectedClients`]).
pub const FEATURE_CLIENT_UPDATE: &str = "client_update";

/// `Welcome.features` entry: the daemon accepts
/// [`ClientMessage::UpdateConnectedClients`] from a paired tailnet device, not
/// only from this PC. Always listed together with [`FEATURE_CLIENT_UPDATE`].
pub const FEATURE_CLIENT_UPDATE_REMOTE: &str = "client_update_remote";

/// The `requested_by` a daemon sends for a request from its own PC.
pub const THIS_PC_REQUESTER: &str = "a connection on this PC";

/// The `requested_by` a daemon sends for a request from an SSH client.
pub const SSH_REQUESTER: &str = "an SSH client";

/// `Hello.client_features` entry: this client updates itself when a host asks
/// it to ([`DaemonMessage::UpdateYourself`]).
pub const CLIENT_FEATURE_UPDATE_YOURSELF: &str = "update_yourself";

/// The most file bytes one [`ClientMessage::UploadFile`] carries, checked by
/// the client before sending and by the daemon.
pub const UPLOAD_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The most bytes of a tool result a [`DaemonMessage::ToolResult`]'s `text`
/// keeps: a longer result is cut at a character boundary and closed with a
/// line saying how much it left out, "… N more lines" or, for text of one
/// line, "… N more characters", with `truncated` set.
pub const TOOL_RESULT_FULL_CAP: usize = 1_048_576;

/// The [`DaemonMessage::DevicePairFailed`] reason a tailnet connection gets
/// right after `Welcome` when its `Hello` carried no valid device token: the
/// connection stays open as a pairing connection. The daemon also answers it
/// to anything such a connection sends but its own pairing steps.
pub const DEVICE_NOT_APPROVED: &str = "device not approved";

fn default_true() -> bool {
    true
}

/// The id an agent plugin registers under, such as `"claude"`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AgentId(pub String);

/// The agent a spawn runs and the options it runs with. A plain shell has
/// none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSelection {
    pub agent: AgentId,
    /// Values keyed by the agent's [`OptionField::id`]s.
    pub options: OptionValues,
}

/// A chip a session shows for one of its agent's options, evaluated by the
/// daemon from the descriptor's [`ChipRule`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionChip {
    /// The chip's text: the label of the choice the option holds, else the
    /// option's value.
    pub text: String,
    /// The chip's tooltip.
    pub tip: Option<String>,
}

/// One value of an agent's option: a toggle's state, a choice's or text
/// field's text, or no value (the field's "CLI default").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Text(String),
    Null,
}

/// An agent's options, keyed by [`OptionField::id`].
pub type OptionValues = std::collections::BTreeMap<String, OptionValue>;

/// What an agent plugin tells the app about itself: its names, its look, what
/// it can do and the option schema its spawns take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDescriptor {
    pub id: AgentId,
    /// The name people read, such as "Claude".
    pub label: String,
    /// The runtime chip's text and the selector part, such as "claude".
    pub tag: String,
    pub accent: AccentToken,
    pub shift_enter: ShiftEnter,
    /// What a paste with no text on the clipboard sends, so the agent pastes its host's clipboard image.
    #[serde(default)]
    pub image_paste: ImagePaste,
    pub caps: AgentCaps,
    pub texts: AgentTexts,
    pub fields: Vec<OptionField>,
    pub chips: Vec<ChipRule>,
    /// How the agent's terminal title reads as a session name; empty rules
    /// use the title as it stands.
    #[serde(default)]
    pub title: TitleRules,
    /// The runtime icon: SVG markup drawn in its own colours; none draws the generic shell glyph.
    #[serde(default)]
    pub icon: Option<String>,
    /// The choice that runs the agent with its permission prompts bypassed; a saved or received
    /// `dangerously_skip_permissions: true` becomes it. `None` when the agent has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bypass: Option<BypassChoice>,
}

impl AgentDescriptor {
    /// Whether `options` hold the agent's bypass choice.
    ///
    /// Args:
    ///     options: The agent's option values.
    ///
    /// Returns:
    ///     True when the descriptor names a bypass choice and `options` hold it; false otherwise.
    #[must_use]
    pub fn bypasses(&self, options: &OptionValues) -> bool {
        self.bypass.as_ref().is_some_and(|bypass| {
            matches!(options.get(&bypass.field), Some(OptionValue::Text(value)) if *value == bypass.value)
        })
    }

    /// Set the agent's bypass choice in `options`.
    ///
    /// Args:
    ///     options: The agent's option values, changed in place.
    ///
    /// Returns:
    ///     True when it changed the value; false when `options` already held the choice or the
    ///     agent has none.
    pub fn set_bypass(&self, options: &mut OptionValues) -> bool {
        let Some(bypass) = &self.bypass else {
            return false;
        };
        if self.bypasses(options) {
            return false;
        }
        options.insert(
            bypass.field.clone(),
            OptionValue::Text(bypass.value.clone()),
        );
        true
    }

    /// Clear the agent's bypass choice from `options`.
    ///
    /// Args:
    ///     options: The agent's option values, changed in place.
    ///
    /// Returns:
    ///     True when `options` held the bypass choice and its field was removed; false when they
    ///     did not or the agent has none.
    pub fn clear_bypass(&self, options: &mut OptionValues) -> bool {
        let Some(bypass) = &self.bypass else {
            return false;
        };
        if !self.bypasses(options) {
            return false;
        }
        options.remove(&bypass.field);
        true
    }
}

/// Fold the deprecated trusted flag into the agent's bypass choice.
///
/// A true flag sets the descriptor's bypass choice in the agent's options; the flag then becomes
/// whether the options hold that choice. A plain shell, a missing descriptor or one for another
/// agent, or a descriptor with no bypass choice ends with the flag false and the options untouched.
///
/// Args:
///     flag: The saved or received `dangerously_skip_permissions`, rewritten in place.
///     mode: The spawn's mode.
///     agent: The spawn's agent and options.
///     descriptor: The descriptor of the agent's plugin, when the host has it.
///
/// Returns:
///     True when the flag or the options changed.
pub fn fold_trusted(
    flag: &mut bool,
    mode: SessionMode,
    agent: Option<&mut AgentSelection>,
    descriptor: Option<&AgentDescriptor>,
) -> bool {
    let before = *flag;
    let mut options_changed = false;
    let bypasses = match (agent, descriptor) {
        (Some(selection), Some(descriptor))
            if mode != SessionMode::PlainShell && descriptor.id == selection.agent =>
        {
            if before {
                options_changed = descriptor.set_bypass(&mut selection.options);
            }
            descriptor.bypasses(&selection.options)
        }
        _ => false,
    };
    *flag = bypasses;
    options_changed || before != bypasses
}

/// What an agent paints into its terminal title besides a name: a leading
/// status glyph, and a placeholder it shows when it has no name to give.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleRules {
    /// The glyphs that may lead the title, each followed by whitespace.
    #[serde(default)]
    pub glyphs: Vec<CharRange>,
    /// The title the agent shows when it names nothing.
    #[serde(default)]
    pub placeholder: Option<String>,
}

/// An inclusive range of characters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharRange {
    pub first: char,
    pub last: char,
}

impl CharRange {
    /// Whether `c` lies in the range, both ends included.
    #[must_use]
    pub fn contains(&self, c: char) -> bool {
        (self.first..=self.last).contains(&c)
    }
}

/// The palette colour an agent's runtime chip uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentToken {
    Default,
    Claude,
    /// An accent from a newer peer; drawn as [`AccentToken::Default`].
    #[serde(other)]
    Unknown,
}

/// When the daemon holds the host awake.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepAwakeMode {
    /// Never: the machine sleeps on its own timer.
    Off,
    /// While a session is busy: working (a plain shell while it prints
    /// output), waiting on the user, spawning, or idle with background work.
    /// A session marked "Don't count as busy" never counts.
    #[default]
    WhenBusy,
    /// While any session has a live child.
    Always,
    /// A mode from a newer peer; a daemon refuses it in a request.
    #[serde(other)]
    Unknown,
}

/// One agent's launch command as the host stores it: blank fields mean the
/// plugin's own program and no extra arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCommandEntry {
    pub agent: AgentId,
    /// The program that replaces the agent's own; blank for the default.
    #[serde(default)]
    pub program: String,
    /// Extra arguments after the agent's own argv, as the user typed them.
    #[serde(default)]
    pub args: String,
    /// The environment variable that overrides the program on this host
    /// (such as `RUSTLING_TULIP_CLAUDE`), when it is set; the program field
    /// then has no effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_env: Option<String>,
}

/// The host's default shell as `state.json` stores it: a choice id from
/// [`DaemonMessage::ShellChoices`] (`pwsh`, `git-bash`, `custom`, ...) and,
/// for `custom` only, the command line to run. No stored value, or an id the
/// daemon does not know, means Automatic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultShell {
    pub id: String,
    /// The custom command line, split with shell words; `None` for any id
    /// other than `custom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// How a session's finished subagents are listed, as `state.json` stores it:
/// how many are kept at most, and how long each stays. The daemon clamps both
/// on every save: a cap of at most 50, and a window of 1 to 1440 minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentListing {
    /// How many finished subagents one session lists at most, the most
    /// recently finished first, 0 to 50. Running subagents always show. 5
    /// when unset.
    pub finished_cap: u32,
    /// How many minutes a finished subagent stays listed past its finish, 1 to
    /// 1440. `None` (the default) lists it while it ended after the host's
    /// newest typed prompt and after its agent process's start; a number
    /// replaces the typed-prompt rule with `finished_at` plus its minutes, and
    /// still drops one that finished before the process started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_minutes: Option<u32>,
}

impl Default for SubagentListing {
    fn default() -> Self {
        Self {
            finished_cap: 5,
            keep_minutes: None,
        }
    }
}

/// How far an agent's user settings file holds the daemon's hooks, as
/// [`DaemonMessage::AgentUserHooks`] reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserHooksWire {
    /// No event holds the daemon's entry.
    Off,
    /// Every event holds the daemon's entry, running the current hook shim.
    On,
    /// Some events hold the daemon's entry, some none.
    Partial,
    /// Every event holds the daemon's entry, and some run another shim path.
    Stale,
    /// This daemon does not edit the agent's user settings: the agent has no
    /// user-hook support, it is unknown, or the daemon is elevated.
    #[default]
    Unsupported,
    /// A state a newer daemon reports that this build does not know.
    #[serde(other)]
    Unknown,
}

/// One entry of the host's default-shell choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellChoice {
    /// The id a [`ClientMessage::SetDefaultShell`] carries (`auto`, `pwsh`,
    /// `git-bash`, `custom`, ...).
    #[serde(default)]
    pub id: String,
    /// The name the daemon gives the choice, such as "PowerShell 7".
    #[serde(default)]
    pub label: String,
    /// Whether the host has the shell; Automatic and Custom always do.
    #[serde(default)]
    pub available: bool,
    /// The program the choice runs, when found; for Automatic, the shell it
    /// resolves to now. `None` for Custom and for a shell not found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Whether an interactive agent is typed into this shell; when false, an
    /// agent spawns on its own instead.
    #[serde(default)]
    pub hosts_agents: bool,
}

/// The bytes Shift+Enter sends to an agent's terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShiftEnter {
    /// A backslash then a carriage return.
    BackslashCr,
    /// A line feed.
    Lf,
    #[serde(other)]
    Unknown,
}

/// The key an agent binds to pasting an image from its host's clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImagePaste {
    /// Ctrl+V (`0x16`).
    #[default]
    CtrlV,
    /// Alt+V (`ESC v`).
    AltV,
    #[serde(other)]
    Unknown,
}

/// What an agent can do beyond an interactive spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent capability the client reads by name"
)]
pub struct AgentCaps {
    pub headless: bool,
    pub resume: bool,
    pub extra_folders: bool,
    pub shell_resume: bool,
    /// The agent can install the daemon's hooks in its user settings file,
    /// so a session the user starts by hand reports too.
    #[serde(default)]
    pub user_hooks: bool,
}

/// Agent-specific wording the client shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTexts {
    /// The recover dialog's label for resuming in a shell.
    pub shell_resume_label: String,
    /// The recover dialog's note for an entry with no conversation.
    pub no_conversation: String,
}

/// One option an agent's spawns take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionField {
    pub id: String,
    pub label: String,
    pub help: Option<String>,
    pub kind: FieldKind,
    pub default: OptionValue,
    /// On the agent's Settings page; its value is the spawn dialog's default.
    pub settings: bool,
    pub spawn: SpawnPlacement,
    /// Deprecated: always false; older clients require it.
    #[serde(default)]
    pub locked_when_trusted: bool,
    pub when: Vec<FieldRule>,
}

/// The kind of value an [`OptionField`] holds and how it is edited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldKind {
    Toggle,
    Choice {
        choices: Vec<Choice>,
        style: ChoiceStyle,
    },
    Text {
        placeholder: Option<String>,
    },
    Model {
        placeholder: Option<String>,
        suggestions: Vec<String>,
    },
    /// A kind from a newer peer.
    #[serde(other)]
    Unknown,
}

/// One choice of a [`FieldKind::Choice`] field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// The [`OptionValue::Text`] the choice stores.
    pub value: String,
    pub label: String,
}

/// The choice of one of an agent's fields that runs it with its permission prompts bypassed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BypassChoice {
    /// The [`OptionField::id`] of a choice field.
    pub field: String,
    /// The [`Choice::value`] that bypasses the prompts.
    pub value: String,
}

/// How a [`FieldKind::Choice`] field is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceStyle {
    Segmented,
    Dropdown,
    #[serde(other)]
    Unknown,
}

/// Where the spawn dialog shows an [`OptionField`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnPlacement {
    Main,
    Advanced,
    Hidden,
    #[serde(other)]
    Unknown,
}

/// A change to a field while another field holds a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRule {
    pub if_field: String,
    pub equals: OptionValue,
    pub then: FieldOverride,
}

/// What a [`FieldRule`] changes; each `None` leaves the field as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldOverride {
    pub hidden: Option<bool>,
    pub placeholder: Option<String>,
    pub suggestions: Option<Vec<String>>,
}

/// A chip a session shows for one of its options, unless the option holds
/// `hide_when`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChipRule {
    pub field: String,
    pub hide_when: OptionValue,
    pub tip: String,
}

/// The `daemon.json` discovery file written by the daemon on startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonHandshake {
    pub protocol_version: u32,
    pub port: u16,
    pub auth_token: String,
    pub pid: u32,
    /// The protocol versions the daemon speaks. Empty in a `daemon.json`
    /// written by a daemon before protocol 23, meaning only `protocol_version`.
    #[serde(default)]
    pub supported_versions: Vec<u32>,
    /// The daemon's build version (its `CARGO_PKG_VERSION`). Empty in a
    /// `daemon.json` written by a daemon that predates the field, which a
    /// client counts as older than itself.
    #[serde(default)]
    pub build_version: String,
}

impl DaemonHandshake {
    /// The protocol versions the daemon speaks: `supported_versions` when the
    /// daemon wrote it, else the single `protocol_version`.
    #[must_use]
    pub fn supported(&self) -> Vec<u32> {
        if self.supported_versions.is_empty() {
            vec![self.protocol_version]
        } else {
            self.supported_versions.clone()
        }
    }
}

// ---------------------------------------------------------------------------
// Domain types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AppearanceOverrides {
    /// Sidebar row + pane accent color. `None` inherits from the next
    /// appearance level.
    #[serde(default)]
    pub accent_color: Option<String>,
    /// Background color for xterm's canvas.
    #[serde(default)]
    pub terminal_background_color: Option<String>,
    /// Background color for the shell frame/chrome around the terminal.
    #[serde(default)]
    pub terminal_frame_color: Option<String>,
    /// Terminal font family. `None` inherits the next level's family.
    #[serde(default)]
    pub terminal_font_family: Option<String>,
    /// Terminal font size in px.
    #[serde(default)]
    pub terminal_font_size: Option<u16>,
    /// The older bold switch: `Some(true)` reads as weight 700 while
    /// [`Self::terminal_font_weight`] is unset. Clients no longer set it.
    #[serde(default)]
    pub terminal_font_bold: Option<bool>,
    /// The weight normal terminal text draws at, one of
    /// [`TERMINAL_FONT_WEIGHTS`]. `None` inherits the next level's weight.
    #[serde(default)]
    pub terminal_font_weight: Option<u16>,
    /// The width in px of the frame band round the terminal, within
    /// [`TERMINAL_FRAME_WIDTHS`]. `None` inherits the next level's width.
    #[serde(default)]
    pub terminal_frame_width: Option<u16>,
}

/// The terminal font sizes an appearance level may set, in px.
pub const TERMINAL_FONT_SIZES: std::ops::RangeInclusive<u16> = 8..=32;

/// The terminal frame widths an appearance level may set, in whole px; 0
/// draws no band.
pub const TERMINAL_FRAME_WIDTHS: std::ops::RangeInclusive<u16> = 0..=6;

/// The terminal font weights an appearance level may set: Regular, Medium,
/// `SemiBold` and Bold.
pub const TERMINAL_FONT_WEIGHTS: [u16; 4] = [400, 500, 600, 700];

/// Why an appearance cannot be stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppearanceError {
    /// `field` holds `value`, which is not `#RRGGBB`.
    #[error("{field} must use #RRGGBB format")]
    Color { field: &'static str, value: String },
    /// The font size is outside [`TERMINAL_FONT_SIZES`].
    #[error(
        "terminal font size must be between {} and {}",
        TERMINAL_FONT_SIZES.start(),
        TERMINAL_FONT_SIZES.end()
    )]
    FontSize(u16),
    /// The frame width is outside [`TERMINAL_FRAME_WIDTHS`].
    #[error(
        "terminal frame width must be between {} and {}",
        TERMINAL_FRAME_WIDTHS.start(),
        TERMINAL_FRAME_WIDTHS.end()
    )]
    FrameWidth(u16),
}

impl AppearanceOverrides {
    /// This appearance as it is stored: colours lowercase `#rrggbb`, a
    /// blank colour or family unset, the family trimmed, a weight outside
    /// [`TERMINAL_FONT_WEIGHTS`] unset.
    ///
    /// # Errors
    ///
    /// A colour that is not `#RRGGBB` (surrounding space ignored), a font
    /// size outside [`TERMINAL_FONT_SIZES`], or a frame width outside
    /// [`TERMINAL_FRAME_WIDTHS`].
    pub fn normalized(&self) -> Result<Self, AppearanceError> {
        let accent_color = normalized_color(self.accent_color.as_deref(), "accent color")?;
        let terminal_background_color = normalized_color(
            self.terminal_background_color.as_deref(),
            "terminal background color",
        )?;
        let terminal_frame_color =
            normalized_color(self.terminal_frame_color.as_deref(), "terminal frame color")?;
        if let Some(size) = self.terminal_font_size
            && !TERMINAL_FONT_SIZES.contains(&size)
        {
            return Err(AppearanceError::FontSize(size));
        }
        if let Some(width) = self.terminal_frame_width
            && !TERMINAL_FRAME_WIDTHS.contains(&width)
        {
            return Err(AppearanceError::FrameWidth(width));
        }
        Ok(Self {
            accent_color,
            terminal_background_color,
            terminal_frame_color,
            terminal_font_family: self.terminal_font_family.as_deref().and_then(|family| {
                let trimmed = family.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }),
            terminal_font_size: self.terminal_font_size,
            terminal_font_bold: self.terminal_font_bold,
            terminal_font_weight: self
                .terminal_font_weight
                .filter(|weight| TERMINAL_FONT_WEIGHTS.contains(weight)),
            terminal_frame_width: self.terminal_frame_width,
        })
    }
}

/// `color` as lowercase `#rrggbb`; blank is unset.
fn normalized_color(
    color: Option<&str>,
    field: &'static str,
) -> Result<Option<String>, AppearanceError> {
    let Some(raw) = color else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.strip_prefix('#') {
        Some(hex) if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(format!("#{}", hex.to_ascii_lowercase())))
        }
        _ => Err(AppearanceError::Color {
            field,
            value: raw.to_owned(),
        }),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub default_branch: Option<String>,
    /// Persistent UI preference: when a session is spawned against this repo,
    /// should the spawn dialog default to creating a worktree (`true`) or to
    /// running the session in the repo's main directory (`false`)? Defaults to
    /// `true` for backwards compatibility with state.json files that don't
    /// carry this field yet.
    #[serde(default = "default_true")]
    pub default_use_worktree: bool,
    /// Whether the folder is a git repository: true when its root holds
    /// `.git` (a folder or a file), so a repo with no commits counts as git.
    /// The daemon sets it when the repo is added and refreshes it before a
    /// client reads the list, so a folder that later gets `git init` turns
    /// into a repo without being added again. Reads `true` when absent, as in
    /// a `state.json` written before the field existed.
    #[serde(default = "default_true")]
    pub is_git: bool,
    /// Appearance defaults inherited by sessions spawned from this repo.
    #[serde(default)]
    pub appearance: AppearanceOverrides,
    /// Last agent spawned against this repo. Drives the spawn-dialog default
    /// so repeated launches don't force the user to re-pick. `None` for repos
    /// that have never been launched (or were last touched before this field
    /// existed, hence the serde default).
    #[serde(default)]
    pub last_agent: Option<AgentId>,
    /// Full spawn config captured from the last successful single-repo spawn
    /// against this repo. Drives "Launch last again" (double-click on the
    /// sidebar row, or the matching context-menu submenu). `None` for repos
    /// that have never been launched. Its `extra_env` carries references,
    /// never secret values.
    #[serde(default)]
    pub last_spawn_config: Option<SpawnConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceEntry {
    pub id: String,
    pub name: String,
    pub member_repo_ids: Vec<String>,
    /// If this workspace mirrors a VS Code `.code-workspace` file, the absolute
    /// path is recorded here so the daemon can re-sync members when the file
    /// changes. `None` for workspaces created manually.
    #[serde(default)]
    pub linked_vscode_workspace: Option<String>,
    /// True when the linked `.code-workspace` file is watched and the members
    /// are re-synced when it changes.
    #[serde(default)]
    pub watch_vscode_workspace: bool,
    /// Persistent UI preference; see [`RepoEntry::default_use_worktree`].
    #[serde(default = "default_true")]
    pub default_use_worktree: bool,
    /// Appearance defaults inherited by sessions spawned from this workspace.
    #[serde(default)]
    pub appearance: AppearanceOverrides,
    /// Full spawn config captured from the last successful workspace spawn.
    /// Drives "Launch last again" for the workspace row. `None` for
    /// workspaces that have never been launched. Its `extra_env` carries
    /// references, never secret values.
    #[serde(default)]
    pub last_spawn_config: Option<SpawnConfig>,
}

/// Tagged reference to either a repo or a workspace by id. Used by the
/// sidebar's manual container order (a single flat list mixing both
/// kinds — see [`ClientMessage::ReorderContainers`]). The `kind` tag is
/// `snake_case` to match the rest of the wire vocabulary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum ContainerRef {
    Repo(String),
    Workspace(String),
}

/// Detected VS Code workspace alongside a registered repo that we may want to
/// mirror as a rustling-tulip [`WorkspaceEntry`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VscodeWorkspaceSuggestion {
    /// Absolute path to the `.code-workspace` file.
    pub source_path: String,
    /// Suggested workspace name (filename stem).
    pub suggested_name: String,
    /// Each folder entry resolved against the source file's directory.
    pub folders: Vec<VscodeWorkspaceFolder>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VscodeWorkspaceFolder {
    /// Resolved absolute path.
    pub path: String,
    /// Optional `name` field from the workspace file.
    pub name: Option<String>,
    /// Repo ID if a registered repo already matches this path; otherwise `None`
    /// (the client may register it on accept).
    pub matched_repo_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Single,
    Workspace,
    /// Plain shell launched outside any registered repo or workspace.
    Standalone,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Spawning,
    Idle,
    Working,
    AwaitingInput,
    Stopped,
    Error,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    Interactive,
    Headless,
    /// Non-agentic shell (pwsh/powershell/cmd on Windows, $SHELL/bash/sh on
    /// Unix) running in the session's primary cwd. Bypasses the agent CLI
    /// entirely; no model/permission/prompt fields apply.
    PlainShell,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionMember {
    pub repo_id: String,
    pub repo_name: String,
    pub branch: String,
    pub worktree_path: String,
    /// The commit HEAD pointed at in this member's tree when the session's line
    /// of work began; None for a folder outside git, an unborn HEAD, or a member
    /// recorded before the start was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SessionMetrics {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub last_activity_at: Option<DateTime<Utc>>,
}

/// One session of a remote host replaced by its successor, as
/// [`ClientMessage::RebindHostSessions`] asks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostRebind {
    pub old_id: String,
    pub new_id: String,
}

/// How [`ClientMessage::BindHostSessions`] lays out the sessions it binds.
/// Grows over time, so it carries a catch-all `Unknown` so an older daemon
/// keeps decoding a newer client's choice.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostArrangement {
    /// Split the sessions across tabs of at most `max_per_tab` panes, in the
    /// order the client sent them; `None` puts every session in one tab. Each
    /// tab is laid out by `layout`.
    Auto {
        layout: RearrangeLayout,
        #[serde(default)]
        max_per_tab: Option<u32>,
    },
    /// Copy the host's tabs the user chose to follow — any layout its daemon
    /// sent in [`DaemonMessage::HostLayouts`], the host's own by default —
    /// with their split trees, ratios and names. Sessions in `session_ids`
    /// the tabs do not place go into Auto Grid tabs of at most four panes
    /// after the copied ones.
    Follow { tabs: Vec<TabEntry> },
    /// Forward-compat fallback: an arrangement the current build does not
    /// know. Serializes as `{"kind":"unknown"}` if ever round-tripped; a
    /// daemon refuses it.
    #[serde(other)]
    Unknown,
}

/// One subagent a session's agent or a dispatch run started, as its host
/// session's [`SessionSnapshot::subagents`] or its run's
/// [`DispatchRunSnapshot::subagents`] lists it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubagentSnapshot {
    /// The id the agent's own transcript file is named by: `a` and hex digits.
    pub agent_id: String,
    /// The id of the agent that started it; `None` for one the session's main
    /// conversation started. A daemon that predates the field sends none.
    #[serde(default)]
    pub parent_agent_id: Option<String>,
    /// How deep it sits under its host: 1 for one the main conversation
    /// started. A daemon that predates the field sends 0.
    #[serde(default)]
    pub depth: u8,
    /// The subagent type it was started as. `None` until known.
    #[serde(default)]
    pub agent_type: Option<String>,
    /// The description its launcher gave it. `None` until known.
    #[serde(default)]
    pub description: Option<String>,
    /// The model it runs on. `None` until known.
    #[serde(default)]
    pub model: Option<String>,
    /// The effort level it runs at. `None` until known.
    #[serde(default)]
    pub effort: Option<String>,
    /// Where it is in its run. A state this build does not know reads as
    /// [`AgentState::Unknown`].
    #[serde(default)]
    pub state: AgentState,
    /// How it ended, as its agent's plugin words it. `None` while it runs and
    /// for a run whose end is not known.
    #[serde(default)]
    pub end_status: Option<String>,
    /// When it was started. `None` when not known.
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    /// When it finished or failed. `None` while it runs and when not known.
    #[serde(default)]
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "SessionSnapshot is the canonical session shape on the wire — \
              each bool maps to an orthogonal lifecycle state (orphan, abandoned, \
              parked, has-worktree) the UI surfaces independently."
)]
pub struct SessionSnapshot {
    pub id: String,
    pub label: String,
    /// Explicit label set through the app's session rename command. When
    /// `None`, clients may choose a dynamic display label, such as a terminal
    /// title emitted by the running program, while keeping `label` as the
    /// canonical repo/workspace fallback.
    #[serde(default)]
    pub user_label: Option<String>,
    pub kind: SessionKind,
    pub members: Vec<SessionMember>,
    pub status: SessionStatus,
    /// When `status` last changed; `None` from a daemon that predates it.
    #[serde(default)]
    pub status_since: Option<DateTime<Utc>>,
    /// Counts the session's `status` changes: the daemon adds one each time
    /// `status` changes, so a client holding an older value knows the status
    /// moved since. 0 for a session whose status never changed, and from a
    /// daemon that predates it.
    #[serde(default)]
    pub status_seq: u64,
    /// The session's latest summary from the summarizer; `None` until one is made.
    #[serde(default)]
    pub summary: Option<SessionSummary>,
    pub mode: SessionMode,
    pub started_at: DateTime<Utc>,
    pub exit_code: Option<i32>,
    pub metrics: SessionMetrics,
    pub recent_actions: Vec<String>,
    /// True when the session was reattached on daemon startup and we no
    /// longer have a live PTY/headless handle. The underlying agent
    /// process is still running but its stdio is detached from us, so the
    /// UI shows the session in read-only mode (scrollback only).
    #[serde(default)]
    pub is_orphan: bool,
    /// True when this session was abandoned mid-run: the previous daemon
    /// crashed (or was killed) and the agent process is gone. The UI
    /// shows a "Resume" affordance that replays the captured spawn config
    /// + `last_prompt` against a fresh session. Different from `is_orphan`
    ///   (which is "still running, just detached") and from a normal
    ///   `Stopped` session (which exited gracefully).
    #[serde(default)]
    pub is_abandoned: bool,
    /// The user's initial prompt at spawn time, surfaced on the snapshot
    /// so the abandoned-bucket UI can display "what this session was
    /// trying to do". `None` for sessions spawned without a prompt and
    /// for sidecars written before Phase B.1.
    #[serde(default)]
    pub last_prompt: Option<String>,
    /// For `kind == Workspace`, the id of the workspace this session belongs
    /// to. `None` for single-repo sessions. Clients use this to group sessions
    /// under their workspace node in the sidebar tree.
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// The agent this session is bound to; `None` for a plain shell. A shell
    /// where an agent was started by hand keeps its agent after the agent
    /// ends, so `agent` alone does not say whether it is up: `program_name`
    /// is the agent's tag while it runs and the shell's own name once the
    /// shell is handed back.
    pub agent: Option<AgentId>,
    /// The chips the session's agent options show, evaluated by the daemon.
    /// Empty for a plain shell and for options that show none.
    #[serde(default)]
    pub agent_chips: Vec<SessionChip>,
    /// Window title last emitted by the agent via OSC 0/1/2 escape sequences.
    /// Distinct from `label` so clients can preserve explicit user labels and
    /// still expose dynamic terminal titles when no user override is set.
    /// `None` until the agent emits its first title.
    #[serde(default)]
    pub terminal_title: Option<String>,
    /// Short label for whatever program is driving this session — the agent token,
    /// `"pwsh"`, `"powershell"`, `"cmd"`, `"bash"`, `"sh"`, etc.
    /// Surfaced in the UI next to the session title so users can tell
    /// what's running at a glance regardless of mode. `None` for sessions
    /// reattached from sidecars written by daemons that pre-date this
    /// field — the UI falls back to `agent` in that case.
    #[serde(default)]
    pub program_name: Option<String>,
    /// Current working directory last reported by the session. Plain shells
    /// start with their spawn directory and update when the shell emits OSC 7
    /// after prompt redraws. `None` for older sidecars or non-PTY paths that
    /// have not reported a cwd.
    #[serde(default)]
    pub current_cwd: Option<String>,
    /// Session-level appearance overrides. `None` fields inherit from the
    /// owning repo/workspace, then the app default.
    #[serde(default)]
    pub appearance: AppearanceOverrides,
    /// True when the session was spawned with `use_worktree = true`, i.e.
    /// the daemon created (or reused) a per-session git worktree under
    /// `<repo>.wt/<branch>`. Drives the close-context-menu's "delete
    /// worktree" choice: only when this is true does the menu offer
    /// per-session worktree deletion. For orphans with no stored spawn config we conservatively default to
    /// `false` (the cleanup choice is hidden, but the worktree is still
    /// on disk for the user to clean up manually).
    #[serde(default)]
    pub has_per_session_worktree: bool,
    /// True when the session is parked: its process has stopped but the
    /// worktree is retained and the session remains in the sidebar so the
    /// user can resume it later. Set via `ParkSession`; cleared implicitly
    /// when the session is discarded or a new session is spawned from it.
    #[serde(default)]
    pub is_inactive: bool,
    /// Absolute on-disk paths of the per-session worktrees used by this
    /// session. Empty when `has_per_session_worktree` is false. Populated at
    /// spawn time; carried on the snapshot so `ListWorktrees` can mark which
    /// worktrees are currently in active use.
    #[serde(default)]
    pub worktree_paths: Vec<String>,
    /// The agent's conversation id: the one the daemon chose for the spawn,
    /// or one the agent's own hooks reported after it started a new
    /// conversation. `None` for shells, headless runs, and sessions whose
    /// conversation is not known.
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// The session's subagents, in tree order: each first-layer subagent,
    /// oldest first, followed by its subtree. Empty for a session with none,
    /// and from a daemon that predates the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<SubagentSnapshot>,
    /// True when the user asked that this session not count as busy (a dev
    /// server, a watcher): clients leave it out of their busy counts and
    /// attention highlight. It still raises notifications. Set via
    /// [`ClientMessage::SetSessionBusyExcluded`]; kept by Resume, Restart and
    /// session recovery, not by Duplicate.
    #[serde(default)]
    pub busy_excluded: bool,
    /// What the session is waiting for while its status is
    /// [`SessionStatus::AwaitingInput`], as reported by the agent CLI's own
    /// hooks. `None` when nothing describes it: a session the hooks never
    /// reported on, or a daemon that predates the field. A kind from a newer
    /// daemon decodes as [`PendingInput::Unknown`].
    #[serde(default)]
    pub pending_input: Option<PendingInput>,
    /// True while the session is `Idle` but its agent's last turn ended with
    /// background work still running: a background shell, subagent, monitor
    /// or MCP task, or a pending one-shot wakeup. Always false beside any
    /// other status.
    #[serde(default)]
    pub background: bool,
    /// The session's current or last `Working` was promoted from its screen
    /// while hooks drive the session, and no hook has confirmed it as a turn
    /// (a prompt, a tool call or a Stop): a `/compact`'s spinner, not a turn
    /// the user started. A client counts no Finished when such a `Working`
    /// ends. A daemon that predates the field sends none, read as false.
    #[serde(default)]
    pub turn_unconfirmed: bool,
    /// The abandoned sessions this one replaced in place, oldest first: a
    /// Resume, an auto-resume or a Recover of an abandoned session names its
    /// predecessor here and keeps that predecessor's own list, the newest few
    /// ids in all. Set when the session is born and never changed, so every
    /// snapshot carries it for the life of the session. Empty for a session
    /// that replaced none, and a Duplicate or Restart inherits none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resumed_from: Vec<String>,
    /// What the session was spawned for. A daemon that predates the field, and
    /// a role this build does not know, both read as [`SessionRole::Normal`].
    #[serde(default)]
    pub role: SessionRole,
    /// The one word for the session's state, as the daemon computes it with
    /// [`status_label`] from this snapshot's own fields; each client words it
    /// its own way. A daemon that predates the field, and a label this build
    /// does not know, both read as [`StatusLabel::Unknown`], and a client
    /// then words `status` itself.
    #[serde(default)]
    pub status_label: StatusLabel,
}

/// A session's state as one label: its lifecycle (parked, abandoned,
/// orphaned) first, then its status, with an idle session that has
/// background work apart from a plain idle one.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StatusLabel {
    /// Parked: the process stopped and the worktree is kept for a resume.
    Inactive,
    /// The previous daemon died mid-run and the agent process is gone.
    Abandoned,
    /// Still running, but reattached without its stdio.
    Orphan,
    /// Status [`SessionStatus::Spawning`].
    Starting,
    AwaitingInput,
    Working,
    /// Idle, with a background shell, subagent or wakeup still pending.
    Background,
    Idle,
    Error,
    /// Status [`SessionStatus::Stopped`], whatever its exit code.
    Stopped,
    /// From a daemon that predates the field, or a label this build does
    /// not know: the client words the status itself.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The label `snapshot`'s own fields give, first match wins: parked,
/// abandoned, orphaned, then the status, with an idle session that has
/// background work labelled [`StatusLabel::Background`].
#[must_use]
pub fn status_label(snapshot: &SessionSnapshot) -> StatusLabel {
    if snapshot.is_inactive {
        return StatusLabel::Inactive;
    }
    if snapshot.is_abandoned {
        return StatusLabel::Abandoned;
    }
    if snapshot.is_orphan {
        return StatusLabel::Orphan;
    }
    match snapshot.status {
        SessionStatus::Spawning => StatusLabel::Starting,
        SessionStatus::AwaitingInput => StatusLabel::AwaitingInput,
        SessionStatus::Working => StatusLabel::Working,
        SessionStatus::Idle if snapshot.background => StatusLabel::Background,
        SessionStatus::Idle => StatusLabel::Idle,
        SessionStatus::Error => StatusLabel::Error,
        SessionStatus::Stopped => StatusLabel::Stopped,
    }
}

/// What a session was spawned for. A role is fixed for the life of the
/// session: no message changes it after the spawn.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    /// A session the user spawned: a shell, an agent session, a workspace or
    /// a headless run.
    #[default]
    Normal,
    /// The account service's login session: an agent CLI login run in a
    /// scratch folder, not one of the user's own sessions.
    AccountLogin,
    /// Forward-compat fallback: a role this build does not know, treated as
    /// [`SessionRole::Normal`].
    #[serde(other)]
    Unknown,
}

/// What a session is waiting for, as the agent CLI's own hooks last reported
/// it. A newer daemon may send a `kind` this build does not know; it decodes
/// as [`PendingInput::Unknown`] rather than failing the containing snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PendingInput {
    /// An `AskUserQuestion` prompt, with its questions and their choices.
    Question { questions: Vec<PendingQuestion> },
    /// A permission prompt for one tool call, with what that call would do.
    Permission { tool_name: String, summary: String },
    /// A plan-mode approval prompt. `plan` is the plan text when the tool
    /// call carried one; some calls carry none.
    PlanApproval {
        #[serde(default)]
        plan: Option<String>,
    },
    /// A prompt the daemon can describe only with the agent's own message,
    /// such as an MCP server's elicitation.
    Other { message: String },
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One question of a [`PendingInput::Question`] prompt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingQuestion {
    /// The question the agent asks.
    pub question: String,
    /// The short heading the prompt shows above the question; empty when the
    /// payload carried none.
    #[serde(default)]
    pub header: String,
    /// The choice labels, in the order the prompt shows them.
    #[serde(default)]
    pub options: Vec<String>,
    /// Each option's description, in step with `options`: an empty string
    /// where an option has none. Empty from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_descriptions: Vec<String>,
    /// True when the prompt accepts more than one choice.
    #[serde(default)]
    pub multi_select: bool,
    /// True when any option carries a preview, which only the agent's own
    /// dialog in the pane draws, so a toast offers Go to pane, not answers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
}

/// What a waiting session's summary says it needs.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    /// The session waits for the user's answer or permission decision.
    NeedsAnswer,
    /// The session is working, and the summary reports its progress.
    WorkingUpdate,
    /// The session stopped waiting: its turn ended.
    DoneWaiting,
    /// Forward-compat fallback: a kind the current build does not know.
    #[serde(other)]
    Unknown,
}

/// Whether a summary came from a model call or from a fixed template.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SummarySource {
    /// A model call wrote it.
    Model,
    /// A fixed template wrote it, with no model call.
    Template,
    /// Forward-compat fallback: a source the current build does not know.
    #[serde(other)]
    Unknown,
}

/// One line of a session's summary ring.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummaryLine {
    /// At most 100 characters.
    pub text: String,
    /// The newest report time the line covers.
    pub at: DateTime<Utc>,
    /// Whether a model call or a fixed template wrote the line.
    pub source: SummarySource,
    /// A working refresh's line; the next refresh or stop replaces it.
    #[serde(default)]
    pub provisional: bool,
}

/// A session's latest summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSummary {
    /// `None` when a template wrote it and could not tell.
    #[serde(default)]
    pub kind: Option<AlertKind>,
    /// At most 8 words, for a Dashboard card.
    pub headline: String,
    /// The ring's lines, newest first: at most two on a snapshot, the whole
    /// ring on [`DaemonMessage::SessionDetail`].
    #[serde(default)]
    pub lines: Vec<SummaryLine>,
    /// When the summary was made.
    pub updated_at: DateTime<Utc>,
    /// Whether a model call or a fixed template wrote it.
    pub source: SummarySource,
}

// ---------------------------------------------------------------------------
// Dashboard
// ---------------------------------------------------------------------------

/// The summarizer's settings, set by
/// [`ClientMessage::SetSummarizerSettings`] and reported on
/// [`DaemonMessage::SummarizerStatus`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SummarizerSettings {
    pub enabled: bool,
    /// A provider id from [`DaemonMessage::SummarizerStatus`]'s `providers`.
    /// A string, so protocol and app code name no vendor.
    pub provider: String,
    /// Where the provider's key comes from.
    #[serde(default)]
    pub key_source: SummarizerKeySource,
    /// The day's spending cap in US dollars; summaries stop once it is reached.
    pub daily_cap_usd: f64,
}

/// Where the summarizer reads its provider key from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SummarizerKeySource {
    /// The key stored with [`ClientMessage::SetSummarizerKey`].
    #[default]
    Stored,
    /// The named environment variable of the daemon's process.
    Env { variable: String },
    /// Forward-compat fallback: a source the current build does not know.
    #[serde(other)]
    Unknown,
}

/// A summarizer provider the daemon offers, for the Settings picker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummarizerProvider {
    /// The id [`SummarizerSettings::provider`] names.
    pub id: String,
    /// The picker's label.
    pub name: String,
    /// True when the provider needs a key.
    #[serde(default)]
    pub needs_key: bool,
    /// The one line under the choice that says where the text goes.
    #[serde(default)]
    pub privacy: String,
}

/// The state of one provider's key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummarizerKey {
    pub provider: String,
    pub state: KeyState,
}

/// Whether a provider's key is usable, and where it came from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    /// No key is stored.
    Missing,
    /// A key is stored.
    Stored,
    /// The key's environment variable is set.
    EnvFound,
    /// The key's environment variable is not set.
    EnvMissing,
    /// The provider refused the key.
    Rejected,
    /// A key may be stored, but the daemon cannot read Windows Credential
    /// Manager: it was started from an SSH login.
    Unreachable,
    /// Forward-compat fallback: a state the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The state of the Linear API key a host uses, on
/// [`DaemonMessage::LinearStatus`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinearKeyState {
    /// No key is saved and `LINEAR_API_KEY` is not set, or the daemon is
    /// off Linear (`RUSTLING_TULIP_LINEAR_OFFLINE=1`).
    Missing,
    /// A key is saved in the host's secret store.
    Stored,
    /// No key is saved; `LINEAR_API_KEY` is set and used.
    Environment,
    /// Linear refused the key in use.
    Rejected,
    /// The secret store is out of reach and `LINEAR_API_KEY` is not set.
    Unreachable,
    /// Forward-compat fallback: a state the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The sample summary [`DaemonMessage::SummaryTest`] carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SummaryTestResult {
    #[serde(default)]
    pub kind: Option<AlertKind>,
    pub headline: String,
    pub notification: String,
    pub source: SummarySource,
}

/// What the daemon reads about one session for the Dashboard, sent on
/// [`DaemonMessage::DashboardFacts`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionFacts {
    pub session_id: String,
    /// What the session is doing now.
    pub now: NowLine,
    /// The agents, shells, monitors and gate holds it runs, as a tree.
    #[serde(default)]
    pub agents: Vec<AgentNode>,
    /// `None` until the first assistant record.
    #[serde(default)]
    pub context_percent: Option<u8>,
    #[serde(default)]
    pub tokens_in: u64,
    #[serde(default)]
    pub tokens_out: u64,
    #[serde(default)]
    pub cost_usd: f64,
    /// Ten one-minute tool-call counts, oldest first; empty when none was
    /// read yet.
    #[serde(default)]
    pub activity: Vec<u16>,
    #[serde(default)]
    pub stuck: Vec<StuckReason>,
    #[serde(default)]
    pub last_activity_at: Option<DateTime<Utc>>,
    /// The detected issue identifier.
    #[serde(default)]
    pub issue: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// The daemon's part of a card's now line. The client words the cases it
/// alone knows (a pending prompt, an unseen turn, the summary).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NowLine {
    pub kind: NowKind,
    /// Worded by the daemon, e.g. `Running Bash · 1m: cargo test`; the age
    /// is also in `since`, so the client may re-render it.
    pub text: String,
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
}

/// Which of the daemon's now-line rules applies.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NowKind {
    InGate,
    QueuedForGate,
    WaitingOnSubagent,
    RunningTool,
    WaitingOnBackground,
    Thinking,
    /// Forward-compat fallback, and the kind when no daemon rule applies.
    #[serde(other)]
    Unknown,
}

/// Why a session or an agent looks stuck.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StuckReason {
    /// The last `count` tool calls failed in a row.
    ToolFailures { count: u16 },
    /// The context window is nearly full.
    ContextHigh,
    /// Forward-compat fallback: a reason the current build does not know.
    #[serde(other)]
    Unknown,
}

/// One node of a session's agent tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentNode {
    /// A row key stable across updates, e.g. `subagent:{agentId}` or `bg:{id}`.
    pub key: String,
    pub kind: AgentKind,
    pub name: String,
    /// What it runs now, or its result line.
    #[serde(default)]
    pub task: String,
    /// Ten one-minute tool-call counts, oldest first, for a dispatch run or a
    /// shell; empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activity: Vec<u16>,
    pub state: AgentState,
    pub started_at: DateTime<Utc>,
    #[serde(default)]
    pub stuck: Option<StuckReason>,
    /// A subagent's model, as a display name (`Opus 5.5`); `None` when
    /// unknown or for other nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// A subagent's effort level (`high`); `None` when unknown or for other
    /// nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default)]
    pub children: Vec<AgentNode>,
}

/// What an [`AgentNode`] is.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Subagent,
    Dispatch,
    Shell,
    Monitor,
    Gate,
    /// Forward-compat fallback: a kind the current build does not know.
    #[serde(other)]
    Unknown,
}

/// Where an [`AgentNode`] is in its run.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Running,
    Queued,
    Finished,
    Failed,
    /// Forward-compat fallback: a state the current build does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// The day's totals for the Dashboard header.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DayTotals {
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub commits: u32,
    #[serde(default)]
    pub issues_done: u32,
    /// Each open release's done and total issue counts, for the header bars.
    #[serde(default)]
    pub releases: Vec<ReleaseProgress>,
}

/// One release's progress, e.g. `vNext 11/18`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseProgress {
    pub name: String,
    pub done: u32,
    pub total: u32,
}

/// A session's recent work, for the detail drawer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentWork {
    /// Commits since the session started, newest first, at most 20.
    #[serde(default)]
    pub commits: Vec<WorkCommit>,
    #[serde(default)]
    pub issues_done: Vec<WorkIssue>,
    /// Uncommitted files, cut at 50.
    #[serde(default)]
    pub files: Vec<WorkFile>,
    /// The uncommitted file count before the cut.
    #[serde(default)]
    pub files_total: u32,
    /// What landed, once the tree is clean and has commits.
    #[serde(default)]
    pub landed: Option<WorkTotals>,
    #[serde(default)]
    pub pull_request: Option<WorkPullRequest>,
}

/// One commit in [`RecentWork`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkCommit {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub at: DateTime<Utc>,
}

/// One finished issue in [`RecentWork`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkIssue {
    pub key: String,
    pub title: String,
}

/// One uncommitted file in [`RecentWork`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkFile {
    pub path: String,
    /// A git status letter (`M`, `A`, `D`), as [`GitFileChange`] carries.
    pub status: String,
    pub added: u32,
    pub deleted: u32,
}

/// Line and file totals of what a session landed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkTotals {
    pub files: u32,
    pub added: u32,
    pub deleted: u32,
}

/// The pull request a session's branch has open or landed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkPullRequest {
    pub number: u32,
    pub state: PullRequestState,
    pub checks: PullRequestChecks,
}

/// A pull request's state.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    Merged,
    Closed,
    /// Forward-compat fallback: a state the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The combined result of a pull request's checks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestChecks {
    Passed,
    Failed,
    Pending,
    /// The pull request has no checks.
    None,
    /// Forward-compat fallback: a result the current build does not know.
    #[serde(other)]
    Unknown,
}

/// One stretch of a lane on the Dashboard's activity track.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivitySegment {
    /// The repo or workspace name: the lane key.
    pub repo: String,
    /// `session-<id>` (a session's stretches and its gate holds) or
    /// `dispatch-<run id>`.
    pub key: String,
    pub kind: SegmentKind,
    pub label: String,
    /// `None` for a hold or a gap.
    #[serde(default)]
    pub activity: Option<SegmentActivity>,
    pub from: DateTime<Utc>,
    /// `None` while the stretch is still open.
    #[serde(default)]
    pub to: Option<DateTime<Utc>>,
}

/// What an [`ActivitySegment`] covers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SegmentKind {
    Session,
    Dispatch,
    Hold,
    Gap,
    /// Forward-compat fallback: a kind the current build does not know.
    #[serde(other)]
    Unknown,
}

/// What a session or run was doing during an [`ActivitySegment`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SegmentActivity {
    Working,
    Asking,
    Idle,
    /// Forward-compat fallback: an activity the current build does not know.
    #[serde(other)]
    Unknown,
}

/// The answer [`ClientMessage::AnswerPrompt`] gives a waiting session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptChoice {
    /// The zero-based position in the question's options.
    Option { index: u16 },
    /// Allow a permission request once.
    Allow,
    /// Allow it and do not ask again.
    AllowAlways,
    /// Deny a permission request.
    Deny,
    /// Answer a single-choice question with `text` through its "Type
    /// something" option, as [`ChatAnswerKind::TypeSomething`] does.
    TypeSomething { text: String },
    /// Deny a permission request and tell the agent `text` instead, as
    /// [`ChatAnswerKind::DenyWithText`] does.
    DenyWithText { text: String },
    /// Forward-compat fallback: a choice the current build does not know;
    /// the daemon refuses it.
    #[serde(other)]
    Unknown,
}

/// How a session ended, as recorded in its history entry.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEnd {
    /// The child exited on its own with this code.
    Exited { code: i32 },
    /// The user stopped or discarded the session.
    StoppedByUser,
    /// The tracer's pipe closed before it reported an exit: the tracer was
    /// killed or crashed.
    TracerLost,
    /// The daemon stopped the session while shutting down.
    DaemonShutdown,
    /// An end reason from a newer daemon.
    #[serde(other)]
    Unknown,
}

impl SessionEnd {
    /// True when the session ended without anyone asking it to.
    #[must_use]
    pub fn is_unexpected(self) -> bool {
        matches!(self, Self::TracerLost)
    }
}

/// Where a history entry came from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HistorySource {
    /// Written by the daemon when the session ended.
    Record,
    /// Imported from a tracer log.
    TracerLog,
    /// A source from a newer daemon.
    #[serde(other)]
    Unknown,
}

/// One ended session, kept so it can be recovered later.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    pub session_id: String,
    pub label: String,
    pub kind: SessionKind,
    pub mode: SessionMode,
    /// The agent the session ran; `None` for a plain shell.
    pub agent: Option<AgentId>,
    /// The config this session was spawned with. Its `extra_env` carries
    /// references, never secret values; a secret row's literal was sealed into
    /// a `${secret:<id>}` reference at spawn.
    #[serde(default)]
    pub spawn_config: Option<SpawnConfig>,
    pub members: Vec<SessionMember>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// The folder the session started in: the first member's worktree, or a
    /// standalone shell's directory.
    #[serde(default)]
    pub primary_cwd: Option<String>,
    /// The last folder the session reported (a shell's OSC 7 cwd).
    #[serde(default)]
    pub current_cwd: Option<String>,
    #[serde(default)]
    pub program_name: Option<String>,
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: DateTime<Utc>,
    pub end: SessionEnd,
    /// The agent's conversation the session ran, when known.
    #[serde(default)]
    pub conversation_id: Option<String>,
    pub source: HistorySource,
    #[serde(default)]
    pub recovered_at: Option<DateTime<Utc>>,
    /// False when an imported session's end time could not be found and
    /// `ended_at` is only the tracer log's last write, a sort key. Absent
    /// (every recorded entry) means true.
    #[serde(default = "default_true")]
    pub end_time_known: bool,
    /// The importer revision that wrote an imported entry; 0 for recorded
    /// entries and for imports from before revisions were stamped.
    #[serde(default)]
    pub import_rev: u32,
    /// The session's [`SessionSnapshot::busy_excluded`] when it ended, so a
    /// recovered session keeps it. Absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy_excluded: bool,
    /// The agent options an imported session ran with, read from its tracer
    /// log. `None` for a recorded entry: its options are its `spawn_config`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<OptionValues>,
}

/// One workspace member bound to a specific worktree directory that already
/// exists on disk. See [`SpawnTarget::Workspace::existing_worktrees`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinnedMemberWorktree {
    pub repo_id: String,
    /// Absolute path of the worktree directory to run this member in.
    pub path: String,
}

/// Where a session runs.
///
/// **Pinning.** `Single::existing_worktree` and `Workspace::existing_worktrees`
/// address a worktree by path instead of deriving one from the branch name.
/// Derivation (`<root>/wt.<branch-slug>/<name-slug>[/<offset>]`) stops matching reality
/// as soon as the worktree's checked-out branch no longer slugs back to its own
/// directory name — a branch switched inside the worktree, or a detached HEAD,
/// derives a *different* path and silently creates a second worktree. A pinned
/// member skips derivation and creation entirely and runs in the named
/// directory; the daemon rejects a pin whose directory is gone rather than
/// recreating it. Unlike [`WorktreeReusePolicy::RecreateFromBase`], a pin is a
/// deliberate choice of target rather than a one-shot answer about a collision,
/// so it survives into the persisted [`SpawnConfig`] and replays on resume and
/// "launch last again". A duplicate is the exception: it always gets a fresh
/// branch and a directory of its own, so
/// [`SpawnConfig::to_duplicate_request`] drops the pin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SpawnTarget {
    Single {
        repo_id: String,
        /// Branch the session will run on. If it doesn't exist yet, the
        /// daemon creates it from `base_branch` (or the repo's default
        /// branch, falling back to `main`).
        branch_name: String,
        /// Base for branch creation. `None` means "use the repo's default".
        base_branch: Option<String>,
        /// When `true`, the daemon runs the session in a worktree under its
        /// worktrees root: the one already holding the branch there, else a
        /// new `wt.<branch-slug>/<repo-slug>`. When `false`, the
        /// branch is checked out in the repo's primary directory and the
        /// session runs there directly.
        use_worktree: bool,
        /// How to resolve a dirty working tree on an in-place
        /// (`use_worktree = false`) switch to a *different* branch. `None`
        /// (default) makes the daemon decline a dirty switch and emit
        /// [`DaemonMessage::CheckoutConfirmRequired`] so the client can confirm;
        /// the confirmed retry resends with `Carry` or `Stash`.
        #[serde(default)]
        checkout_strategy: Option<CheckoutStrategy>,
        /// What to do when a worktree already exists at the target path.
        /// Defaults to [`WorktreeReusePolicy::Reuse`] — the historical
        /// behavior, and the right answer for non-interactive callers
        /// (presets, duplicate, resume) that never saw a collision prompt.
        #[serde(default)]
        worktree_reuse: WorktreeReusePolicy,
        /// Pin the spawn to this existing worktree directory instead of
        /// deriving one from `branch_name`. See the module-level notes on
        /// pinning below; requires `use_worktree = true`.
        #[serde(default)]
        existing_worktree: Option<String>,
    },
    Workspace {
        workspace_id: String,
        /// Same branch name used across all member repos.
        branch_name: String,
        /// Base branch when a member repo doesn't already have `branch_name`.
        base_branch: Option<String>,
        /// See [`SpawnTarget::Single::use_worktree`]; applied independently to
        /// each member.
        use_worktree: bool,
        /// See [`SpawnTarget::Single::worktree_reuse`]; applied to every member.
        #[serde(default)]
        worktree_reuse: WorktreeReusePolicy,
        /// Members pinned to an existing worktree directory. Members absent
        /// from this list derive their path from `branch_name` and are created
        /// as usual, which lands them in the same `wt.<slug>/<workspace-slug>/`
        /// group (unless their branch already has a worktree) — so a
        /// workspace that gained a repo since the group was made still
        /// launches. Entries naming a repo that isn't a current member are
        /// ignored. Requires `use_worktree = true`.
        #[serde(default)]
        existing_worktrees: Vec<PinnedMemberWorktree>,
    },
    Standalone {
        /// Absolute directory for a non-repo shell. `None` lets the daemon
        /// choose its platform default, usually the user's home directory.
        #[serde(default)]
        cwd: Option<String>,
        /// Extra directories an interactive agent session is given access
        /// to. Plain shells ignore them.
        #[serde(default)]
        add_dirs: Vec<String>,
    },
}

/// How to resolve a dirty working tree when checking out a branch in place
/// (`SpawnTarget::Single { use_worktree: false }`). Sent on the confirmed retry
/// after the daemon asked via [`DaemonMessage::CheckoutConfirmRequired`]. Grows
/// a catch-all so an older daemon decoding a newer choice falls back to the
/// safe (decline) path.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutStrategy {
    /// Switch with `git checkout`, carrying uncommitted changes across (git
    /// refuses if they would conflict with the target branch).
    Carry,
    /// Stash uncommitted changes (including untracked), switch, and leave the
    /// stash for the user to pop.
    Stash,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpawnRequest {
    pub label: Option<String>,
    pub target: SpawnTarget,
    pub mode: SessionMode,
    pub initial_prompt: Option<String>,
    /// Deprecated: true exactly when `agent`'s options hold its descriptor's bypass choice
    /// ([`fold_trusted`]); kept on the wire for peers that read or send it.
    #[serde(default)]
    pub dangerously_skip_permissions: bool,
    /// The agent to run and its options; `None` exactly for a plain shell.
    pub agent: Option<AgentSelection>,
    /// Extra environment variables merged on top of the daemon's keep-list;
    /// later entries override the keep-list on key collision. A value written
    /// exactly `${env:NAME}` is an env reference: the daemon reads `NAME` from
    /// its own environment (then, on Windows, the user's) at spawn, and only the
    /// reference is stored and echoed. A value written exactly `${secret:ID}` is
    /// a secret reference: the daemon reads the value saved under `ID` in
    /// Windows Credential Manager at spawn, again storing and echoing only the
    /// reference. See [`env_rows::reference`].
    ///
    /// A *literal* value under a secret key — see
    /// [`env_rows::is_secret_key`], plus any key this request lists in
    /// [`Self::secret_env_keys`] — is sealed before the spawn config is
    /// captured: the daemon moves the value into the store and replaces it with
    /// a secret reference. A literal secret is never stored and never echoed
    /// back, so a client that replays a config verbatim keeps working.
    #[serde(default)]
    pub extra_env: Vec<(String, String)>,
    /// Extra command-line arguments the user added to this spawn, already
    /// split, passed after the agent's own arguments and the host's
    /// launch-command extras; interactive agent spawns only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    /// Keys whose rows this client considers secret whatever their name, set by
    /// the spawn dialog's per-row Secret toggle. The daemon seals the union of
    /// these and the rows its own name pattern catches, so a secret under a
    /// name the pattern misses is still sealed. Not part of [`SpawnConfig`]:
    /// once a row is sealed, its reference marks it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_env_keys: Vec<String>,
    /// Optional scripted PTY input fed to the child after the PTY comes up.
    /// When set on `SessionMode::Interactive`, the daemon does not pass the
    /// prompt on the command line (the injector is expected to deliver it).
    /// A plain shell runs it as typed input. Ignored for headless sessions.
    #[serde(default)]
    pub prompt_injector: Option<PromptInjector>,
    /// Chosen by the client so it can tell its own spawn's reply apart: the
    /// daemon echoes it on the [`DaemonMessage::SessionUpdated`] or
    /// [`DaemonMessage::CheckoutConfirmRequired`] it sends back to the
    /// requester. Broadcasts never carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// The agent's conversation to resume. An interactive agent spawn resumes
    /// it in place of a fresh conversation id and drops the initial
    /// prompt. A daemon that cannot resume the
    /// chosen agent's conversation ignores it and starts a fresh run. Not
    /// part of [`SpawnConfig`], so it is never replayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_conversation: Option<String>,
}

/// Subset of [`SpawnRequest`] that fully describes "what kind of session
/// this was launched as", minus identifiers and one-shot kickoff fields.
/// Daemon persists this on each session record + orphan sidecar so a
/// session can be duplicated without re-prompting the user for every option.
///
/// Excluded fields versus `SpawnRequest`:
/// - `label`: a duplicate auto-generates a fresh `<repo>:<branch>` label.
/// - `initial_prompt`: kickoff messages are one-shot, not part of identity.
/// - `prompt_injector`: same — injectors deliver kickoff content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpawnConfig {
    pub target: SpawnTarget,
    pub mode: SessionMode,
    /// Deprecated: true exactly when `agent`'s options hold its descriptor's bypass choice
    /// ([`fold_trusted`]); kept on the wire for peers that read or send it.
    #[serde(default)]
    pub dangerously_skip_permissions: bool,
    /// See [`SpawnRequest::agent`].
    pub agent: Option<AgentSelection>,
    /// Extra environment variables for the child, as captured at spawn. Values
    /// are literals or references (see [`SpawnRequest::extra_env`]); a secret
    /// literal was sealed into a `${secret:<id>}` reference before this config
    /// was built, so a stored or echoed config carries no secret values.
    #[serde(default)]
    pub extra_env: Vec<(String, String)>,
    /// Extra command-line arguments the user added to this spawn, already
    /// split, passed after the agent's own arguments and the host's
    /// launch-command extras; interactive agent spawns only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
}

impl SpawnRequest {
    /// Fold this request's deprecated trusted flag into its agent's bypass choice ([`fold_trusted`]).
    ///
    /// Args:
    ///     descriptor: The descriptor of the request's agent, when the host has it.
    ///
    /// Returns:
    ///     True when the flag or the options changed.
    pub fn fold_trusted(&mut self, descriptor: Option<&AgentDescriptor>) -> bool {
        fold_trusted(
            &mut self.dangerously_skip_permissions,
            self.mode,
            self.agent.as_mut(),
            descriptor,
        )
    }
}

impl SpawnTarget {
    /// Drop the one-shot answers a persisted [`SpawnConfig`] must not
    /// replay: the worktree-collision decision goes back to
    /// [`WorktreeReusePolicy::Reuse`], and an in-place target's
    /// [`SpawnTarget::Single::checkout_strategy`] goes back to `None`.
    ///
    /// Both are answers the user gave about one launch they were shown: a
    /// `RecreateFromBase` collision policy, and a `Carry` or `Stash` for a
    /// dirty checkout. Replaying either from "launch last again" or a
    /// resumed session would act on a collision or a dirty tree nobody was
    /// asked about — deleting a worktree, or carrying changes the user never
    /// chose for that tree. A duplicate of a worktree session replays no
    /// policy at all; see [`SpawnConfig::to_duplicate_request`].
    #[must_use]
    pub fn with_one_shot_answers_cleared(mut self) -> Self {
        match &mut self {
            Self::Single {
                worktree_reuse,
                checkout_strategy,
                ..
            } => {
                *worktree_reuse = WorktreeReusePolicy::Reuse;
                *checkout_strategy = None;
            }
            Self::Workspace { worktree_reuse, .. } => {
                *worktree_reuse = WorktreeReusePolicy::Reuse;
            }
            Self::Standalone { .. } => {}
        }
        self
    }

    /// Which repo or workspace a branch-name suggestion for this target would
    /// be about. `None` for a standalone shell — it has no repo to name a
    /// branch in.
    #[must_use]
    pub fn suggest_target(&self) -> Option<SuggestTarget> {
        match self {
            Self::Single { repo_id, .. } => Some(SuggestTarget::Repo {
                repo_id: repo_id.clone(),
            }),
            Self::Workspace { workspace_id, .. } => Some(SuggestTarget::Workspace {
                workspace_id: workspace_id.clone(),
            }),
            Self::Standalone { .. } => None,
        }
    }

    /// Whether this target creates worktrees, so a replay needs a branch name
    /// no other launch holds.
    #[must_use]
    pub fn uses_worktree(&self) -> bool {
        matches!(
            self,
            Self::Single {
                use_worktree: true,
                ..
            } | Self::Workspace {
                use_worktree: true,
                ..
            }
        )
    }

    /// Whether this target spawns into a registered folder that is not a git
    /// repository: it runs in place whatever the stored config says.
    #[must_use]
    pub fn replays_in_place(&self, repos: &[RepoEntry]) -> bool {
        match self {
            Self::Single { repo_id, .. } => repos
                .iter()
                .find(|repo| &repo.id == repo_id)
                .is_some_and(|repo| !repo.is_git),
            Self::Workspace { .. } | Self::Standalone { .. } => false,
        }
    }
}

impl SpawnConfig {
    /// Fold this config's deprecated trusted flag into its agent's bypass choice ([`fold_trusted`]).
    ///
    /// Args:
    ///     descriptor: The descriptor of the config's agent, when the host has it.
    ///
    /// Returns:
    ///     True when the flag or the options changed.
    pub fn fold_trusted(&mut self, descriptor: Option<&AgentDescriptor>) -> bool {
        fold_trusted(
            &mut self.dangerously_skip_permissions,
            self.mode,
            self.agent.as_mut(),
            descriptor,
        )
    }

    /// Capture the spawn-time config from a [`SpawnRequest`], dropping the
    /// fields a duplicate doesn't want to inherit.
    #[must_use]
    pub fn from_request(req: &SpawnRequest) -> Self {
        Self {
            target: req.target.clone().with_one_shot_answers_cleared(),
            mode: req.mode,
            dangerously_skip_permissions: req.dangerously_skip_permissions,
            agent: req.agent.clone(),
            extra_env: req.extra_env.clone(),
            extra_args: req.extra_args.clone(),
        }
    }

    /// Build a fresh [`SpawnRequest`] for cloning this session. The new
    /// request gets no label override (daemon picks `<repo>:<branch>`),
    /// no kickoff prompt, and no injector — every other spawn-time field
    /// is preserved verbatim.
    #[must_use]
    pub fn to_clone_request(&self) -> SpawnRequest {
        SpawnRequest {
            label: None,
            target: self.target.clone(),
            mode: self.mode,
            initial_prompt: None,
            dangerously_skip_permissions: self.dangerously_skip_permissions,
            agent: self.agent.clone(),
            extra_env: self.extra_env.clone(),
            extra_args: self.extra_args.clone(),
            secret_env_keys: Vec::new(),
            prompt_injector: None,
            request_id: None,
            resume_conversation: None,
        }
    }

    /// Build the request for a duplicate. A worktree target gets
    /// `fresh_branch`, [`WorktreeReusePolicy::RefuseLeftover`] and no worktree
    /// pin, so the clone runs on its own branch in a directory of its own and
    /// never attaches a leftover. A duplicate never shares the source's
    /// directory, pinned or not: the pin goes with the branch it was cloned
    /// alongside, and the clone derives its path from `fresh_branch` like any
    /// other fresh spawn. In-place and standalone targets clone verbatim.
    ///
    /// Every one-shot answer the target carries is dropped, whatever the
    /// config's own provenance: a config stored before
    /// [`SpawnConfig::from_request`] cleared them still holds a `Carry`/`Stash`
    /// checkout choice and a [`WorktreeReusePolicy::RecreateFromBase`] collision
    /// choice, and this is the path every replay runs through.
    #[must_use]
    pub fn to_duplicate_request(&self, fresh_branch: Option<String>) -> SpawnRequest {
        let mut req = self.to_clone_request();
        req.target = req.target.with_one_shot_answers_cleared();
        let Some(fresh) = fresh_branch else {
            return req;
        };
        match &mut req.target {
            SpawnTarget::Single {
                branch_name,
                use_worktree: true,
                worktree_reuse,
                existing_worktree,
                ..
            } => {
                *branch_name = fresh;
                *worktree_reuse = WorktreeReusePolicy::RefuseLeftover;
                *existing_worktree = None;
            }
            SpawnTarget::Workspace {
                branch_name,
                use_worktree: true,
                worktree_reuse,
                existing_worktrees,
                ..
            } => {
                *branch_name = fresh;
                *worktree_reuse = WorktreeReusePolicy::RefuseLeftover;
                existing_worktrees.clear();
            }
            SpawnTarget::Single { .. }
            | SpawnTarget::Workspace { .. }
            | SpawnTarget::Standalone { .. } => {}
        }
        req
    }

    /// The repo or workspace a worktree config asks a fresh branch name
    /// about; `None` when the config runs in place, outside a repo, or in a
    /// folder that is no git repository.
    #[must_use]
    pub fn replay_suggest_target(&self, repos: &[RepoEntry]) -> Option<SuggestTarget> {
        if !self.target.uses_worktree() || self.target.replays_in_place(repos) {
            return None;
        }
        self.target.suggest_target()
    }

    /// The request a replay sends: the stored config as a duplicate, with the
    /// fresh branch name a worktree launch waited for. A folder that is no git
    /// repository runs in place, on no branch, whatever the stored config
    /// says.
    #[must_use]
    pub fn to_replay_request(
        &self,
        repos: &[RepoEntry],
        fresh_branch: Option<String>,
    ) -> SpawnRequest {
        let mut request = self.to_duplicate_request(fresh_branch);
        let in_place = request.target.replays_in_place(repos);
        if in_place
            && let SpawnTarget::Single {
                branch_name,
                base_branch,
                use_worktree,
                existing_worktree,
                ..
            } = &mut request.target
        {
            branch_name.clear();
            *base_branch = None;
            *use_worktree = false;
            *existing_worktree = None;
        }
        request
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupAction {
    pub repo_id: String,
    pub remove_worktree: bool,
    /// What to do with the session branch once the worktree is gone.
    /// Absent on the wire from clients that predate the choice, which
    /// decodes to [`BranchCleanup::Auto`] — the historical behaviour.
    #[serde(default)]
    pub branch: BranchCleanup,
}

/// The user's answer to "what happens to the session branch?" when a discard
/// removes a worktree. Only consulted for worktrees under the daemon's own
/// worktrees root; a branch checked out somewhere else is never touched.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BranchCleanup {
    /// Delete the branch only when the daemon judges it merged — by ancestry
    /// or by patch equivalence — into the session's base branch or that
    /// base's remote-tracking counterpart. Otherwise the branch survives.
    #[default]
    Auto,
    /// Never touch the branch, however merged it looks.
    Keep,
    /// Delete the branch unconditionally (`git branch -D`), discarding any
    /// commits that exist nowhere else.
    Delete,
    /// A value this build does not know. Treated exactly like [`Self::Auto`].
    #[serde(other)]
    Unknown,
}

/// One member repo's branch and what a discard would do to it. Carried by
/// [`DaemonMessage::DiscardPreview`] so the confirm dialog can name the
/// outcome per repo instead of guessing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberBranchFate {
    pub repo_id: String,
    pub repo_name: String,
    pub branch: String,
    pub fate: BranchFate,
}

/// What the daemon would do with one member's branch under
/// [`BranchCleanup::Auto`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BranchFate {
    /// Every commit on the branch already exists in `into`, so the branch
    /// would be deleted. `via` says how that was established.
    WillDelete { into: String, via: MergeEvidence },
    /// The branch holds work that landed nowhere the daemon checked, so it
    /// survives unless the user explicitly asks for a delete.
    KeptByDefault {
        /// Commits unique to the branch, counted against the closest target.
        /// `None` when git could not answer and the count is unknown.
        unique_commits: Option<u32>,
        /// Refs the branch was measured against, in the order they were tried.
        checked_against: Vec<String>,
    },
    /// The daemon will not delete this branch under any [`BranchCleanup`].
    Untouched { reason: UntouchedReason },
    /// A fate this build does not know how to render.
    #[serde(other)]
    Unknown,
}

/// How a [`BranchFate::WillDelete`] was established.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeEvidence {
    /// The branch tip is reachable from the target (`merge-base --is-ancestor`).
    Ancestry,
    /// The branch introduces no patch the target does not already carry
    /// (`git cherry` printed no `+` lines) — a cherry-picked or rebased land.
    PatchEquivalent,
    #[serde(other)]
    Unknown,
}

/// Why a branch is off-limits to the discard reaper.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UntouchedReason {
    /// The member's working tree is not under the daemon's worktrees root —
    /// an in-place checkout or a pinned external worktree.
    ExternalWorktree,
    /// Another worktree currently has the branch checked out.
    CheckedOutElsewhere,
    /// No `refs/heads/<branch>` in the repo; nothing left to delete.
    BranchMissing,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    AwaitingInput,
    Stopped,
    Error,
}

// ---------------------------------------------------------------------------
// Tabs and grids
// ---------------------------------------------------------------------------

/// Orientation of a split's two children.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SplitDirection {
    /// Children are laid out left/right; the divider is a vertical line.
    Horizontal,
    /// Children are laid out top/bottom; the divider is a horizontal line.
    Vertical,
}

/// Recursive tree describing a tab's layout: leaf panes (each referencing at
/// most one session) joined by binary splits with adjustable ratios.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GridNode {
    Pane {
        /// Daemon-allocated UUID; stable across sibling-close tree rotations.
        pane_id: String,
        /// `None` when the pane has no session attached (empty placeholder).
        /// Becomes `None` when the referenced session is removed.
        #[serde(default)]
        session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the pane shows instead of a session. A pane holds a session
        /// or a follow, never both; `None` when it follows nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
    },
    Split {
        direction: SplitDirection,
        /// Size of `first` as a fraction of the split (clamped 0.05..=0.95).
        ratio: f32,
        first: Box<GridNode>,
        second: Box<GridNode>,
    },
}

/// Something other than a session that a [`GridNode::Pane`] shows. The pane's
/// `host` names the daemon that owns what it follows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneFollow {
    /// The live view of a dispatch run, by its run id.
    DispatchRun { run_id: String },
    /// The read-only view of one subagent of the session `session_id`: the
    /// agent `agent_id` it started.
    Subagent {
        session_id: String,
        agent_id: String,
    },
    /// The read-only view of one subagent of the dispatch run `run_id`: the
    /// agent `agent_id` the run started.
    RunSubagent { run_id: String, agent_id: String },
    /// A follow kind this build does not know (a newer client's). It is written back as `{"kind":"unknown"}`, so the newer follow's fields are lost.
    #[serde(other)]
    Unknown,
}

/// What a transcript follow reads: the source whose [`ChatEntry`] log a
/// [`ClientMessage::FollowTranscript`] loads.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TranscriptSource {
    /// The transcript of a dispatch run, by its run id.
    DispatchRun { run_id: String },
    /// The transcript of one subagent of the session `session_id`, by the
    /// agent `agent_id` it started.
    Subagent {
        session_id: String,
        agent_id: String,
    },
    /// The transcript of one subagent of the dispatch run `run_id`, by the
    /// agent `agent_id` it started.
    RunSubagent { run_id: String, agent_id: String },
    /// A source this build does not know (a newer peer's).
    #[serde(other)]
    Unknown,
}

/// Which side of a [`SplitPane`](ClientMessage::SplitPane) the newly created
/// pane occupies.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SplitPlace {
    /// New pane is the "first" child (left or top).
    First,
    /// New pane is the "second" child (right or bottom).
    Second,
}

/// Edge of a destination pane onto which a source pane is dropped.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaneDropEdge {
    Left,
    Right,
    Top,
    Bottom,
    /// Replace the destination pane's `session_id` with the source pane's
    /// `session_id`; topology is unchanged and the source pane is removed.
    Replace,
    /// Promote source to a full-edge sibling of the *entire* destination
    /// tab grid, on the named outer edge. Emitted when the cursor drops in
    /// the narrow outermost band of a pane that touches that outer edge of
    /// the grid — bypasses per-pane nesting so the source becomes a
    /// full-height (Left/Right) or full-width (Top/Bottom) column/row at
    /// the topmost split level. `dst_pane_id` is ignored for these
    /// variants; the daemon wraps the destination tab's root.
    OuterLeft,
    OuterRight,
    OuterTop,
    OuterBottom,
}

/// Layout used when merging multiple tabs into a single new tab.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeLayout {
    /// Tile panes left-to-right (each pair joined by a horizontal split).
    TileHorizontal,
    /// Tile panes top-to-bottom (each pair joined by a vertical split).
    TileVertical,
}

/// Target layout for [`ClientMessage::RearrangeTab`]. Pane identities are
/// preserved (so sessions stay bound to the same pane id); only the
/// surrounding split tree is rebuilt.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RearrangeLayout {
    /// One row of N columns.
    Horizontal,
    /// One column of N rows.
    Vertical,
    /// Balanced binary split tree (rough square for N >= 3, but every
    /// split shares the same direction so the layout reads as a single
    /// strip with sub-strips).
    Balanced,
    /// True 2D grid. `cols` is the number of columns per row; the daemon
    /// computes rows from `ceil(N/cols)`. When `cols == 0`, the daemon picks
    /// the column count so callers that just want "make this look like a
    /// grid" don't have to do the math: `ceil(sqrt(N))` when `aspect` is
    /// `None`, and the aspect-aware best fit — the column count whose cells
    /// come closest to square — when it is `Some`. `aspect` is the pane
    /// area's width over its height, so a stored automatic grid can be
    /// re-picked when the area changes shape; it is ignored for `cols != 0`.
    Grid {
        cols: u32,
        #[serde(default)]
        aspect: Option<f32>,
    },
    /// Forward-compat fallback: a layout variant the current build doesn't
    /// know. Daemon dispatch falls back to `Balanced`. Serializes as
    /// `{"kind":"unknown"}` if ever round-tripped — daemon never
    /// constructs this directly, so the wire shouldn't see it.
    #[serde(other)]
    Unknown,
}

/// What a tab is rendering: one of six kinds. `Grid` holds a pane/split
/// tree of terminal sessions, `Diff` a read-only file diff, `Viewer` a
/// read-only file view, `Follow` a followed file, `Dashboard` the
/// sessions overview and `Costs` the subscription share report. The non-grid
/// kinds hang off this enum without
/// reshaping the tab list or invalidating pane-level operations, which
/// only apply to `Grid` tabs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabContent {
    Grid {
        grid: GridNode,
    },
    /// A read-only diff view. Identified by the
    /// (`repo`, `path`, `against`, `worktree_path`) tuple so clicking the
    /// same file in the source-control sidebar twice just focuses the
    /// existing tab instead of opening a duplicate, while two different
    /// worktrees of the same repo get their own tabs.
    Diff {
        repo_id: String,
        path: String,
        /// Selects the "old" side of the diff. Mirrors
        /// [`ClientMessage::GetFileDiff::against`]: `None` = worktree vs
        /// index (the CHANGES bucket), `Some("HEAD")` = index vs HEAD (the
        /// STAGED bucket), `Some(sha)` = that commit's content as the old
        /// side.
        against: Option<String>,
        /// `None` = the registered repo's main tree; `Some(path)` = a
        /// session worktree. Two diff tabs for the same (`repo_id`, `path`,
        /// `against`) but different `worktree_path` values are separate tabs.
        #[serde(default)]
        worktree_path: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        /// Part of the tab's identity: the same file diffed on two hosts is
        /// two tabs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// A read-only file view. Identified by `path` alone, so opening the
    /// same path twice focuses the existing tab. The path is the
    /// requesting client's own path: the daemon stores it in that client's
    /// layout and never reads the file itself.
    Viewer {
        path: String,
    },
    /// A tab that follows what `source` names as it grows. Identified by
    /// (`source`, `host`), so opening the same follow twice focuses the
    /// existing tab.
    Follow {
        source: FollowSource,
        /// The host key of a session on another daemon; `None` is this daemon.
        /// Part of the tab's identity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// The Dashboard: an overview of every session, with no fields of its own.
    Dashboard,
    /// The Costs report: the subscription share by day, repository and
    /// session, with no fields of its own.
    Costs,
    /// The Plan board: the Linear issues of the host's repos, with no fields
    /// of its own.
    Plan,
    /// Forward-compat fallback: a tab kind the current build does not know.
    /// Its fields are dropped, so it re-serializes as `{"kind":"unknown"}`.
    #[serde(other)]
    Unknown,
}

/// What a [`TabContent::Follow`] tab follows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FollowSource {
    /// A session's file. `path` is the path as the session's daemon resolves
    /// it, the same path [`ClientMessage::TailFile`] takes.
    File { session_id: String, path: String },
    /// Forward-compat fallback: a source the current build does not know.
    /// Its fields are dropped, so it re-serializes as `{"kind":"unknown"}`.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TabEntry {
    pub id: String,
    pub name: String,
    pub content: TabContent,
    pub created_at: DateTime<Utc>,
    /// The layout type this tab was last arranged with by a picker (Rearrange
    /// or the first-connect chooser), kept while the user has not resized its
    /// panes since. `Some` means untouched since that pick: the daemon rebuilds
    /// the same layout type whenever a pane is added or removed. `None` means
    /// never picked, or touched since (a divider drag, a same-tab move).
    pub picked_layout: Option<RearrangeLayout>,
}

impl TabEntry {
    /// Borrow the underlying grid when this tab is a [`TabContent::Grid`].
    /// Returns `None` for non-grid tab kinds; callers that mutate panes
    /// must error with a clear message when this returns `None`.
    #[must_use]
    pub fn grid(&self) -> Option<&GridNode> {
        match &self.content {
            TabContent::Grid { grid } => Some(grid),
            TabContent::Diff { .. }
            | TabContent::Viewer { .. }
            | TabContent::Follow { .. }
            | TabContent::Dashboard
            | TabContent::Costs
            | TabContent::Plan
            | TabContent::Unknown => None,
        }
    }

    /// Mutable counterpart to [`Self::grid`].
    pub fn grid_mut(&mut self) -> Option<&mut GridNode> {
        match &mut self.content {
            TabContent::Grid { grid } => Some(grid),
            TabContent::Diff { .. }
            | TabContent::Viewer { .. }
            | TabContent::Follow { .. }
            | TabContent::Dashboard
            | TabContent::Costs
            | TabContent::Plan
            | TabContent::Unknown => None,
        }
    }
}

// Custom Deserialize so legacy `state.json` files written before the
// TabContent split (top-level `grid` field, no `content`) still load.
// Newer files have `content` and we use it directly.
impl<'de> Deserialize<'de> for TabEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            id: String,
            name: String,
            #[serde(default)]
            content: Option<TabContent>,
            #[serde(default)]
            grid: Option<GridNode>,
            created_at: DateTime<Utc>,
            #[serde(default)]
            picked_layout: Option<RearrangeLayout>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let content = match (raw.content, raw.grid) {
            (Some(c), _) => c,
            (None, Some(grid)) => TabContent::Grid { grid },
            (None, None) => {
                return Err(serde::de::Error::custom(
                    "tab entry missing both `content` and legacy `grid`",
                ));
            }
        };
        Ok(TabEntry {
            id: raw.id,
            name: raw.name,
            content,
            created_at: raw.created_at,
            picked_layout: raw.picked_layout,
        })
    }
}

// ---------------------------------------------------------------------------
// Presets and prompt injection
// ---------------------------------------------------------------------------

/// One step in a [`PromptInjector`] script. Steps run in declaration order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InjectorStep {
    /// Wait `ms` milliseconds before the next step.
    Delay { ms: u32 },
    /// Write raw bytes to the PTY master. Base64 to keep the JSON wire safe
    /// for control sequences (e.g. Shift+Tab is `\x1b[Z` → `"G1ta"`).
    Write { data_b64: String },
    /// Write UTF-8 text to the PTY master. When `newline` is true, a single
    /// `\r` (carriage return) is appended — that's what TUIs expect for the
    /// Enter key.
    Text { content: String, newline: bool },
    /// Forward-compat fallback: a step kind the current build doesn't know.
    /// The injector runtime skips Unknown steps with a warn log. Daemon
    /// never constructs this directly.
    #[serde(other)]
    Unknown,
}

/// Scripted PTY input fed to a freshly spawned interactive session after the
/// PTY comes up. Used by the preset launcher to enter the agent's plan mode and
/// submit a prompt without relying on the `-p` CLI arg (which submits
/// immediately and disables plan mode). Standalone outside presets: any
/// `SpawnRequest` can carry one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PromptInjector {
    pub steps: Vec<InjectorStep>,
    /// Optional substring (case-insensitive) the daemon expects to see in
    /// the rendered TUI after the pre-input portion of `steps` runs. When
    /// set, the daemon re-sends the pre-input keystrokes if the marker
    /// doesn't appear in a short window. Copied from
    /// [`InjectorTemplate::verify_mode_marker`] by `build_injector`. The
    /// pre-input portion is identified at runtime as the contiguous run
    /// of steps after the leading startup `Delay` (if any) and before the
    /// prompt-text `Text` step.
    #[serde(default)]
    pub verify_mode_marker: Option<String>,
    /// How a leading `Delay` step decides the program is ready for input.
    #[serde(default)]
    pub startup: InjectorStartup,
}

/// How a [`PromptInjector`]'s leading `Delay` step waits for the program it
/// types into. The step's `ms` is the cap either way.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InjectorStartup {
    /// An agent's TUI: at least 3 s, then 1.5 s of quiet once 1 KiB has
    /// printed, capped at `ms` or 15 s, whichever is longer.
    #[default]
    AgentTui,
    /// A shell prompt: 300 ms of quiet once the shell has printed more than
    /// a lone terminal query, capped at `ms`.
    ShellPrompt,
    /// A rule from a newer client; waits as [`Self::AgentTui`] does.
    #[serde(other)]
    Unknown,
}

/// Template form of [`PromptInjector`] used inside a [`PresetEntry`]. The
/// daemon composes a per-session `PromptInjector` by prefixing a
/// `Delay { ms: startup_delay_ms }`, then `pre_input`, then a `Text` step
/// holding the rendered prompt, then `post_input`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InjectorTemplate {
    /// Time to wait after the PTY spawns before sending any keystrokes.
    /// Lets the agent's TUI finish painting its first frame.
    pub startup_delay_ms: u32,
    /// Steps sent before the prompt text. Typical use: keystrokes to enter
    /// plan mode.
    pub pre_input: Vec<InjectorStep>,
    /// Steps sent after the prompt text. Typical use: a small delay then
    /// `{ kind: "text", content: "", newline: true }` to submit.
    pub post_input: Vec<InjectorStep>,
    /// Optional substring (case-insensitive) the daemon expects to see in
    /// the rendered TUI after `pre_input` runs. When set, the injector
    /// scans PTY output for the marker; if absent within a short window,
    /// it re-sends `pre_input` and checks again (up to a few attempts)
    /// before falling through. Lets a Plan-Mode preset self-heal when
    /// the Shift+Tab keystrokes are dropped because the agent wasn't yet
    /// listening. `None` (or absent in JSON) disables verification.
    #[serde(default)]
    pub verify_mode_marker: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresetTarget {
    Repo { repo_id: String },
    Workspace { workspace_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PresetLaunchJobStatus {
    Resolving,
    RunningScripts,
    Spawning,
    Completed,
    Cancelled,
    Failed,
    #[serde(other)]
    Unknown,
}

fn default_preset_launch_job_status() -> PresetLaunchJobStatus {
    PresetLaunchJobStatus::Resolving
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetLaunchJobSnapshot {
    pub job_id: String,
    pub preset_id: String,
    pub target: PresetTarget,
    #[serde(default)]
    pub total: u32,
    #[serde(default)]
    pub launched: u32,
    #[serde(default)]
    pub created_session_ids: Vec<String>,
    #[serde(default)]
    pub created_tab_ids: Vec<String>,
    #[serde(default = "default_preset_launch_job_status")]
    pub status: PresetLaunchJobStatus,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub current_tab_id: Option<String>,
}

/// Where the launcher draws its list of prompts from for a single run.
/// Declared on the preset to constrain what the launch dialog offers, and
/// echoed back as [`LaunchPresetSource`] with concrete values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresetPromptSource {
    /// User picks a `.txt`/`.md` file at launch.
    File,
    /// Scan a repo-relative directory; one prompt per `.md` file found.
    /// Prompts are file references (e.g. `@docs/plans/open-issues/foo.md`)
    /// so the templated message can ask the agent to read them.
    Folder { relative_path: String },
    /// User types prompts directly into a textarea. Same bullet/paragraph
    /// parsing as `File`.
    Inline,
    /// User types a comma-separated list of GitHub issue numbers, with
    /// contiguous inclusive ranges allowed (e.g. `123-127, 131, 134-136`).
    /// The daemon expands the spec into one prompt per issue; each prompt is
    /// a `GitHub issue #<n>` reference (the spawned session fetches the issue
    /// body itself via `gh` / the GitHub MCP).
    GithubIssues,
}

/// Concrete prompt-source picked at launch time. Mirrors
/// [`PresetPromptSource`] but with the chosen paths/text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchPresetSource {
    File {
        path: String,
    },
    Folder {
        path: String,
    },
    Inline {
        prompts: Vec<String>,
    },
    /// Raw issue spec as typed by the user (e.g. `123-127, 131, 134-136`).
    /// The daemon parses + expands it at resolve time.
    GithubIssues {
        spec: String,
    },
}

/// Where the variable's value comes from. Pure data shape — the daemon
/// resolves these at launch time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresetVariableKind {
    /// Free-form text. Source: launch dialog (when `prompt_at_launch` is
    /// true) or `default` (otherwise).
    Text,
    /// File path picker in the launch dialog; the value is the chosen path.
    FilePath {
        #[serde(default)]
        extensions: Vec<String>,
    },
    /// Folder path picker in the launch dialog.
    FolderPath,
    /// Read the named environment variable from the daemon's process env.
    /// Empty if the env var is missing.
    EnvVar { name: String },
    /// A fixed path string with `${ENV_VAR}` / `%ENV_VAR%` env expansion and
    /// `{repo_root}` substitution applied. Useful for "the log file always
    /// lives at this OS-conventional spot" cases.
    LiteralPath { path: String },
    /// Run a child process (cwd = repo root) and capture its output as the
    /// variable's value. `args` support `{var_name}` substitution from
    /// earlier-resolved variables, plus the same `${ENV}` / `%ENV%` /
    /// `{repo_root}` expansions as `LiteralPath`. When `extract_pattern` is
    /// set, the trimmed stdout is matched against it and the first capture
    /// group is used; otherwise the value is the trimmed stdout.
    ///
    /// Always runs via the daemon's [`ClientMessage::ResolvePresetScripts`]
    /// round-trip, *after* the user reviews the rendered command + args on
    /// the launch dialog's preview stage. The daemon never auto-runs a
    /// script as a side effect of plain variable resolution — that's the
    /// security gate.
    Script {
        cmd: String,
        #[serde(default)]
        args: Vec<String>,
        /// Regex applied to trimmed stdout; first capture group becomes the
        /// value. On compile error or no match → resolution fails. `None`
        /// means "use trimmed stdout verbatim".
        #[serde(default)]
        extract_pattern: Option<String>,
        /// Process timeout. Default `60_000` ms.
        #[serde(default = "default_script_timeout_ms")]
        timeout_ms: u32,
        /// When `Some(name)`, the script is silently skipped (variable
        /// resolves to empty) if the earlier-declared variable `name`
        /// resolved to an empty string. Lets a preset gate an optional
        /// fetch on a user-typed input (e.g. "only fetch prod logs when
        /// the user fills in the minutes window").
        #[serde(default)]
        skip_if_empty: Option<String>,
    },
    /// A checkbox in the launch wizard. When checked, resolves to `value`
    /// (with the same `${ENV}` / `%ENV%` / `{repo_root}` expansion as
    /// `LiteralPath`); when unchecked, resolves to an empty string so any
    /// footer line referencing it is omitted. The variable's `default`
    /// (`"true"` / `"false"`) sets the initial checkbox state. Lets a preset
    /// offer an opt-in attachment (e.g. a log file) instead of always
    /// appending it.
    Toggle { value: String },
    /// Forward-compat fallback: a variable kind the current build doesn't
    /// know. Preset resolution treats this as a hard error since we can't
    /// compute the value. Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

fn default_script_timeout_ms() -> u32 {
    60_000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetVariable {
    /// Referenced in templates as `{name}`.
    pub name: String,
    /// Human label used by the launch dialog when prompting.
    pub label: String,
    pub kind: PresetVariableKind,
    /// When true, the launch dialog asks the user for this value. When
    /// false, the daemon resolves it silently (typical for `EnvVar` and
    /// `LiteralPath`).
    #[serde(default)]
    pub prompt_at_launch: bool,
    /// Optional pre-fill / fallback. For `prompt_at_launch = false`
    /// variables, used as the value when the kind doesn't otherwise resolve.
    #[serde(default)]
    pub default: Option<String>,
    /// When true, an empty/missing value is acceptable and the variable
    /// renders as empty (and is skipped in `context_footer_lines`).
    #[serde(default)]
    pub optional: bool,
}

/// One line of the optional context footer appended to each rendered prompt.
/// Emitted as `"<label>: <value>"`; omitted entirely if `variable` resolves
/// to an empty string.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FooterLine {
    pub label: String,
    pub variable: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TabLayout {
    /// One row of N panes, joined by horizontal splits at every level.
    TileHorizontal,
    /// One column of N panes.
    TileVertical,
    /// Balanced binary tree with a horizontal primary direction. Every
    /// split shares the same direction so the result is a horizontal
    /// strip with uneven column widths — not a true 2D grid.
    BalancedHorizontal,
    /// Balanced binary tree, vertical primary direction. Same caveat
    /// as `BalancedHorizontal`.
    BalancedVertical,
    /// True 2D grid. Daemon auto-picks `ceil(sqrt(N))` columns and lays
    /// panes out row-major; the result is a rows-of-columns split tree
    /// that actually looks like a grid in the UI. Recommended for
    /// preset launches with `N >= 3`.
    AutoGrid,
    /// Forward-compat fallback: a layout the current build doesn't know.
    /// Preset rendering falls back to `BalancedHorizontal` (the safest
    /// known shape — fans the panes out without making strong claims
    /// about orientation). Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

/// How a preset launch arranges its N spawned sessions in the tab bar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabGroupingConfig {
    /// No grouping. Sessions land in the sidebar only.
    None,
    /// Pack sessions into one or more new tabs. When the per-tab cap is hit,
    /// a fresh tab is allocated with `" 2"`, `" 3"`, ... suffixed to the
    /// base name.
    NewTab {
        layout: TabLayout,
        /// Optional cap. `None` = unlimited (one tab for the whole batch).
        /// The daemon refuses 0: a preset file setting it fails to load,
        /// and a launch override of 0 fails the launch.
        #[serde(default)]
        max_panes_per_tab: Option<u32>,
        /// Optional override for the tab's base name. When `None`, daemon
        /// uses the preset's `name`. Same template placeholders as
        /// `session_label_template` (no `{prompt}`).
        #[serde(default)]
        tab_name_template: Option<String>,
    },
}

/// Preset definition. Lives on disk in a repo's `.rustling-tulip/presets.json`
/// (as a JSON array of these); the daemon parses + ships to clients via the
/// [`DaemonMessage::Presets`] response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetEntry {
    /// Stable id within a repo (author-chosen). Used by `LaunchPreset` to
    /// reference this preset.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Repo this preset was loaded from. Set by the daemon at load time;
    /// users do not write this in the preset file. For workspace listings,
    /// this is the member repo that contributed the preset.
    #[serde(default)]
    pub source_repo_id: String,
    pub prompt_sources: Vec<PresetPromptSource>,
    /// Template applied to each raw prompt. `{prompt}` is substituted with
    /// the raw prompt; other placeholders are also supported (see
    /// daemon-side renderer).
    pub prompt_template: String,
    #[serde(default)]
    pub context_footer_lines: Vec<FooterLine>,
    #[serde(default)]
    pub variables: Vec<PresetVariable>,
    /// Template for branch names. Placeholders: `{date}`, `{datetime}`,
    /// `{index}` (1-based), `{slug}`, `{stem}`, `{repo}`, plus custom vars.
    pub branch_template: String,
    /// Template for session labels in the sidebar. Defaults to a generic
    /// `"<preset name> {index}"` when omitted.
    #[serde(default)]
    pub session_label_template: Option<String>,
    /// When `None`, the daemon falls back to the source repo's
    /// [`RepoEntry::default_use_worktree`] at launch time.
    #[serde(default)]
    pub default_use_worktree: Option<bool>,
    /// The agent the preset's sessions run and its options; `None` runs the
    /// daemon's default agent with its default options.
    #[serde(default)]
    pub agent: Option<AgentSelection>,
    pub tab_grouping: TabGroupingConfig,
    pub injector: InjectorTemplate,
    /// Pause between successive session spawns. Default 3000ms matches
    /// yaat's pacing; the value avoids overlapping git worktree adds.
    #[serde(default = "default_stagger_ms")]
    pub stagger_ms: u32,
}

fn default_stagger_ms() -> u32 {
    3000
}

/// One cloneable layout offered in the first-connect chooser.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClonableLayout {
    pub client_id: String,
    /// Display label (e.g. the other machine's hostname), if it reported one.
    pub name: Option<String>,
}

/// One client's layout on a host, as [`DaemonMessage::HostLayouts`] lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostLayout {
    /// The client that made the layout.
    pub client_id: String,
    /// The client's name for its machine; `None` when the client sent none.
    #[serde(default)]
    pub name: Option<String>,
    pub tabs: Vec<TabEntry>,
}

/// How a client wants to seed its brand-new per-client layout, chosen at first
/// connect. Grows over time, so it carries a catch-all `Unknown` so an older
/// daemon keeps decoding a newer client's choice (falls back to empty).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InitLayoutKind {
    /// Start with no tabs; curate from scratch.
    Empty,
    /// Adopt the pre-per-client global layout (offered once after upgrade).
    CloneLegacy,
    /// Deep-copy another client's current layout (fresh pane ids, same
    /// session ids).
    CloneClient { client_id: String },
    /// One tab holding a pane per currently-running session.
    AllSessions,
    #[serde(other)]
    Unknown,
}

/// Why a pairing window ended, carried by [`DaemonMessage::PairingEnded`].
/// Retired with LAN pairing: it stays decodable, and the daemon never sends
/// it. Serialized as a `snake_case` string with a catch-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingEndReason {
    /// A device completed pairing with the code.
    Paired,
    /// The code's time-to-live elapsed before anyone paired.
    Expired,
    /// The host cancelled pairing.
    Cancelled,
    /// Too many wrong codes were submitted; the window was invalidated.
    TooManyAttempts,
    #[serde(other)]
    Unknown,
}

/// An environment variable's name and the scopes it is set in, as
/// [`DaemonMessage::EnvNames`] lists it. It never carries the value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvName {
    pub name: String,
    /// The scopes holding a non-empty value, highest priority first.
    pub scopes: Vec<EnvScope>,
}

/// One folder a session's link paths may lie in, as
/// [`DaemonMessage::SessionFolders`] lists it. A hint: the daemon's check at
/// fetch time is the boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionFolder {
    /// The registered repo to name when fetching from this folder.
    pub repo_id: String,
    pub repo_name: String,
    /// The folder, in git's or the registry's spelling.
    pub path: String,
}

/// What a [`ClientMessage::StatPath`] path names, as [`DaemonMessage::PathStat`]
/// reports it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// A regular file.
    File,
    /// A folder.
    Dir,
    /// Nothing there, or a path the daemon refused (one resolving outside
    /// the root included), which it never tells apart from a missing one.
    Missing,
    /// Something inside the root that is neither a file nor a folder.
    Other,
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}

/// One path a [`ClientMessage::StatPaths`] asks about.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StatTarget {
    /// `path` in a registered repo or one of its worktrees, resolved exactly
    /// as [`ClientMessage::StatPath`] resolves it.
    Repo {
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// `path`, an absolute path on the host, resolved exactly as
    /// [`ClientMessage::StatHostPath`] resolves it. Sent only to a daemon
    /// listing [`FEATURE_HOST_PATHS`].
    Host { path: String },
    /// A target this build does not know; answered [`PathKind::Missing`].
    #[serde(other)]
    Unknown,
}

/// What one target of a [`ClientMessage::StatPaths`] names, as
/// [`DaemonMessage::PathStats`] reports it: the fields mean what
/// [`DaemonMessage::PathStat`]'s do.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathStatEntry {
    pub kind: PathKind,
    /// Its size in bytes for a file, 0 for anything else.
    pub size: u64,
    /// When it last changed, in milliseconds since the Unix epoch (UTC),
    /// when the host can say; absent from a host that cannot, and from a
    /// missing or refused path.
    #[serde(default)]
    pub modified: Option<i64>,
}

/// The OS a host runs, as [`DaemonMessage::HostInfo`] reports it: it sets
/// how the host's paths are spelled.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostOsKind {
    Windows,
    #[serde(rename = "macos")]
    MacOs,
    Linux,
    /// An OS this build does not know.
    #[serde(other)]
    Unknown,
}

/// One entry of a host folder, as [`DaemonMessage::DirListing`] lists it.
/// `kind`, `size` and `modified` describe what a link points to; a link
/// whose target is missing is listed with `link` set and
/// [`PathKind::Missing`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirEntry {
    /// The entry's file name.
    pub name: String,
    pub kind: PathKind,
    /// The size in bytes of a file, 0 for anything else.
    pub size: u64,
    /// When it last changed, in milliseconds since the Unix epoch (UTC), when
    /// the host can say.
    pub modified: Option<i64>,
    /// The entry is a link (a symlink or a junction).
    #[serde(default)]
    pub link: bool,
    /// The host hides it: the hidden attribute on Windows, a leading `.`
    /// elsewhere.
    #[serde(default)]
    pub hidden: bool,
}

/// Where an environment variable is set.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EnvScope {
    /// The daemon's own process environment.
    Process,
    /// The user's persistent environment (`HKCU\Environment` on Windows).
    User,
    /// The machine's environment (`HKLM\...\Session Manager\Environment` on
    /// Windows).
    System,
    /// A scope from a newer daemon.
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Device pairing
// ---------------------------------------------------------------------------

/// A secret that never prints in `{:?}`.
///
/// Serialized as a bare JSON string, so a code or token field stays a plain
/// string on the wire. `Debug` prints `Secret(<redacted>)`, so a message
/// carrying one can be logged with `{:?}` without leaking it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// How a device receives pushes, tagged by `kind`. A kind this build does not
/// know decodes as `Unknown`, so a newer client's registration keeps the
/// message decoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PushRegistration {
    /// An APNs registration from the native phone app: its device token, the
    /// APNs environment the token came from, and the `p256dh` and `auth` keys
    /// of the key pair the relay push is encrypted to. `token` and `auth`
    /// never print in `{:?}`.
    Apns {
        token: Secret,
        environment: ApnsEnvironment,
        p256dh: String,
        auth: Secret,
    },
    /// An FCM registration from the native phone app: its device token and
    /// the `p256dh` and `auth` keys of the key pair the relay push is
    /// encrypted to. `token` and `auth` never print in `{:?}`.
    Fcm {
        token: Secret,
        p256dh: String,
        auth: Secret,
    },
    #[serde(other)]
    Unknown,
}

/// Which APNs environment a device token came from. Serialized as a
/// `snake_case` string with a catch-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApnsEnvironment {
    /// A `TestFlight` or store build's token.
    Production,
    /// An Xcode debug build's token.
    Sandbox,
    #[serde(other)]
    Unknown,
}

/// The plaintext of a relay push, end-to-end encrypted from the daemon to
/// the phone: serde JSON, so both sides share one definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushNotice {
    /// The format version, 1.
    pub v: u32,
    /// What the push tells the phone.
    pub kind: PushNoticeKind,
    /// The alert's title.
    pub title: String,
    /// The session's label.
    pub body: String,
    /// The session the push is about.
    pub session_id: String,
    /// The tailnet name the app paired with; absent when the daemon's
    /// tailnet listener is not serving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The Needs you count.
    pub badge: u32,
    /// For `needs_you` and `cleared`, the `status_since` of the wait the
    /// notice is about, so the app can tell a clear of an older wait from
    /// the current one; absent for `finished`, and when the session had no
    /// `status_since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_since: Option<DateTime<Utc>>,
    /// For `needs_you` and `cleared`, the ids of the host's sessions still
    /// in Needs you when the notice was built, so the phone can remove the
    /// Needs you notification of every other wait of the host that ended by
    /// `as_of`; absent for `finished`, from an older daemon,
    /// and when the list is too long for one push.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<Vec<String>>,
    /// When `waiting` was read: a wait that began later is not covered by
    /// it. Absent whenever `waiting` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<DateTime<Utc>>,
}

/// What a relay push tells the phone. Serialized as a `snake_case` string
/// with a catch-all, so a newer daemon's notice keeps decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushNoticeKind {
    /// The session needs the user.
    NeedsYou,
    /// The session's turn finished.
    Finished,
    /// The session's wait ended: the phone removes its Needs you
    /// notification. Sent as a background push, with an empty title and
    /// body, never shown.
    Cleared,
    #[serde(other)]
    Unknown,
}

/// The `PushNotice` format version this build writes.
pub const PUSH_NOTICE_VERSION: u32 = 1;

/// How a device's pairing request ended, carried by
/// [`DaemonMessage::DevicePairDecided`]. Serialized as a `snake_case` string
/// with a catch-all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePairOutcome {
    /// The owner approved the request.
    Approved,
    /// The owner declined the request.
    Denied,
    /// The request lapsed before the owner decided it.
    Expired,
    /// The same device asked again, which replaced this request.
    Superseded,
    #[serde(other)]
    Unknown,
}

/// One waiting pairing request, as [`DaemonMessage::PendingDevices`] lists it
/// for the owner's local client. It carries no code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingDevice {
    pub request_id: String,
    /// The node's `MagicDNS` name, from the connection's `whois` identity.
    pub name: String,
    /// The Tailscale login, from the connection's `whois` identity.
    pub login: String,
    /// When the device asked.
    pub asked_at: DateTime<Utc>,
    /// Whether the owner has approved it and its code is out.
    pub approved: bool,
}

/// One approved device, as [`DaemonMessage::Devices`] lists it for the
/// owner's local client. It carries no token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub name: String,
    pub login: String,
    /// When the device's token was issued.
    pub created_at: DateTime<Utc>,
    /// When the device last presented its token, if it has since.
    pub last_seen: Option<DateTime<Utc>>,
    /// Whether the device is blocked.
    pub revoked: bool,
    /// How many served tailnet connections the device has open as the
    /// reply is sent; absent means 0.
    #[serde(default)]
    pub connected: u32,
}

/// How a session's screen rules read its screen, rule by rule: the trace a
/// [`DaemonMessage::ScreenDump`] carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenExplanation {
    /// The reading: `working`, `awaiting_input`, `idle`, `keep` or
    /// `no_match`.
    pub verdict: String,
    /// The rule that decided the reading; `None` when none matched.
    #[serde(default)]
    pub winner: Option<String>,
    /// Whether the deciding rule read the terminal title.
    #[serde(default)]
    pub from_title: bool,
    /// Every rule, in the order it is evaluated.
    #[serde(default)]
    pub rules: Vec<ScreenRuleTrace>,
    /// Why the agent's rule table was refused, one line per problem; the
    /// table then holds no rule.
    #[serde(default)]
    pub rejected: Vec<String>,
}

/// What one screen rule saw in one evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRuleTrace {
    pub name: String,
    pub priority: u16,
    /// The region it reads, as `bottom_non_empty(24)`, `prompt_box_body`,
    /// `above_prompt_box(12)`, `title` or `after_last_rule`.
    pub region: String,
    /// What a hit means: `working`, `awaiting_input`, `idle` or `keep`.
    pub verdict: String,
    /// Whether the rule fired: its matcher hit and no guard did.
    #[serde(default)]
    pub matched: bool,
    /// The 0-based index of the first guard that vetoed a matcher hit.
    #[serde(default)]
    pub vetoed_by: Option<u32>,
    /// The region's lines joined with `" | "`, at most 240 characters.
    #[serde(default)]
    pub preview: String,
}

// ---------------------------------------------------------------------------
// Chat mirror
// ---------------------------------------------------------------------------

/// One row of a session's chat: the conversation as the daemon reads it off
/// the agent's transcript and screen.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatEntry {
    /// A message the user sent; `pending` until the transcript's `queued_command` or `user` record for it arrives.
    User {
        id: String,
        text: String,
        #[serde(default)]
        pending: bool,
    },
    /// One answer the agent wrote; `live` while it is still arriving.
    Answer {
        id: String,
        text: String,
        #[serde(default)]
        live: bool,
    },
    /// One line for a stretch of the agent's thinking, timed once `secs` is
    /// known.
    Thinking {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secs: Option<u32>,
    },
    /// A tool call: its `name`, a one-line `summary`, its `input` and what it
    /// returned.
    Tool {
        id: String,
        name: String,
        summary: String,
        input: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<ToolOutcome>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        /// Files the call writes or names as its log, as absolute paths
        /// (resolved against the session's working folder) when the agent
        /// knows that folder; a client may follow each with
        /// [`ClientMessage::TailFile`]. Empty for a call that names none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tail_paths: Vec<String>,
        /// What sort of work the call does, as the agent's plugin classes
        /// it; an entry without one (an older daemon) is [`ToolKind::Other`].
        /// On the wire as `tool_kind`, since `kind` is the entry's own tag.
        #[serde(default, rename = "tool_kind")]
        kind: ToolKind,
        /// What a [`ToolKind::Script`] call adds: its description, its
        /// number, its run time and its first error line. `None` for any
        /// other call, and from an older daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script: Option<ScriptFacts>,
    },
    /// A row the daemon itself wrote, such as a cleared conversation.
    System { id: String, text: String },
    /// A message another agent session sent into this one: `from` is the
    /// sender's name (or its address when it has none), `text` the message
    /// without the agent's wrapper. Read-only and never pending; it starts a
    /// turn as a user message does, but the user did not type it.
    Agent {
        id: String,
        from: String,
        text: String,
    },
    /// The card a prompt was answered with, kept as the chat's receipt.
    Receipt {
        id: String,
        question: String,
        answer: String,
    },
    /// The last row of one agent turn, carrying how long the turn took.
    TurnEnd {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    /// Forward-compat fallback: an entry kind the current build doesn't know,
    /// which the client leaves out of the chat. The daemon never constructs
    /// this directly.
    #[serde(other)]
    Unknown,
}

/// What a tool call returned: its text, and whether it ended in an error.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolOutcome {
    pub text: String,
    #[serde(default)]
    pub is_error: bool,
}

/// What a script call (one whose code runs other tools) carries beside its
/// card. The calls the script ran are the tool entries whose `parent_id` is
/// the script's id.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScriptFacts {
    /// The script's description, as the agent gave it.
    pub description: String,
    /// The agent's number for the script, when the transcript gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval: Option<u32>,
    /// Milliseconds from the call to its result, when both are timed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    /// A failed script's first error line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What sort of work a tool call does: it reads, searches, runs a command,
/// runs a script of other calls, or something else (an edit, a write, a
/// subagent task).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Search,
    Run,
    /// A script: one call whose code runs other tool calls.
    Script,
    #[default]
    Other,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One line of a session's summary view: a stretch of its chat (a turn, or a
/// window of a long turn's activity) and the chat entries it covers, from
/// `from_entry` to `to_entry` in chat order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StretchLine {
    /// The stretch's id: its turn's first entry id, `#<n>` added for the
    /// `n`th window of a long turn.
    pub id: String,
    pub from_entry: String,
    pub to_entry: String,
    /// The first time the stretch's entries carry, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    /// The last time the stretch's entries carry, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    pub text: String,
    /// Whether a model call or a fixed template wrote the line.
    pub source: SummarySource,
}

/// What the agent's input box and dialog look like right now, so the client
/// can draw the card and say whether the composer may send.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatScreen {
    pub composer: ComposerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<ChatPrompt>,
}

/// One subagent on a session's running-work strip: one its agent's last
/// `Stop` listed as running, or one only the screen counts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkSubagent {
    /// The subagent's agent id; empty for one only the screen counts.
    pub id: String,
    /// What the subagent was asked to do; empty when the agent named nothing
    /// or only the screen counts it.
    pub description: String,
    /// The subagent's agent type (`general-purpose`, `Explore`, …), when the
    /// agent named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    /// When the subagent was first reported running; `None` for one only the
    /// screen counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// Whether only the screen's count shows the subagent, with nothing the
    /// agent reported behind it.
    #[serde(default)]
    pub from_screen: bool,
}

/// One background shell on a session's running-work strip: one its agent's
/// last `Stop` listed as running, or one only the screen counts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkShell {
    /// The shell's background task id; empty for one only the screen counts.
    pub id: String,
    /// The shell's description; empty when the agent named none or only the
    /// screen counts it.
    pub description: String,
    /// The command line the shell runs, when the agent reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// When the shell was first reported running; `None` for one only the
    /// screen counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// Whether only the screen's count shows the shell, with nothing the
    /// agent reported behind it.
    #[serde(default)]
    pub from_screen: bool,
}

/// The state of the agent's input box.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ComposerState {
    /// Empty and accepting text.
    Ready,
    /// A turn is running; the box still accepts text.
    Working,
    /// Text is typed but not sent.
    Draft,
    /// A dialog owns the keyboard.
    Dialog,
    /// A full-screen overlay owns the keyboard.
    Overlay { name: String },
    /// Empty but for the agent's suggested next prompt, drawn dim; a send
    /// replaces it.
    Suggestion {
        /// The suggestion's text as the box draws it, which the agent may
        /// cut with `…` in a narrow box.
        text: String,
    },
    /// Forward-compat fallback: a state the current build doesn't know. The
    /// daemon sends it only while it has no reading of the session's screen.
    #[serde(other)]
    Unknown,
}

/// The subject of the `✦ Dismissed.` step a Heads up notice's buttons lead to.
pub const HEADS_UP_DISMISSED_SUBJECT: &str = "Dismissed.";

/// A prompt the agent is waiting on: the card the client draws over the
/// composer, and what the user may answer it with.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatPrompt {
    pub id: String,
    pub kind: ChatPromptKind,
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub options: Vec<ChatOption>,
    #[serde(default)]
    pub questions: Vec<ChatQuestionTab>,
    #[serde(default)]
    pub can_amend: bool,
    /// The rule an "Always allow" answer writes, and where it is saved, when
    /// the dialog offers one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always_allow_tip: Option<String>,
    /// Whether a digit toggles an option rather than choosing it (a multi-select question).
    #[serde(default)]
    pub multi: bool,
    /// The number of the option the cursor is on, when it is on one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
    /// The label of the prompt's adjustable row as drawn (`High effort`),
    /// which [`ChatAnswerKind::Adjust`] steps; none when it has no such row.
    /// It is not part of the prompt's identity: moving it keeps the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adjust: Option<String>,
    /// The focused option's preview, as plain rows joined by newlines, when
    /// the dialog draws one beside its options; empty when the dialog offers
    /// previews but the focused option has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// What kind of prompt a [`ChatPrompt`] is, which picks its card layout.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatPromptKind {
    /// A tool call the agent needs approved.
    Permission,
    /// An `AskUserQuestion` prompt.
    Question,
    /// The "Review your answers" step of an `AskUserQuestion` prompt.
    Review,
    /// A plan awaiting approval.
    Plan,
    /// A trust prompt for a folder the agent has not run in.
    Trust,
    /// A new MCP server the project names, waiting to be used or passed
    /// over.
    McpServer,
    /// A heads-up notice the agent raised.
    HeadsUp,
    /// The agent's model picker: a row picks the model for this session.
    ModelPicker,
    /// A yes-or-no confirmation the agent asks before acting.
    Confirm,
    /// A full-screen view the agent drew over its prompt, which the chat can only close.
    Overlay,
    /// Forward-compat fallback: a kind the current build doesn't know.
    /// Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

/// What a [`DaemonMessage::SessionNotice`] tells the user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionNoticeKind {
    /// A prompt for the main conversation came up while an agent's view
    /// was open with a draft in the box and a draft already stashed, so the
    /// terminal was left on the agent: the main agent is waiting there.
    WaitingInMain,
    /// A draft typed in the view of the agent described as `agent` was put
    /// back in the main conversation's box, since that agent has finished.
    DraftReturnedToMain {
        /// The agent's description, as the rule over its view showed it.
        agent: String,
    },
    /// Forward-compat fallback: a notice the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One numbered choice on a prompt card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatOption {
    pub number: u32,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub selected: bool,
}

/// One tab of a multi-question prompt, and whether it has been answered.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatQuestionTab {
    pub label: String,
    #[serde(default)]
    pub answered: bool,
    /// Whether this is the question on screen.
    #[serde(default)]
    pub current: bool,
}

/// How the user answered the prompt card.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatAnswerKind {
    /// Pick the numbered option.
    Option { number: u32 },
    /// Flip the numbered checkbox.
    Toggle { number: u32 },
    /// Answer the question and move on.
    Submit,
    /// Answer with text the user typed instead of an option.
    TypeSomething { text: String },
    /// Allow, and tell the agent this alongside.
    AllowWithText { text: String },
    /// Deny, and tell the agent this alongside.
    DenyWithText { text: String },
    /// Go back to the previous question.
    Back,
    /// Skip this question.
    Skip,
    /// Move the prompt's adjustable row ([`ChatPrompt::adjust`]) one step
    /// up (`raise`) or down, leaving the prompt up.
    Adjust { raise: bool },
    /// Bring a notice's hidden choices on screen, leaving it up.
    Reveal,
    /// Forward-compat fallback: an answer kind the current build doesn't
    /// know. Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Connection origin and accounts
// ---------------------------------------------------------------------------

/// Where the daemon sees a connection come from, as `Welcome.origin` reports
/// it: the loopback listener (this machine, the SSH bridge included) or the
/// tailnet listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionOrigin {
    /// Accepted on the loopback listener.
    Local,
    /// Accepted on the tailnet listener.
    Remote,
    /// Forward-compat fallback: an origin the current build doesn't know.
    /// The daemon never sends this.
    #[serde(other)]
    Unknown,
}

/// What kind of program opened a connection, as `Hello.client_kind` reports
/// it: the desktop client, the phone app, or a kind a later release adds. A
/// command-line tool sends none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// The desktop client.
    Native,
    /// The phone app.
    Phone,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// How an account signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Oauth,
    ApiKey,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// What the last usage poll of an account found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountUsageStatus {
    Ok,
    TokenExpired,
    ApiKey,
    ReloginRequired,
    ForeignCredential,
    NoCredentials,
    StoreUnwritable,
    Unavailable,
    /// Forward-compat fallback: a status the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One usage window of an account: how much of it is used, in percent (100
/// or more is exhausted), and when it resets, if known.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUsageWindow {
    pub pct: f64,
    #[serde(default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// A per-model limit of an account, in the shape of [`AccountUsageWindow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountModelLimit {
    pub model: String,
    pub pct: f64,
    #[serde(default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// An account's extra (paid) usage: whether it is on, whether the user turned
/// it off, whether its spend limit is reached, the monthly limit (`None` with
/// extra usage on means uncapped), what this period spent, its currency and
/// when the monthly spend resets. Amounts are in major currency units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountExtraUsage {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub user_disabled: bool,
    #[serde(default)]
    pub spend_limit_reached: bool,
    #[serde(default)]
    pub limit: Option<f64>,
    /// What this period spent, in major currency units.
    #[serde(default)]
    pub used: Option<f64>,
    /// The spend's currency, such as `USD`.
    #[serde(default)]
    pub currency: Option<String>,
    /// When the monthly spend resets.
    #[serde(default)]
    pub resets_at: Option<DateTime<Utc>>,
}

/// An account's prepaid credit balance as last read: `amount_minor / 10^exponent` in `currency`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountPrepaid {
    /// The balance in minor units, such as cents.
    pub amount_minor: i64,
    /// How many decimal places the minor unit is.
    pub exponent: u32,
    /// The balance's currency; `None` for an organization with no prepaid balance.
    #[serde(default)]
    pub currency: Option<String>,
    /// Whether the organization tops its balance up on its own; `None` when not known.
    #[serde(default)]
    pub auto_reload: Option<bool>,
    /// When the balance was read.
    #[serde(default)]
    pub fetched_at: Option<DateTime<Utc>>,
}

/// One account as the host knows it, for display. It never carries a token,
/// a key or any other credential.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountSnapshot {
    /// The account's number in the host's account store.
    pub number: u32,
    pub email: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub organization_name: Option<String>,
    pub kind: AccountKind,
    /// Whether this is the account in use.
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub disabled: bool,
    pub status: AccountUsageStatus,
    #[serde(default)]
    pub five_hour: Option<AccountUsageWindow>,
    #[serde(default)]
    pub seven_day: Option<AccountUsageWindow>,
    #[serde(default)]
    pub model_limits: Vec<AccountModelLimit>,
    #[serde(default)]
    pub extra_usage: Option<AccountExtraUsage>,
    /// The prepaid credit balance, once a read of it has succeeded.
    #[serde(default)]
    pub prepaid: Option<AccountPrepaid>,
    /// The owner allows the auto-switch engine to spend this account's
    /// prepaid credits when it falls back to paid usage.
    #[serde(default)]
    pub may_spend_credits: bool,
    /// When the usage shown was fetched.
    #[serde(default)]
    pub fetched_at: Option<DateTime<Utc>>,
    /// The last poll's failure, such as `http-429`.
    #[serde(default)]
    pub error: Option<String>,
}

/// A usage window the fleet verdict speaks of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FleetWindow {
    FiveHour,
    SevenDay,
    /// Forward-compat fallback: a window the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// Whether the accounts together last the coming week at their present rate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetVerdict {
    /// The window the first gap belongs to.
    pub window: FleetWindow,
    /// How many accounts are in the pool.
    pub members: u32,
    /// How many accounts are on the timeline.
    pub accounts: u32,
    /// The pooled remaining allowance, in 5-hour points.
    pub remaining: f64,
    /// The summed rate per hour, in the points of `rate_window`.
    pub rate: f64,
    pub rate_window: FleetWindow,
    /// Whether the timeline has a gap.
    #[serde(default)]
    pub runs_dry: bool,
    /// When the first gap starts.
    #[serde(default)]
    pub blocked_at: Option<DateTime<Utc>>,
    /// When the first gap ends.
    #[serde(default)]
    pub resumes_at: Option<DateTime<Utc>>,
    /// The earliest reset among the accounts.
    #[serde(default)]
    pub first_reset: Option<DateTime<Utc>>,
}

/// How auto-switch picks the account to switch to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutoSwitchStrategy {
    /// The account with the most headroom.
    #[default]
    Best,
    /// The account whose weekly window resets soonest.
    ConsumeFirst,
    /// Forward-compat fallback: a strategy the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// The host's auto-switch engine as it stands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoSwitchState {
    pub enabled: bool,
    /// The usage, in percent, at which the engine switches away.
    pub threshold_pct: f64,
    /// How far, in percentage points, usage must fall back before an account
    /// counts as recovered.
    pub hysteresis_pct: f64,
    /// The least time between two switches, in seconds.
    pub cooldown_secs: u64,
    /// How the engine picks the account to switch to.
    #[serde(default)]
    pub strategy: AutoSwitchStrategy,
    /// The span the fleet forecast's usage rise is read over, in minutes;
    /// `None` from a daemon that does not send it.
    #[serde(default)]
    pub rate_window_minutes: Option<u32>,
    /// Why the engine is paused (the lease holder, or the store's refusal);
    /// `None` while it runs.
    #[serde(default)]
    pub paused_reason: Option<String>,
    #[serde(default)]
    pub warm_up_done: bool,
    /// The engine's last decision, as it names it.
    #[serde(default)]
    pub last_decision: Option<String>,
    #[serde(default)]
    pub fleet_verdict: Option<FleetVerdict>,
}

/// What happened to the host's accounts, as [`DaemonMessage::AccountEvent`]
/// carries it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountEventKind {
    /// The login moved from account `from` (`None` when it was no stored
    /// account) to account `to`. `trigger` names what moved it: `manual`
    /// for a user's switch, or the engine's reason, such as `at-limit`.
    Switched {
        from: Option<u32>,
        to: u32,
        trigger: String,
    },
    /// Every account is out of usage; `earliest_reset_at` is the first reset
    /// among them, when known.
    AllExhausted {
        #[serde(default)]
        earliest_reset_at: Option<DateTime<Utc>>,
    },
    /// Account `number` is held out of switching.
    Quarantined { number: u32 },
    /// Account `number` is back in switching.
    Unquarantined { number: u32 },
    /// The auto-switch engine stopped and will not run again until the
    /// daemon restarts; `message` says why.
    Halted { message: String },
    /// Forward-compat fallback: an event the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// Where a daemon-driven account login stands, as
/// [`DaemonMessage::AccountLogin`] carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountLoginState {
    /// The login's terminal session is running; the user finishes the
    /// login in it.
    Started,
    /// The login finished and its account is in the store.
    Succeeded,
    /// The login ended without an account; `message` says why.
    Failed,
    /// The login was cancelled, stopped or ended by the daemon's shutdown;
    /// `message` says which when it was not the user's cancel.
    Cancelled,
    /// Forward-compat fallback: a state the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One performance sample ([`DaemonMessage::Perf`]). CPU is a percent of
/// the whole machine (every core together is 100); memory is in bytes. A
/// CPU figure is `None` when the daemon has no earlier reading to measure
/// against, as in the first sample after a subscribe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfSample {
    /// When the sample was read.
    pub at: DateTime<Utc>,
    /// The daemon's sampling interval, so a client sizes its history.
    #[serde(default)]
    pub interval_ms: u32,
    /// The machine as a whole.
    #[serde(default)]
    pub machine: MachineSample,
}

/// The machine's CPU and memory in a [`PerfSample`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MachineSample {
    #[serde(default)]
    pub cpu_percent: Option<f32>,
    #[serde(default)]
    pub mem_used_bytes: u64,
    #[serde(default)]
    pub mem_total_bytes: u64,
}

/// The host's gate slots as the Gates view shows them
/// ([`DaemonMessage::GateState`]): the daemon's own types, converted from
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
    /// Why the remote configuration was ignored, or that it is absent while
    /// a remote claim exists.
    #[serde(default)]
    pub problem: Option<String>,
    #[serde(default)]
    pub slots: Vec<GateSlot>,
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

/// The costs report a daemon keeps ([`DaemonMessage::Costs`]): the
/// subscriptions' share split by the usage weights into repos, local days and
/// sessions, beside what the same use would cost at API prices.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsReport {
    /// The Today, 7 days, 30 days and All tiles.
    pub tiles: CostsTiles,
    /// The saved accounts' monthly prices over the days in the current UTC
    /// month, in US dollars: the dashed subscriptions line of the bars.
    pub subscriptions_per_day_usd: f64,
    /// The 30 local days ending today, oldest first.
    #[serde(default)]
    pub bars: Vec<CostsBar>,
    /// The By repository table, sorted by 30-day share, highest first, then
    /// name; the row no repository matched last.
    #[serde(default)]
    pub by_repository: Vec<CostsRepoRow>,
    /// The By day table: the 30 local days ending today, newest first.
    #[serde(default)]
    pub by_day: Vec<CostsDayRow>,
    /// The By session table for each of today, 7 days and 30 days.
    pub by_session: CostsSessionLists,
    /// The monthly price used for each account.
    #[serde(default)]
    pub accounts: Vec<CostsAccount>,
    /// Every non-empty account identity this report counted, sorted by
    /// identity: with `subscription` set for an account this host still saves
    /// and did not skip, and with the spans of hours whose share it counted
    /// for that identity, oldest first. An identity with hours here but no
    /// longer saved is listed with its spans and `subscription: false`.
    #[serde(default)]
    pub counted: Vec<CostsCounted>,
    /// When counting began: the later of the share's and the weights' first
    /// hour; `None` while either has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// The name of the provider the `dispatch_usd` figures are spent at, for
    /// display; `None` from a daemon that reads no dispatched runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_label: Option<String>,
}

/// The four tiles of a [`CostsReport`]: today, the 7 and 30 local days ending
/// today, and every hour counted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsTiles {
    pub today: CostsTile,
    pub week: CostsTile,
    pub month: CostsTile,
    pub all: CostsTile,
}

/// One tile: a range's share and API figures in US dollars, what the
/// subscriptions cost over its days, and whether it is partly counted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsTile {
    /// The range's part of the subscriptions' price.
    pub share_usd: f64,
    /// What the range's use would cost at API prices.
    pub api_usd: f64,
    /// What dispatched runs spent at [`CostsReport::dispatch_label`]'s
    /// provider in the range; not part of the share.
    #[serde(default)]
    pub dispatch_usd: f64,
    /// What the subscriptions cost over the range's days; `None` for All.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscriptions_usd: Option<f64>,
    /// The range starts before counting did, or an account has no readings
    /// for part of it.
    pub partly_counted: bool,
}

/// A share, an API figure and the dispatched runs' spend, in US dollars.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsFigures {
    pub share_usd: f64,
    pub api_usd: f64,
    #[serde(default)]
    pub dispatch_usd: f64,
}

/// One local day's bar in a [`CostsReport`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsBar {
    /// The local day, as an ISO date (`2026-11-30`).
    pub day: NaiveDate,
    pub share_usd: f64,
    pub api_usd: f64,
    /// What dispatched runs spent that day.
    #[serde(default)]
    pub dispatch_usd: f64,
}

/// One By repository row: the repository's figures today, over 7 and over 30
/// days.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsRepoRow {
    /// The repository's name, or the row's name for use no repository holds.
    pub label: String,
    /// `false` for the row of use no registered or git repository holds.
    pub matched: bool,
    pub today: CostsFigures,
    pub week: CostsFigures,
    pub month: CostsFigures,
}

/// One By day row: a local day's figures and how many conversations spent in
/// it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsDayRow {
    /// The local day, as an ISO date (`2026-11-30`).
    pub day: NaiveDate,
    pub share_usd: f64,
    pub api_usd: f64,
    /// What dispatched runs spent that day.
    #[serde(default)]
    pub dispatch_usd: f64,
    /// The conversations that spent in the day.
    pub sessions: u32,
}

/// One By session row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsSessionRow {
    /// The session's label, or the row's name for conversations no session
    /// names.
    pub label: String,
    /// The session's repository, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub share_usd: f64,
    pub api_usd: f64,
}

/// The By session table for each of today, 7 days and 30 days.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsSessionLists {
    #[serde(default)]
    pub today: Vec<CostsSessionRow>,
    #[serde(default)]
    pub week: Vec<CostsSessionRow>,
    #[serde(default)]
    pub month: Vec<CostsSessionRow>,
}

/// The monthly price a [`CostsReport`] used for one account.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsAccount {
    /// The account store's identifier for the account.
    pub key: String,
    /// The plan's monthly price, in US dollars.
    pub price_usd: f64,
    /// An opaque identity for the account that is the same on every host
    /// where it is saved; empty when the host knows none.
    #[serde(default)]
    pub identity: String,
}

/// What a host's costs report counted for one account identity: in
/// [`CostsReport::counted`] what this host counted, in `GetCosts.skip` what
/// an earlier host counted and this one leaves out.
///
/// Each host prices a login's usage into the hour of its own poll, so two
/// hosts never put the same usage in the same hour; the rise is cumulative,
/// though, so whichever host keeps polling a login over a stretch of time
/// counts that stretch's usage once in total. A later host therefore leaves
/// out the identity's share for every hour inside any span listed for it,
/// whether or not the earlier host had share in that exact hour, and its own
/// spans cover only its hours outside the skipped spans: a run breaks wherever
/// a skipped span lies between two of its counted hours.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsCounted {
    pub identity: String,
    /// Whether the subscription was counted: set only for an identity of an
    /// account the host still saves and did not skip. A host leaves an
    /// account's subscription out only when a skip entry for its identity
    /// has this set.
    #[serde(default)]
    pub subscription: bool,
    /// The spans of hours the host counted share for, each one run of
    /// counted hours.
    #[serde(default)]
    pub spans: Vec<CostsHourSpan>,
}

/// An inclusive span of hours: the first and the last hour with counted
/// share, as one run. Each is an hour key as the host's ledger writes it, the
/// UTC hour's start in RFC 3339.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CostsHourSpan {
    pub first: String,
    pub last: String,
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

/// One gate run from the gate's journal ([`DaemonMessage::GateHistory`]).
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

/// One live dispatch run, as the dispatch tool recorded it in its live-run
/// file plus what the daemon read from the run's stream
/// ([`DaemonMessage::DispatchRuns`], [`DaemonMessage::DispatchRunUpdated`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DispatchRunSnapshot {
    /// The run's id: the live-run file's name without its extension.
    pub run_id: String,
    /// The run's title, as the dispatch tool recorded it.
    pub title: String,
    /// An opaque string naming what the run works with, shown as it is. No
    /// code matches on it.
    pub backend: String,
    /// The run's tier, when it has one.
    #[serde(default)]
    pub tier: Option<u8>,
    /// The folder the run works in.
    pub worktree: String,
    /// The worktree's main checkout, resolved by the daemon. `None` for a
    /// plain checkout, a layout the daemon cannot resolve, or a missing
    /// worktree, and a client then places the run by its `worktree`.
    #[serde(default)]
    pub main_checkout: Option<String>,
    /// The run's output folder.
    pub run_dir: String,
    /// When the run's process started.
    pub started_at: DateTime<Utc>,
    /// The run's status.
    pub status: DispatchRunStatus,
    /// The stream's token counts, cost and last activity.
    #[serde(default)]
    pub metrics: SessionMetrics,
    /// The run's most recent actions, oldest first, capped by the daemon.
    #[serde(default)]
    pub recent_actions: Vec<String>,
    /// The run's own conversation id, from its stream.
    #[serde(default)]
    pub agent_session_id: Option<String>,
    /// The dispatching session's id, from the live-run file; `None` for a
    /// run started outside a session.
    #[serde(default)]
    pub session_id: Option<String>,
    /// The conversation the run continues, when it continues one.
    #[serde(default)]
    pub resumed_from: Option<String>,
    /// True for a run the dispatch tool resumed on its own.
    #[serde(default)]
    pub auto_resume: bool,
    /// The run's own subagents in tree order, as the daemon lists them: each
    /// first-layer subagent, oldest first, followed by its subtree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<SubagentSnapshot>,
}

/// A dispatch run's status, decided from its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchRunStatus {
    /// The stream has not reported its first status yet.
    Starting,
    /// The stream's first status arrived and the run has not ended.
    Working,
    /// A stop was asked for and the run is being ended.
    Stopping,
    /// The stream reported its final status; the live-run file usually goes
    /// moments later.
    Ended,
    /// Forward-compat fallback: a status the current build doesn't know.
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Client -> Daemon
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Always the first message after WS upgrade. Fails the connection if the
    /// token does not match. `auth_token` is the daemon's `daemon.json` token
    /// on a loopback connection; on a tailnet connection the daemon
    /// never compares it to that token, and the value is instead the device's
    /// own token, checked against the host's approved devices. The daemon
    /// negotiates a wire version from the
    /// union of `protocol_version` (scalar back-compat) and `protocol_versions`
    /// (new clients advertise every version they can speak). Sending both is
    /// the supported pattern; older peers that only know about the scalar
    /// still decode via `#[serde(default)]` on the vec.
    Hello {
        protocol_version: u32,
        #[serde(default)]
        protocol_versions: Vec<u32>,
        auth_token: String,
        /// Stable per-install client identity. The daemon keys each client's
        /// tab/pane layout on this. `None` (older clients) falls back to a
        /// shared legacy layout so they keep working. `#[serde(default)]` keeps
        /// this additive — no protocol bump.
        #[serde(default)]
        client_id: Option<String>,
        /// Human-readable label for this client (e.g. the machine hostname),
        /// shown in another client's "clone layout" chooser. Optional.
        #[serde(default)]
        client_name: Option<String>,
        /// The client build's version ([`BUILD_VERSION`]), so the host can
        /// tell how old the client is. Absent from a client that has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_version: Option<String>,
        /// What kind of program this is ([`ClientKind`]). Absent from a
        /// command-line tool and from an older client.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_kind: Option<ClientKind>,
        /// What this client can be asked to do, as the `CLIENT_FEATURE_*`
        /// strings it implements. Empty from an older client.
        #[serde(default)]
        client_features: Vec<String>,
    },
    ListRepos,
    AddRepo {
        path: String,
        name: Option<String>,
    },
    RemoveRepo {
        repo_id: String,
    },
    ListWorkspaces,
    UpsertWorkspace {
        /// `None` to create, `Some(id)` to update.
        id: Option<String>,
        name: String,
        member_repo_ids: Vec<String>,
        #[serde(default)]
        linked_vscode_workspace: Option<String>,
    },
    /// Materialize a workspace from a previously emitted
    /// [`DaemonMessage::VscodeWorkspaceSuggestion`]. Auto-registers any folders
    /// whose `matched_repo_id` is `None` using the leaf directory as the name.
    AcceptVscodeWorkspaceSuggestion {
        suggestion: VscodeWorkspaceSuggestion,
        watch: bool,
    },
    /// Parse a `.code-workspace` file at `path`, resolve folder paths, and
    /// match against registered repos. The daemon replies with
    /// [`DaemonMessage::VscodeWorkspaceParsed`] on success or
    /// [`DaemonMessage::Error`] on I/O or parse failure.
    ParseVscodeWorkspace {
        path: String,
    },
    /// Scan a directory for `.code-workspace` files. The daemon replies with
    /// [`DaemonMessage::VscodeWorkspacesScanned`]. Used by shell cwd actions
    /// so the UI can offer "Add workspace" only when the cwd actually has a
    /// VS Code workspace file.
    ScanVscodeWorkspaces {
        path: String,
    },
    RemoveWorkspace {
        workspace_id: String,
    },
    /// Resolve which branches exist in each member repo of a workspace
    /// without spawning anything. Used to render the spawn preview UI.
    PreviewWorkspaceSpawn {
        workspace_id: String,
        branch_name: String,
        base_branch: Option<String>,
        /// Echoed on the [`DaemonMessage::WorkspaceSpawnPreview`] reply, and on the
        /// [`DaemonMessage::Error`] sent to the requester when the preview fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Single-repo counterpart of [`ClientMessage::PreviewWorkspaceSpawn`]:
    /// resolve where a spawn would fork from, and whether it would land on an
    /// existing worktree, without creating anything. Replied with
    /// [`DaemonMessage::SpawnPreview`].
    PreviewSpawn {
        repo_id: String,
        branch_name: String,
        base_branch: Option<String>,
        use_worktree: bool,
        /// Echoed on the [`DaemonMessage::SpawnPreview`] reply, and on the
        /// [`DaemonMessage::Error`] sent to the requester when the preview fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Run `git fetch --prune` for a repo so subsequent previews compare
    /// against current remote refs. Advisory and non-blocking: the daemon
    /// answers [`DaemonMessage::RepoFetched`] when it settles, and a failure
    /// never blocks spawning.
    FetchRepo {
        repo_id: String,
    },
    ListSessions,
    SpawnSession(SpawnRequest),
    /// Clone an existing session: daemon reads its stored [`SpawnConfig`]
    /// and spawns a new session with the same agent, mode, target, model,
    /// permission mode, sandbox, skip-perms flag, and extra env vars. The
    /// new session gets a freshly generated label and no initial prompt.
    /// A Duplicate is a fresh process with the same config; a Restart or a
    /// Resume (`same_checkout`) continues the source's agent conversation
    /// while its transcript exists.
    ///
    /// A duplicate of a *worktree* session lands on a fresh branch the daemon
    /// picks (and refuses any leftover under that name) rather than the
    /// source's branch, so the clone gets its own checkout instead of
    /// competing for the directory the source holds. In-place duplicates keep
    /// the source's branch. See [`SpawnConfig::to_duplicate_request`].
    ///
    /// A Duplicate gets that fresh branch; a Restart or a Resume sets
    /// `same_checkout` and reruns on the source's own branch and worktree.
    DuplicateSession {
        session_id: String,
        /// Echoed on the requester's [`DaemonMessage::SessionUpdated`] for
        /// the duplicate, as for [`SpawnRequest::request_id`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// True when the new session takes the source's
        /// [`SessionSnapshot::busy_excluded`]: a Restart or a Resume. False
        /// (and absent) for a Duplicate, which starts counted.
        #[serde(default)]
        carry_busy_excluded: bool,
        /// Rerun in the source's own checkout (same branch and worktree)
        /// instead of a fresh branch: Restart of an exited session and Resume
        /// of a parked one, whose source no longer holds the checkout.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        same_checkout: bool,
    },
    /// Resume a session that is not running; the daemon picks how by its
    /// state. A parked or stopped session is rerun as a Restart is (a
    /// [`ClientMessage::DuplicateSession`] with `carry_busy_excluded` and
    /// `same_checkout`), and the client still places the new session and
    /// discards the original; an abandoned one is resumed in place as
    /// [`ClientMessage::ResumeAbandoned`] does. Success is the new session's
    /// [`DaemonMessage::SessionUpdated`] echoing `request_id`; a refusal is a
    /// [`DaemonMessage::Error`] or [`DaemonMessage::ActionFailed`] carrying
    /// it. Sent only to a daemon listing [`FEATURE_RESUME_SESSION`].
    ResumeSession {
        session_id: String,
        /// Echoed on the requester's [`DaemonMessage::SessionUpdated`] for
        /// the new session and on a refusal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Launch `target`'s stored last spawn config again, as the daemon replays
    /// it: a worktree config on a fresh branch name, a folder that is no git
    /// repository in place. Journalled by `request_id` like `SpawnSession`.
    LaunchLast {
        target: ContainerRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Start an interactive session in `target` from its last agent and
    /// options, never bypassing permission prompts, in a worktree on a fresh
    /// branch name (a folder that is no git repository in place), with
    /// `initial_prompt` as its first prompt. Journalled by `request_id` like
    /// `SpawnSession`. A daemon lists [`FEATURE_NEW_SESSION`] in
    /// `Welcome.features` when it handles it.
    NewSession {
        target: ContainerRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Fetch the persisted [`SpawnConfig`] for a session so the spawn
    /// dialog can pre-fill all fields with the source's values. Replied
    /// with [`DaemonMessage::SpawnConfigReply`].
    GetSpawnConfig {
        session_id: String,
    },
    /// Set or clear the user-provided label override for a session.
    /// `label = Some(text)` pins a custom name; `label = None` (or an
    /// empty string after trim) restores the daemon-generated default
    /// (`<repo>:<branch>` for single, `<workspace>:<branch>` for
    /// workspace). Persisted on the orphan sidecar so the override
    /// survives reattach.
    RenameSession {
        session_id: String,
        label: Option<String>,
    },
    /// Set whether a session counts as busy
    /// ([`SessionSnapshot::busy_excluded`]). `excluded` is the absolute new
    /// value, not a toggle. Persisted on the orphan sidecar; answered with a
    /// broadcast [`DaemonMessage::SessionUpdated`].
    SetSessionBusyExcluded {
        session_id: String,
        excluded: bool,
    },
    /// Set appearance defaults inherited by sessions launched from this repo.
    SetRepoAppearance {
        repo_id: String,
        appearance: AppearanceOverrides,
    },
    /// Set appearance defaults inherited by sessions launched from this
    /// workspace.
    SetWorkspaceAppearance {
        workspace_id: String,
        appearance: AppearanceOverrides,
    },
    /// Set session-level appearance overrides. `None` fields inherit from the
    /// owning repo/workspace, then the app default.
    SetSessionAppearance {
        session_id: String,
        appearance: AppearanceOverrides,
        /// Echoed on the requester's [`DaemonMessage::SessionUpdated`] for
        /// the change, or on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    Attach {
        session_id: String,
    },
    Detach {
        session_id: String,
    },
    SendInput {
        session_id: String,
        data_b64: String,
        /// True for bytes the client's terminal sent on its own: replies to the
        /// child's queries, mouse-wheel reports and the arrow keys the wheel
        /// sends on an alternate screen. They never answer a hook prompt.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        automatic: bool,
    },
    /// Upload a file into a session's folder: the daemon decodes `data_b64`
    /// (standard base64, as [`ClientMessage::SendInput`] carries) into a
    /// `rt-uploads` folder under the session's own folder and answers
    /// [`DaemonMessage::FileUploaded`] with the saved path, or a
    /// [`DaemonMessage::Error`] carrying `request_id`. A file over
    /// [`UPLOAD_MAX_BYTES`] is refused with the `too_large` code. Advertised
    /// by the `upload_file` feature.
    UploadFile {
        /// Client-assigned request id, echoed on the answer.
        request_id: String,
        session_id: String,
        /// The file's name: only its last path component survives, with a
        /// fixed character set and a timestamp of the daemon's own.
        name: String,
        /// The file's bytes, standard base64.
        data_b64: String,
    },
    /// Ask the host to update itself to the newest official release; the
    /// request names no file, version or path. Answered by
    /// [`DaemonMessage::RemoteUpdateStarted`] or an `Error` with this
    /// `request_id`.
    RemoteUpdate {
        /// Client-assigned request id, echoed on the answer.
        request_id: String,
    },
    /// Cancel the host update counting down as `update_id`
    /// ([`DaemonMessage::HostUpdateScheduled`]). Local-only: refused on a
    /// tailnet connection. A cancel in time aborts the update: every local
    /// connection is sent [`DaemonMessage::HostUpdateCanceled`] and the
    /// requester an `Error` with code `update_canceled`. A cancel after the
    /// countdown ended is refused with `busy`; an unknown or already
    /// cancelled id with `not_found`. Neither refusal carries a `request_id`.
    CancelHostUpdate {
        /// The daemon's id for the update, from `HostUpdateScheduled`.
        update_id: String,
    },
    /// Ask the host to tell each client connected to it to update itself: a
    /// native client that advertises `update_yourself` gets
    /// [`DaemonMessage::UpdateYourself`], a phone gets
    /// [`DaemonMessage::ReloadApp`]. Answered by
    /// [`DaemonMessage::ConnectedClientsNotified`]. A tailnet connection may
    /// ask it when the daemon lists `client_update_remote`.
    UpdateConnectedClients {
        /// Client-assigned request id, echoed on the answer.
        request_id: Option<String>,
    },
    Resize {
        session_id: String,
        cols: u16,
        rows: u16,
        /// True when the sending pane had keyboard or pointer input in the
        /// last few seconds, or when this client just resized the pane (its
        /// window, a split divider, the sidebar, or its own font change):
        /// the daemon always applies a claimed size. An unclaimed one
        /// applies to a session no client has sized yet, or when it comes
        /// from the client whose size the daemon last applied.
        #[serde(default)]
        claim: bool,
    },
    StopSession {
        session_id: String,
        /// Legacy field kept for wire compatibility. Stop only terminates the
        /// process and retains the stopped session record; use
        /// [`ClientMessage::DiscardSession`] to remove the session record or
        /// delete worktrees.
        cleanup: Vec<CleanupAction>,
    },
    /// Stop a live dispatch run: the daemon marks it `Stopping`, writes the
    /// run's stop marker and kills its child's process tree. Success shows as
    /// [`DaemonMessage::DispatchRunUpdated`] (`Stopping`) and then
    /// [`DaemonMessage::DispatchRunRemoved`]; a failure is
    /// [`DaemonMessage::ActionFailed`] with `request_id` echoed to the
    /// requester only. A Stop for a run already stopping does nothing.
    StopDispatchRun {
        run_id: String,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Replay an abandoned session: read its stored [`SpawnConfig`] and
    /// `last_prompt` from the sidecar, spawn a fresh session, and delete
    /// the abandoned sidecar atomically. Surfaces an error if the
    /// sidecar is missing, has no spawn config (pre-B.1 sidecars), or
    /// the spawn itself fails.
    ResumeAbandoned {
        session_id: String,
    },
    /// User dismisses an abandoned session without resuming. The sidecar
    /// and session record are removed.
    DiscardAbandoned {
        session_id: String,
    },
    /// Park a stopped session in the sidebar: keep the session record in the
    /// registry (marked `is_inactive = true`) and retain its worktrees on
    /// disk so the user can resume work later. If the session is still
    /// running, kills it first. No-op if the session does not exist.
    ParkSession {
        session_id: String,
    },
    /// Remove a stopped or inactive session from the registry. Optionally
    /// removes its per-member worktrees from disk. Does not kill a running
    /// session — use `StopSession` for that. Covers the same surface as
    /// `DiscardAbandoned` but applies to any terminal-state session.
    DiscardSession {
        session_id: String,
        cleanup: Vec<CleanupAction>,
    },
    /// Compute what a discard would do to each member's branch, so the
    /// confirm dialog can name the outcome before the user commits to it.
    /// Purely a read: nothing is deleted, moved, or persisted. Answered with
    /// [`DaemonMessage::DiscardPreview`]; an unknown session yields an empty
    /// member list rather than an error.
    PreviewDiscard {
        session_id: String,
    },
    /// List all non-main git worktrees for a registered repo. Returns a
    /// `Worktrees` reply keyed on `repo_id`. Each entry is marked with
    /// whether an active (non-stopped) session is currently using it.
    ListWorktrees {
        repo_id: String,
    },
    /// Ask the daemon for a `wt/<adjective>-<noun>` branch name that exists in
    /// no member repo's local or remote refs. Answered with
    /// [`DaemonMessage::BranchNameSuggestion`], which echoes `request_id` so a
    /// client with two waits for one target can match the reply to its own; a
    /// request that set none gets none back. A failed suggestion is answered
    /// with [`DaemonMessage::Error`] carrying the same `request_id`.
    SuggestBranchName {
        target: SuggestTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Resume every session currently in the abandoned bucket. The daemon
    /// iterates and re-spawns each one; per-session failures (missing
    /// spawn config, spawn error) are surfaced as `Error` messages but
    /// don't abort the bulk operation.
    ResumeAllAbandoned,
    /// List branches in a registered repo.
    ListBranches {
        repo_id: String,
    },
    /// Recent commits for a repo. `branch` defaults to current. `offset`
    /// (default 0) maps to `git log --skip`, so the source-control sidebar
    /// can request successive batches for "load more" pagination. When
    /// `worktree_path` is `Some`, `git log` runs at that worktree (so its
    /// HEAD position is honored) instead of the registered repo's main tree.
    ListCommits {
        repo_id: String,
        branch: Option<String>,
        limit: u32,
        #[serde(default)]
        offset: u32,
        /// Optional session worktree path. When omitted the daemon uses the
        /// registered repo path.
        #[serde(default)]
        worktree_path: Option<String>,
        /// Echoed on the [`DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Full detail (subject, body, parents, file list) for one commit.
    GetCommit {
        repo_id: String,
        sha: String,
        /// Echoed on the [`DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Unified diff for a single file. `against` is `None` for working-tree
    /// vs index, `Some("HEAD")` for index vs HEAD, or a sha for that commit.
    /// When `worktree_path` is `Some`, the diff is computed in that worktree
    /// so its on-disk file content (and HEAD) are honored.
    GetFileDiff {
        repo_id: String,
        path: String,
        against: Option<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Resolve the repo's `origin` remote URL and parse it into a forge link
    /// for "Open in GitHub" actions.
    GetRemoteUrl {
        repo_id: String,
        /// Echoed on the [`DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Working-tree status (changed files) for a single repo. Useful for the
    /// non-session-scoped repo view. Daemon replies with
    /// [`DaemonMessage::RepoStatus`], which splits results into staged
    /// (index vs HEAD) and unstaged (worktree vs index) buckets so the UI
    /// can render VSCode-style STAGED + CHANGES sections. When
    /// `worktree_path` is `Some`, status is computed against that worktree
    /// instead of the registered repo's main tree.
    RepoStatus {
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        /// Echoed on the [`DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stage one or more paths in `repo_id` (`git add -- <path>`...). On
    /// success the daemon broadcasts a fresh [`DaemonMessage::RepoStatus`]
    /// to every connected client. Failure surfaces as
    /// [`DaemonMessage::GitWriteError`]. `worktree_path = Some(...)` targets
    /// a session worktree instead of the registered repo's main tree.
    StageFiles {
        repo_id: String,
        paths: Vec<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Unstage one or more paths (`git restore --staged -- <path>`...).
    /// Same response shape as [`StageFiles`].
    UnstageFiles {
        repo_id: String,
        paths: Vec<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Commit the current index. The daemon shells out to
    /// `git commit -m <message>` with no `--amend`, no `--no-verify`. On
    /// success it broadcasts the fresh status and replies with
    /// [`DaemonMessage::CommitOk`]; on failure it emits
    /// [`DaemonMessage::GitWriteError`] with the operation tag `"commit"`.
    CommitRepo {
        repo_id: String,
        message: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Discard unstaged worktree changes for the named paths
    /// (`git restore -- <path>`...). Index entries are untouched; callers
    /// should unstage first if they want a fully clean reset for a file.
    /// On success the daemon broadcasts a fresh [`DaemonMessage::RepoStatus`];
    /// failures surface as [`DaemonMessage::GitWriteError`] with
    /// `operation = "discard"`.
    DiscardChanges {
        repo_id: String,
        paths: Vec<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Push a new stash. Empty `message` is allowed — git falls back to its
    /// default "WIP on <branch>" subject. Always run with `-u` so untracked
    /// files come along. Daemon broadcasts a refreshed `RepoStatus` and a
    /// fresh [`DaemonMessage::Stashes`] snapshot for `repo_id` on success.
    StashPush {
        repo_id: String,
        message: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Request the current stash list. Daemon replies with
    /// [`DaemonMessage::Stashes`].
    ListStashes {
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        /// Echoed on the [`DaemonMessage::Error`] sent to the requester when this read fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// `git stash pop <stash_id>` — apply and drop. Broadcasts fresh
    /// `RepoStatus` + `Stashes` on success.
    StashPop {
        repo_id: String,
        stash_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// `git stash apply <stash_id>` — apply without dropping.
    StashApply {
        repo_id: String,
        stash_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// `git stash drop <stash_id>` — drop without applying.
    StashDrop {
        repo_id: String,
        stash_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Open (or focus, if one already exists) a diff tab for the given
    /// (repo, path, against) triple. The daemon broadcasts a `TabUpdated`
    /// when a new tab is created, then replies with
    /// [`DaemonMessage::DiffTabOpened`] so the requesting client knows
    /// which tab id to activate.
    OpenDiffTab {
        /// Client-assigned request id, echoed back on
        /// [`DaemonMessage::DiffTabOpened`].
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        #[serde(default)]
        worktree_path: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        /// A foreign diff tab is stored without checking `repo_id`, since the
        /// repo is registered on that other daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// Open (or focus, if one already exists) a viewer tab for the given
    /// path. The daemon broadcasts a `TabUpdated` when a new tab is
    /// created, then replies with [`DaemonMessage::ViewerTabOpened`] so the
    /// requesting client knows which tab id to activate. Only an empty or
    /// blank path is refused: the path is the client's own, and whether it
    /// still exists is the view's business.
    OpenViewerTab {
        /// Client-assigned request id, echoed back on
        /// [`DaemonMessage::ViewerTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
        path: String,
    },
    /// Open (or focus, if one already exists) a follow tab for `source` on
    /// `host`. The daemon broadcasts a `TabUpdated` when a new tab is
    /// created, then replies with [`DaemonMessage::FollowTabOpened`] so the
    /// requesting client knows which tab id to activate. A source this build
    /// does not know, or a file source with an empty or blank session id or
    /// path, is refused: whether the file exists is the follow's business.
    OpenFollowTab {
        /// Client-assigned request id, echoed back on
        /// [`DaemonMessage::FollowTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
        source: FollowSource,
        /// The host key of the session's daemon; `None` is this daemon. A
        /// foreign follow tab is stored without checking the session, since
        /// the session lives on that other daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
    },
    /// Open (or focus, if one already exists) the Dashboard tab. The daemon
    /// replies with [`DaemonMessage::DashboardTabOpened`].
    OpenDashboardTab {
        /// Client-assigned request id, echoed back on
        /// [`DaemonMessage::DashboardTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
    },
    /// Open (or focus, if one already exists) the Costs tab. The daemon
    /// replies with [`DaemonMessage::CostsTabOpened`].
    OpenCostsTab {
        /// Client-assigned request id, echoed back on
        /// [`DaemonMessage::CostsTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
    },
    /// Open (or focus, if one already exists) the Plan tab. The daemon
    /// replies with [`DaemonMessage::PlanTabOpened`]. Sent only to a daemon
    /// that lists [`FEATURE_PLAN_BOARD`].
    OpenPlanTab {
        /// Client-assigned request id, echoed back on
        /// [`DaemonMessage::PlanTabOpened`] and on a refusal's
        /// `request_id`.
        id: String,
    },
    /// Change the summarizer's settings. Success is the
    /// [`DaemonMessage::SummarizerStatus`] broadcast; a refusal is an `Error`
    /// carrying the `request_id`.
    SetSummarizerSettings {
        settings: SummarizerSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Store a provider's summarizer key, or delete it when `key` is `None`.
    /// The key redacts itself in `Debug` and is never logged.
    SetSummarizerKey {
        provider: String,
        #[serde(default)]
        key: Option<Secret>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Summarize a fixed sample with the current settings. The daemon
    /// answers the requester alone with [`DaemonMessage::SummaryTest`] or an
    /// `Error`, each carrying the `request_id`.
    TestSummary {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Start (`on: true`) or stop receiving [`DaemonMessage::DashboardFacts`]
    /// and [`DaemonMessage::ActivityTracks`].
    WatchDashboard {
        on: bool,
    },
    /// Start (`on: true`) or stop receiving [`DaemonMessage::Perf`] on this
    /// connection. A second `on: true` is the same one subscription. Sent
    /// only to a daemon that lists [`FEATURE_PERF_MONITOR`].
    WatchPerf {
        on: bool,
    },
    /// Start (`on: true`) or stop receiving [`DaemonMessage::PlanBoard`] on
    /// this connection. A second `on: true` is the same one subscription. Sent
    /// only to a daemon that lists [`FEATURE_PLAN_BOARD`].
    WatchPlan {
        on: bool,
    },
    /// Ask for one session's summary ring, first prompt and recent work,
    /// answered with [`DaemonMessage::SessionDetail`].
    GetSessionDetail {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for one session's rendered screen and how its screen rules read
    /// it, answered with [`DaemonMessage::ScreenDump`]. Host-only: a tailnet
    /// connection gets `Error "screen dump is local-only"`.
    DumpScreen {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Send every phone registered for relay push one push its notification
    /// extension cannot open, so the phone shows the relay's fallback alert;
    /// answered with [`DaemonMessage::FallbackPushSent`]. Sent only to a
    /// daemon that lists [`FEATURE_FALLBACK_PUSH`]. Host-only: a tailnet
    /// connection gets `Error "fallback push is local-only"`.
    SendFallbackPush {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Answer a session's pending prompt from the Dashboard. Refused with an
    /// `Error` carrying the `request_id` when the prompt changed since.
    AnswerPrompt {
        session_id: String,
        /// The snapshot's `status_since` the answer was chosen against.
        since: DateTime<Utc>,
        choice: PromptChoice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Fetch the OLD and NEW file contents that back a Monaco diff view.
    /// Single round-trip (atomic snapshot) — see
    /// [`DaemonMessage::FileSnapshot`].
    GetFileSnapshot {
        /// Client-assigned request id, echoed back on the response so the
        /// caller can drop stale replies.
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Download a file from the repo root (or one of its session worktrees).
    /// `path` is relative to that root; the daemon refuses `..`, absolute
    /// paths and anything resolving outside the root. A `worktree_path` must
    /// be the registered path, a folder `git worktree list` names for the
    /// repo, or a folder under the worktrees root; the daemon checks it on
    /// each request and uses its own spelling of it. The daemon answers
    /// with [`DaemonMessage::FileFetchStarted`], then
    /// [`DaemonMessage::FileChunk`]s, then [`DaemonMessage::FileFetchDone`],
    /// or [`DaemonMessage::FileFetchError`] at any point.
    FetchFile {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// Download a folder of the repo root (or one of its session worktrees)
    /// as one zstd-compressed tar archive. `path` is relative to that root,
    /// and `""` or `"."` names the root itself; the daemon refuses `..`,
    /// absolute or prefixed paths, anything resolving outside the root, a
    /// `worktree_path` that is the worktrees root itself, and a target that
    /// is not a folder. A `worktree_path` must be the registered path, a
    /// folder `git worktree list` names for the repo, or a folder under the
    /// worktrees root; the daemon checks it on each request and uses its own
    /// spelling of it. It walks the folder following no link: links,
    /// entries that are neither files nor folders, names that are not
    /// Unicode, `.git` and the ignored folders (`node_modules`, `target`,
    /// `.venv`, caches, at any depth) are left out. A folder over 20 000
    /// files or 512 MiB is refused. Every refusal is one
    /// [`DaemonMessage::FileFetchError`] sent before anything else. Otherwise
    /// the daemon answers with [`DaemonMessage::FolderFetchStarted`], then
    /// [`DaemonMessage::FileChunk`]s carrying the archive, then
    /// [`DaemonMessage::FileFetchDone`], or a [`DaemonMessage::FileFetchError`]
    /// at any point. `id` shares the connection's id space with
    /// [`ClientMessage::FetchFile`]: an id still active is refused.
    FetchFolder {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// Say what `path` names, resolved as [`ClientMessage::FetchFolder`]
    /// resolves it (`""` and `"."` are the root): the daemon answers with
    /// [`DaemonMessage::PathStat`]. A refused path, one resolving outside the
    /// root included, answers [`PathKind::Missing`] exactly as a missing one
    /// does.
    StatPath {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        repo_id: String,
        #[serde(default)]
        worktree_path: Option<String>,
        path: String,
    },
    /// Download the file at `path`, an absolute path on the host: any file
    /// the daemon's user can read, every link in the path followed to its
    /// target. A relative path, a network or device path by its text, a path
    /// that does not exist (a dangling link included) and anything that is
    /// not a regular file are refused. Answered exactly as
    /// [`ClientMessage::FetchFile`] is, and `id` shares its id space: an id
    /// still active is refused. Sent only to a daemon listing
    /// [`FEATURE_HOST_PATHS`].
    FetchHostFile {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        path: String,
    },
    /// Download the folder at `path`, an absolute path on the host, as one
    /// zstd-compressed tar archive: links in `path` are followed to the
    /// folder, which is then walked and packed exactly as
    /// [`ClientMessage::FetchFolder`] walks its folder (no link followed,
    /// the same left-out entries and limits). A target that is not a folder
    /// and a filesystem root (`C:\`, `/`) are refused. Answered exactly as
    /// `FetchFolder` is, and `id` shares its id space. Sent only to a daemon
    /// listing [`FEATURE_HOST_PATHS`].
    FetchHostFolder {
        /// Client-assigned transfer id, echoed on every response.
        id: String,
        path: String,
    },
    /// Say what `path`, an absolute path on the host resolved as
    /// [`ClientMessage::FetchHostFile`] resolves it, names: the daemon
    /// answers with [`DaemonMessage::PathStat`]. A refused path answers
    /// [`PathKind::Missing`] exactly as a missing one does, as
    /// [`ClientMessage::StatPath`] does. Sent only to a daemon listing
    /// [`FEATURE_HOST_PATHS`].
    StatHostPath {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        path: String,
    },
    /// Say what each of `targets` names, in order, in one answer: the
    /// daemon answers with one [`DaemonMessage::PathStats`] holding an entry
    /// per target, in the request's order. Each target is answered as its
    /// one-path message ([`ClientMessage::StatPath`],
    /// [`ClientMessage::StatHostPath`]) would be, and a target of a type the
    /// daemon does not know answers [`PathKind::Missing`]. A request of more
    /// than [`MAX_STAT_TARGETS`] targets answers every entry
    /// [`PathKind::Missing`]. Sent only to a daemon listing
    /// [`FEATURE_STAT_BATCH`].
    StatPaths {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        targets: Vec<StatTarget>,
    },
    /// Ask the host for its OS, its user's home folder and its roots: the
    /// daemon answers with [`DaemonMessage::HostInfo`]. Sent only to a
    /// daemon listing [`FEATURE_HOST_BROWSE`].
    GetHostInfo {
        /// Client-assigned request id, echoed on the answer.
        id: String,
    },
    /// List one page of the folder at `path`, an absolute path on the host
    /// resolved as [`ClientMessage::FetchHostFile`] resolves it (a
    /// filesystem root included): the daemon answers with
    /// [`DaemonMessage::DirListing`]. Entries come folders first, then by
    /// name case-insensitively. `cursor` is the `next_cursor` of the page
    /// before (none for the first page); `limit` is the most entries one
    /// page holds (none or 0: 1000; at most 3000). Sent only to a daemon
    /// listing [`FEATURE_HOST_BROWSE`].
    ListDir {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        path: String,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    /// List the folders this session's link paths may lie in: the daemon
    /// answers with [`DaemonMessage::SessionFolders`]. A hint for choosing
    /// which `repo_id` and `worktree_path` to fetch with: the check at fetch
    /// time is the boundary, and a client may ask about any session.
    ListSessionFolders {
        /// Client-assigned request id, echoed on the answer.
        id: String,
        session_id: String,
    },
    /// Stop the [`ClientMessage::FetchFile`] or [`ClientMessage::FetchFolder`]
    /// transfer with this id. Once the daemon sees the cancel it queues
    /// nothing more for it, but messages already queued may still arrive:
    /// up to four, plus one being sent. An unknown id is ignored.
    CancelFetch {
        id: String,
    },
    /// Follow the file at `path` (absolute, or relative to the session's
    /// working folder): the daemon sends [`DaemonMessage::FileTail`]s, the
    /// last 64 KiB first, then new bytes as they arrive. A missing file is
    /// followed once it appears. Any file the daemon's user can read may be
    /// followed, symlinks followed to their target, and a connection may
    /// follow any number of files. An empty path, a path naming a network or
    /// device path by its text (`\\server\share`, `\\?\`, `\\.\`), a drive-
    /// or root-relative path, a path climbing above its root,
    /// a path over 1024 characters or 64 components, a link whose target
    /// does not resolve, a relative path for a session with no folder and an
    /// unknown session are refused with an `Error` carrying `request_id`.
    /// Every follow's first `FileTail` carries `reset`, a repeat for the same
    /// session and path, which restarts that follow, included. Advertised by
    /// the `file_tail` feature.
    TailFile {
        session_id: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop the [`ClientMessage::TailFile`] follow of `path` in this session.
    /// The daemon reads no more of the file, but [`DaemonMessage::FileTail`]s
    /// already queued for it may still arrive: a client that has stopped a
    /// follow ignores them, and one that follows the path again drops
    /// whatever arrives before the new follow's first message, which carries
    /// `reset`. An unknown follow is ignored.
    UntailFile {
        session_id: String,
        path: String,
    },
    /// Request the persisted scrollback for a session, replayed on attach.
    /// The daemon answers with [`DaemonMessage::Scrollback`].
    LoadScrollback {
        session_id: String,
        /// Chosen by the client so it can tell the reply to this request apart
        /// from replies to its earlier ones: the daemon echoes it on the
        /// [`DaemonMessage::Scrollback`] it sends back to the requester only.
        /// An echoed id also guarantees that reply is queued before any
        /// `PtyOutput` from the forwarder this request starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Exit the daemon process. Once its teardown is done the daemon replies
    /// [`DaemonMessage::ShutdownAck`] to the sender, then closes the
    /// connection; a client waits for the ack or the close, whichever comes
    /// first. Issued by the desktop apps' exit confirmation and by Restart.
    ///
    /// `drain = true` (default): every live session is stopped cleanly via
    /// `stop_session` and its sidecar deleted. Used for "quit and stop
    /// everything".
    ///
    /// `drain = false`: sessions are not stopped. Their sidecars stay on
    /// disk and the daemon exits without the worktree-remove cleanup. A
    /// tracer-backed session keeps running under its `rt-tracer` after the
    /// daemon exits; the next daemon start reattaches it through the
    /// tracer's pipe, or, when the tracer is gone or unreachable, lists it
    /// as abandoned for the user to Resume.
    Shutdown {
        #[serde(default = "default_true")]
        drain: bool,
    },
    /// Update [`RepoEntry::default_use_worktree`]. Daemon replies with the
    /// fresh `Repos` snapshot so every connected client refreshes its UI.
    SetRepoWorktreeDefault {
        repo_id: String,
        value: bool,
    },
    /// Update [`WorkspaceEntry::default_use_worktree`]. Daemon replies with
    /// the fresh `Workspaces` snapshot.
    SetWorkspaceWorktreeDefault {
        workspace_id: String,
        value: bool,
    },
    /// Override the worktrees root path. `path = None` clears the user
    /// override and reverts to the env-or-default location (see the
    /// daemon's `resolve_worktrees_dir`). Takes effect immediately for
    /// *new* sessions; already-spawned sessions keep their existing
    /// worktree paths. The daemon validates the path is creatable +
    /// writable, persists it on `PersistedState`, then broadcasts
    /// [`DaemonMessage::WorktreesRootChanged`] to every connected client.
    SetWorktreesRoot {
        path: Option<String>,
    },
    /// Retired with LAN access: it stays decodable, and the daemon answers it
    /// on every connection with an `Error` naming Tailscale remote access
    /// ([`ClientMessage::ConfigureRemote`]). It writes and binds nothing.
    ConfigureLan {
        enabled: bool,
        port: u16,
    },
    /// Turn opt-in remote (Tailscale) access on or off, and optionally move
    /// its port; `port: None` keeps the configured one. The daemon persists
    /// the switch to `remote.json`, starts, stops or restarts the tailnet
    /// listener at once, and broadcasts [`DaemonMessage::RemoteStatus`] to
    /// every connected client. Turning it on in a bad state (Tailscale not
    /// installed, HTTPS disabled, a tagged host) still persists the switch;
    /// the status says why the listener is down. Host-only: a tailnet
    /// connection gets an `Error` and nothing changes.
    ConfigureRemote {
        enabled: bool,
        #[serde(default)]
        port: Option<u16>,
    },
    /// The two-way form of [`ClientMessage::SetKeepAwakeMode`]: `true`
    /// selects [`KeepAwakeMode::Always`], `false` [`KeepAwakeMode::Off`].
    SetKeepAwake {
        enabled: bool,
    },
    /// Choose when the daemon asks the OS not to idle-sleep the machine (the
    /// display still sleeps on its own timer). The daemon persists the mode
    /// in `state.json` — so it applies with no window open — re-evaluates the
    /// hold immediately, then broadcasts [`DaemonMessage::KeepAwakeStatus`]
    /// to every connected client. An [`KeepAwakeMode::Unknown`] mode is
    /// refused and changes nothing.
    SetKeepAwakeMode {
        mode: KeepAwakeMode,
    },
    /// Switch the daemon's log filter between its default level and the
    /// detailed one. The daemon persists the choice in `state.json`, reloads
    /// the filter at once, then broadcasts [`DaemonMessage::DetailedLogging`]
    /// to every connected client. A daemon started with `RUST_LOG` set keeps
    /// that filter: the choice is still persisted, but never takes effect.
    SetDetailedLogging {
        enabled: bool,
    },
    /// Set the command the host launches `agent` with for interactive spawns:
    /// `program` replaces the agent's own and `args` follow its argv; a blank
    /// pair restores the default. The daemon persists it in `state.json`,
    /// then broadcasts [`DaemonMessage::AgentCommands`]. A control character,
    /// an unclosed quote in `args` or a flag the agent sets itself is refused
    /// with an `Error` and changes nothing.
    SetAgentCommand {
        agent: AgentId,
        #[serde(default)]
        program: String,
        #[serde(default)]
        args: String,
        /// Echoed only on the [`DaemonMessage::Error`] that refuses the
        /// command; the broadcast that answers a stored one carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the host's default shell: `id` is a [`ShellChoice::id`], and
    /// `command` is the command line for `custom` (dropped for any other id).
    /// `auto`, an id the daemon does not know, and `custom` with a blank
    /// command all store Automatic. The daemon persists it in `state.json`,
    /// then broadcasts [`DaemonMessage::DefaultShell`]. A control character or
    /// an unclosed quote in `command` is refused with an `Error` and changes
    /// nothing.
    SetDefaultShell {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        /// Echoed only on the [`DaemonMessage::Error`] that refuses the
        /// command; the broadcast that answers a stored one carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the host's finished-subagent listing: how many a session lists at
    /// most and how long each stays. The daemon clamps both (a cap of at most
    /// 50; a window of 1 to 1440 minutes), persists them in `state.json`, then
    /// broadcasts [`DaemonMessage::SubagentListing`]. A failed save is refused
    /// with an `Error` and changes nothing.
    SetSubagentListing {
        listing: SubagentListing,
        /// Echoed only on the [`DaemonMessage::Error`] that refuses the
        /// command; the broadcast that answers a stored one carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the host's default-shell choices; the daemon detects them and
    /// answers this client alone with [`DaemonMessage::ShellChoices`].
    ListShellChoices,
    /// Ask how far `agent`'s user settings file holds the daemon's hooks; the
    /// daemon reads the file and answers this client alone with
    /// [`DaemonMessage::AgentUserHooks`].
    GetAgentUserHooks {
        agent: AgentId,
        /// Echoed on the [`DaemonMessage::AgentUserHooks`] that answers it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Install (`enabled`) or remove the daemon's hooks in `agent`'s user
    /// settings file. The daemon answers this client alone with
    /// [`DaemonMessage::AgentUserHooks`]: the state after the write, or the
    /// state before it with `error` set when the edit failed.
    SetAgentUserHooks {
        agent: AgentId,
        enabled: bool,
        /// Echoed on the [`DaemonMessage::AgentUserHooks`] that answers it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the values `agent`'s Settings page holds, which clients use as the
    /// spawn dialog's defaults. The daemon validates them against the agent's
    /// option schema, persists them in `state.json`, then broadcasts
    /// [`DaemonMessage::AgentSettings`]. An unknown agent or a value the
    /// schema refuses is answered with an `Error` and changes nothing.
    SetAgentSettings {
        agent: AgentId,
        options: OptionValues,
        /// Echoed only on the [`DaemonMessage::Error`] that refuses the
        /// values; the broadcast that answers stored ones carries none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Retired with LAN pairing: it stays decodable, and the daemon answers it
    /// on every connection with the same `Error` as
    /// [`ClientMessage::ConfigureLan`].
    StartPairing,
    /// Retired with LAN pairing: it stays decodable, and the daemon answers it
    /// on every connection with the same `Error` as
    /// [`ClientMessage::ConfigureLan`].
    CancelPairing,
    /// An unpaired tailnet device asks the owner to approve it. The daemon
    /// answers with [`DaemonMessage::DevicePairPending`] carrying the request
    /// id. The device's identity comes from the connection's `whois` peer,
    /// never from this message.
    DevicePairRequest,
    /// An unpaired device cancels its own waiting request.
    DevicePairCancel,
    /// An unpaired device redeems the one-time code the owner approved for
    /// its request `request_id`; the daemon answers with
    /// [`DaemonMessage::DeviceToken`] once. `code` never prints in `{:?}`.
    DevicePairRedeem {
        request_id: String,
        code: Secret,
    },
    /// The owner's local client asks for the waiting requests. Answered with
    /// [`DaemonMessage::PendingDevices`]. Host-only.
    ListPendingDevices,
    /// The owner approves the waiting request `request_id`, which mints that
    /// request's one-time code ([`DaemonMessage::DevicePairCode`]). Host-only.
    ApproveDevice {
        request_id: String,
    },
    /// The owner declines the waiting request `request_id`. Host-only.
    DenyDevice {
        request_id: String,
    },
    /// Mint a one-time code for a device nobody is at the PC to approve, for
    /// `rustling-tulipd pair` to print. Host-only.
    MintDevicePairCode,
    /// The owner lists the approved devices. Answered with
    /// [`DaemonMessage::Devices`]. Host-only.
    ListDevices,
    /// The owner blocks the approved device `device_id`: its live tailnet
    /// connections end, and it cannot pair again until it is forgotten.
    /// Answered with [`DaemonMessage::Devices`]. Host-only.
    RevokeDevice {
        device_id: String,
    },
    /// The owner forgets the device `device_id`: its live tailnet
    /// connections end and its record goes, block included, so it may ask
    /// to pair again. Answered with [`DaemonMessage::Devices`]; an unknown id
    /// changes nothing. Host-only.
    ForgetDevice {
        device_id: String,
    },
    // Push
    /// Asks for this device's push state and the daemon's VAPID public key,
    /// answered by [`DaemonMessage::PushStatus`]. Tailnet devices only; a
    /// daemon that serves push makes its VAPID key pair on the first ask.
    GetPushStatus {
        request_id: String,
    },
    /// Registers (or replaces) this device's one push subscription and its
    /// Needs you and Finished switches; answered by `PushStatus`.
    RegisterPush {
        registration: PushRegistration,
        needs_you: bool,
        finished: bool,
        /// Whether this subscription is held while the owner is at the desk:
        /// its Needs you push arrives when the owner leaves, if the session
        /// still needs the user, and its Finished push is dropped then. On
        /// unless the phone turns it off.
        #[serde(default = "default_true")]
        hold_at_desk: bool,
        /// How many seconds a Finished push waits after the session goes
        /// idle, so a quick next turn drops it; `None` is the daemon's
        /// default of 5 s. A registration without it keeps the grace the
        /// daemon stored before; the daemon stores at most 600.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finished_grace_secs: Option<u32>,
        request_id: String,
    },
    /// Removes this device's push subscription; answered by `PushStatus`.
    UnregisterPush {
        request_id: String,
    },
    /// Reports whether the owner is at the desk on this connection: `active`
    /// while the client's window is focused and its own machine has taken
    /// keyboard or mouse input in the last 180 seconds. Sent on connect and
    /// whenever that answer changes, to a daemon listing
    /// [`FEATURE_CLIENT_PRESENCE`]; the daemon answers nothing, and the
    /// connection stops counting when it closes. While any connection reports
    /// `active`, a push to a subscription with `hold_at_desk` on is held: its
    /// Needs you push arrives when the owner leaves, if the session still
    /// needs the user, and its Finished push is dropped.
    ReportPresence {
        active: bool,
    },
    /// Scan the current worktrees root and report every `wt.<branch>/`
    /// group found under it, cross-referenced against the live and
    /// abandoned session registries. Daemon replies with
    /// [`DaemonMessage::WorktreesRootSnapshot`].
    InspectWorktreesRoot,
    /// Delete a worktree group on disk. `path` is the absolute path of
    /// the `wt.<branch>/` directory as reported by
    /// [`DaemonMessage::WorktreesRootSnapshot`]. The daemon refuses to
    /// delete a group whose status is `Active` (a session is using it
    /// right now); the client must stop the session first. For each
    /// member directory the daemon tries `git -C <repo> worktree remove
    /// --force <member>` first; if the originating repo is gone or the
    /// command fails, it falls back to `fs::remove_dir_all` and (where
    /// possible) prunes the originating repo's stale worktree refs.
    /// Daemon emits a fresh `WorktreesRootSnapshot` on success.
    DeleteWorktreeAt {
        path: String,
    },
    /// User chose "Kill processes & retry" from the
    /// [`DaemonMessage::WorktreeCleanupFailed`] modal. Daemon attempts a
    /// Restart Manager graceful shutdown of the listed pids first (so an
    /// editor with unsaved buffers can prompt to save), then hard-kills
    /// any survivors and re-runs the robust worktree cleanup against
    /// each [`RetryWorktreeTarget`]. On still-stuck members the daemon
    /// emits another `WorktreeCleanupFailed` so the user can iterate.
    RetryWorktreeCleanup {
        /// Echoes the session id from the original failure for UI
        /// correlation. The session itself is already gone from the
        /// registry by this point — the id is purely a key.
        session_id: String,
        kill_pids: Vec<u32>,
        targets: Vec<RetryWorktreeTarget>,
    },
    /// Request the full tab list. Also delivered automatically after
    /// [`DaemonMessage::Welcome`].
    ListTabs,
    /// Create a new tab containing a single pane, optionally seeded with a
    /// session. Daemon replies with [`DaemonMessage::TabUpdated`], or with
    /// [`DaemonMessage::Error`] carrying `request_id` when it refuses.
    CreateTab {
        name: Option<String>,
        initial_session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the pane follows instead of a session; refused alongside
        /// `initial_session_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close a tab. The underlying sessions are NOT stopped — only the tab's
    /// layout entry is removed.
    CloseTab {
        tab_id: String,
    },
    /// Restore a previously closed tab snapshot at its prior index. Used by
    /// the desktop undo shelf; preserves pane ids, tab id, tab name, and tab
    /// content exactly as they existed before close. Fails if the tab id is
    /// already live.
    RestoreTab {
        tab: TabEntry,
        /// Desired insertion index. Values past the end append.
        index: usize,
    },
    /// Replace an existing live tab with a previously captured snapshot.
    /// Used by pane/layout undo when the tab itself remains open.
    RestoreTabSnapshot {
        tab: TabEntry,
    },
    RenameTab {
        tab_id: String,
        name: String,
    },
    /// Full reorder of the tab list. The set of ids must match the current
    /// set; mismatches are rejected.
    ReorderTabs {
        ordered_ids: Vec<String>,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`DaemonMessage::LayoutInitRequired`]: the client picked how to
    /// seed its brand-new per-client layout. The daemon creates the layout for
    /// the connection's `client_id` and then sends [`DaemonMessage::Tabs`].
    InitLayout {
        kind: InitLayoutKind,
    },
    /// Manual ordering of the sidebar's top-level containers as a single
    /// flat list mixing workspaces and repos. Anything not present in the
    /// list falls back to alphabetical at the end (defensive — handles new
    /// items registered after the order was last persisted).
    ReorderContainers {
        ordered: Vec<ContainerRef>,
    },
    /// Set the display order of sessions within a single sidebar container.
    /// `container_id` is the workspace id, repo id, or tab id whose session
    /// list the user reordered. Stale ids in `ordered_ids` (e.g. from a
    /// session that was stopped since the drag) are silently ignored on
    /// merge. Falls back to incoming order for any session not in the list.
    ReorderSessions {
        container_id: String,
        ordered_ids: Vec<String>,
    },
    /// Split an existing pane in two along `direction`. The newly allocated
    /// pane occupies `place`; the existing pane occupies the other side. A
    /// refused split is answered with [`DaemonMessage::Error`] carrying
    /// `request_id`.
    SplitPane {
        tab_id: String,
        pane_id: String,
        direction: SplitDirection,
        place: SplitPlace,
        /// The user asked for this split by hand (a header button, a menu row,
        /// a leaf dropped on a pane edge): the split is the arrangement, so the
        /// tab keeps the sizes it has from now on instead of following its
        /// picked layout. Automatic placement leaves it false, so the tab is
        /// still rebuilt from its pick.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        touch: bool,
        new_session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the new pane follows instead of a session; refused alongside
        /// `new_session_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close a pane. If it was the only pane in the tab, the tab is removed.
    /// Otherwise the parent split collapses to the remaining sibling. A
    /// refused close is answered with [`DaemonMessage::Error`] carrying
    /// `request_id`.
    ClosePane {
        tab_id: String,
        pane_id: String,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Update a single split's ratio. `split_path` is a sequence of 0/1
    /// indices (0 = first child, 1 = second child) descending from the tab
    /// root. The value is clamped to 0.05..=0.95 by the daemon.
    SetPaneRatio {
        tab_id: String,
        split_path: Vec<u8>,
        ratio: f32,
    },
    /// Move a pane to a new location (same tab if `src_tab_id == dst_tab_id`,
    /// otherwise cross-tab). For non-replace edges, the source pane is removed
    /// from its current position (with the parent split collapsing if needed)
    /// and inserted at `edge` of the destination pane. For same-tab
    /// `replace`, the two pane session bindings are swapped so both grid
    /// positions remain intact. A refused move is rolled back and answered
    /// with [`DaemonMessage::Error`] carrying `request_id`; a move of a pane
    /// onto itself is a silent no-op.
    MovePane {
        src_tab_id: String,
        src_pane_id: String,
        dst_tab_id: String,
        dst_pane_id: String,
        edge: PaneDropEdge,
        /// Set by an edge or centre drop on a pane: the destination tab counts
        /// as arranged by hand, so later pane changes no longer rebuild its
        /// picked layout. A pill drop leaves it false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        touch: bool,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Exchange the sessions of two panes, in one tab or across two. Both
    /// panes keep their ids and both tabs keep their topology; both tabs are
    /// treated as arranged by hand. A swap of a pane with itself is a silent
    /// no-op; an unknown tab or pane, or a diff tab, is refused and changes
    /// nothing. A refused swap is answered with [`DaemonMessage::Error`]
    /// carrying `request_id`.
    SwapPanes {
        src_tab_id: String,
        src_pane_id: String,
        dst_tab_id: String,
        dst_pane_id: String,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the session a pane references without changing topology. `None`
    /// turns the pane into an empty placeholder. A session clears the pane's
    /// follow; a follow clears its session; both at once is refused with
    /// [`DaemonMessage::Error`].
    ReplacePaneSession {
        tab_id: String,
        pane_id: String,
        session_id: Option<String>,
        /// The host key of a session on another daemon; `None` is this daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host: Option<String>,
        /// What the pane follows instead of a session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        follow: Option<PaneFollow>,
    },
    /// Rebuild a tab's grid using `layout`. Pane identities (and their
    /// `session_id` bindings) are preserved — only the surrounding split
    /// tree changes. Used by the "Rearrange panes" UI to flip a tab's
    /// layout between horizontal / vertical / balanced / grid without
    /// re-spawning anything.
    RearrangeTab {
        tab_id: String,
        layout: RearrangeLayout,
    },
    /// Combine multiple existing tabs into a single new tab, removing the
    /// originals. Panes are collected in the order `tab_ids` is given. A
    /// refused merge is answered with [`DaemonMessage::Error`] carrying
    /// `request_id`.
    MergeTabs {
        tab_ids: Vec<String>,
        name: Option<String>,
        layout: MergeLayout,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Move a set of panes out of `source_tab_id` into a new tab. Panes are
    /// collected in the order `pane_ids` is given. `layout` controls how the
    /// new tab arranges them; `None` (older clients) keeps the historical
    /// horizontal tiling. `Some(_)` builds the grid via the same path as
    /// [`ClientMessage::RearrangeTab`], so the new tab can be a true grid.
    /// A refused extract is answered with [`DaemonMessage::Error`] carrying
    /// `request_id`.
    ExtractToNewTab {
        source_tab_id: String,
        pane_ids: Vec<String>,
        name: Option<String>,
        #[serde(default)]
        layout: Option<RearrangeLayout>,
        /// Echoed on the [`DaemonMessage::Error`] that refuses it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close, in this client's layout only, the panes showing sessions of
    /// another daemon: each pane whose `host` equals `host` and whose
    /// `session_id` is in `session_ids`, or every pane of `host` when `all` is
    /// set. Each client's host keys are its own, so another client's layout
    /// keeps its panes of the same key. A closed pane goes the way a removed
    /// local session's pane goes: its sibling fills the space, an emptied tab
    /// is removed and a tab still on its picked layout is rebuilt. Idempotent:
    /// no matching pane changes nothing, writes nothing and sends nothing.
    ForgetHostSessions {
        host: String,
        session_ids: Vec<String>,
        #[serde(default)]
        all: bool,
        /// Echoed on a [`DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Show each successor in place of the session it replaced, in this
    /// client's layout only: each pane whose `host` equals `host` and whose
    /// `session_id` is a rebind's `old_id` takes its `new_id`. Each client's
    /// host keys are its own, so another client's layout keeps its panes of
    /// the same key. Sent only to This PC, whose layouts hold the panes of
    /// remote hosts. A layout that changed gets its usual
    /// [`DaemonMessage::TabUpdated`]; no matching pane changes nothing, writes
    /// nothing and sends nothing. A refusal is an [`DaemonMessage::Error`]
    /// with code `tab_refused`.
    RebindHostSessions {
        host: String,
        rebinds: Vec<HostRebind>,
        /// Echoed on a [`DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Move this client's panes of one host to another, in the requester's
    /// layout only: each pane whose `host` equals `from` and whose `session_id`
    /// is in `session_ids` takes host `to` (`None` is This PC). Sent only to This
    /// PC, whose layouts hold the panes of remote hosts, when two host keys reach
    /// one daemon. The host is compared when the daemon applies it, so a pane
    /// re-bound since the client sent it is left alone. A changed tab gets its
    /// usual [`DaemonMessage::TabUpdated`]; no matching pane changes nothing and
    /// sends nothing. A refusal is an [`DaemonMessage::Error`] with code
    /// `tab_refused`.
    RehostPanes {
        from: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
        session_ids: Vec<String>,
        /// Echoed on a [`DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Close, in this client's layout only, every pane showing a session of
    /// `host`: each pane whose `session_id` is a session of `host`. A pane
    /// following a dispatch run or a subagent is not a session and stays. Each
    /// client's host keys are its own, so another client's layout keeps its
    /// panes of the same key. A closed pane goes the way a removed local
    /// session's pane goes: its sibling fills the space, an emptied tab is
    /// removed and a tab still on its picked layout is rebuilt, so a change
    /// gets its usual [`DaemonMessage::TabUpdated`] or
    /// [`DaemonMessage::TabRemoved`]. Sent only to This PC, whose layouts hold
    /// the panes of remote hosts. A refusal is an [`DaemonMessage::Error`]
    /// with this `request_id`.
    UnbindHostPanes {
        /// The host whose sessions go unbound; `None` is This PC.
        host: Option<String>,
        /// Echoed on a [`DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Add tabs at the end of this client's tab list holding sessions of
    /// `host`, built by `arrangement`, each answered by a
    /// [`DaemonMessage::TabUpdated`]. A session a pane of this client already
    /// shows is skipped. Sent only to This PC, whose layouts hold the panes of
    /// remote hosts. A refusal is an [`DaemonMessage::Error`] with this
    /// `request_id`.
    BindHostSessions {
        /// The host whose sessions are bound; `None` is This PC.
        host: Option<String>,
        session_ids: Vec<String>,
        arrangement: HostArrangement,
        /// Echoed on a [`DaemonMessage::Error`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask a host's daemon for its own hostname and every other client's
    /// non-empty layout on it, the choices a "follow the host's layout" bind
    /// offers. The host's own layout is the one whose `name` equals
    /// `host_name`, and none when either is `None`. Answered by
    /// [`DaemonMessage::HostLayouts`] with this `request_id`, or by a
    /// [`DaemonMessage::Error`] carrying it. Sent only to a daemon that lists
    /// [`FEATURE_HOST_LAYOUTS`].
    ListHostLayouts {
        /// Echoed on the answer, or on a [`DaemonMessage::Error`] refusing it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Request the list of presets available for a repo or workspace. The
    /// daemon reads `.rustling-tulip/presets.json` from the target repo (or
    /// from each member repo of a workspace) and replies with
    /// [`DaemonMessage::Presets`] carrying this `request_id`, or with an
    /// [`DaemonMessage::Error`] carrying it when the list cannot be read.
    ListPresets {
        target: PresetTarget,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Batch-spawn N sessions from a preset. The daemon expands the prompt
    /// source into raw prompts, renders templates with `variable_values`,
    /// and spawns sessions sequentially with `preset.stagger_ms` between
    /// them. Progress streams back as [`DaemonMessage::PresetLaunchProgress`].
    LaunchPreset {
        /// Client-assigned id for this preset-launch job. Older clients may
        /// omit it; the daemon normalizes an empty id to a generated one.
        #[serde(default)]
        job_id: String,
        target: PresetTarget,
        preset_id: String,
        source: LaunchPresetSource,
        /// Name → value pairs for every `prompt_at_launch` variable the
        /// preset declares (plus any user-supplied overrides for the
        /// silently-resolved ones).
        #[serde(default)]
        variable_values: Vec<(String, String)>,
        /// Override `preset.default_use_worktree` (and the repo fallback)
        /// for this launch.
        #[serde(default)]
        use_worktree_override: Option<bool>,
        /// Override `preset.tab_grouping.max_panes_per_tab` for this launch
        /// only. `None` = keep the preset's value.
        #[serde(default)]
        max_panes_per_tab_override: Option<u32>,
    },
    /// Request cancellation for an in-flight preset launch. The daemon stops
    /// before the next session spawn; already-created sessions and tabs stay.
    CancelPresetLaunch {
        job_id: String,
    },
    /// Resolve a preset's prompt source into the list of prompts that would
    /// be launched, without spawning anything. Used by the launch dialog to
    /// preview file/folder sources before the user commits. Daemon replies
    /// with [`DaemonMessage::PresetPreview`] on success or
    /// [`DaemonMessage::PresetPreviewError`] on failure (e.g. folder does
    /// not exist).
    PreviewPreset {
        /// Client-assigned request id, echoed back on the response so the
        /// caller can drop stale replies from rapid stage navigation.
        id: String,
        target: PresetTarget,
        preset_id: String,
        source: LaunchPresetSource,
        #[serde(default)]
        variable_values: Vec<(String, String)>,
    },
    /// Resolve any `Script`-kind variables in a preset by running them and
    /// capturing their output. The dialog calls this after the user reviews
    /// the rendered commands and clicks Launch; the resolved values are
    /// then forwarded to [`ClientMessage::LaunchPreset`] as plain
    /// `variable_values` entries so the daemon doesn't re-spawn the
    /// scripts. Daemon replies with [`DaemonMessage::PresetScriptsResolved`]
    /// or [`DaemonMessage::PresetScriptsError`].
    ResolvePresetScripts {
        /// Client-assigned request id, echoed back on the response.
        id: String,
        target: PresetTarget,
        preset_id: String,
        /// User-supplied values for non-script variables. These feed into
        /// `{var_name}` substitution in the scripts' args.
        #[serde(default)]
        variable_values: Vec<(String, String)>,
    },
    /// Ask for the ended-session history. The daemon replies with
    /// [`DaemonMessage::SessionHistory`] carrying this `request_id`.
    ListSessionHistory {
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Recover ended sessions from the history, in order. The daemon replies
    /// once, to the requester only, with [`DaemonMessage::RecoverResult`];
    /// the new sessions arrive through the usual `session_updated` broadcasts.
    RecoverSessions {
        #[serde(default)]
        request_id: Option<String>,
        items: Vec<RecoverItem>,
    },
    /// Ask for the names of the environment variables the daemon can read
    /// for an `${env:NAME}` reference. The daemon replies to the requester
    /// only with [`DaemonMessage::EnvNames`] carrying this `request_id`; the
    /// reply carries names, never values.
    ListEnvNames {
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Load a session's chat for this connection: the whole conversation as
    /// it stands, answered with [`DaemonMessage::Chat`] carrying this
    /// `request_id`, then the later rows as [`DaemonMessage::ChatAppend`].
    LoadChat {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop mirroring a session's chat for this connection. The daemon keeps
    /// reading it while another connection has it loaded.
    UnloadChat {
        session_id: String,
    },
    /// Follow a source's transcript for this connection: the log as it
    /// stands, answered with [`DaemonMessage::Transcript`] carrying this
    /// `request_id`, then the later entries as
    /// [`DaemonMessage::TranscriptAppend`].
    FollowTranscript {
        source: TranscriptSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop following a source's transcript for this connection.
    UnfollowTranscript {
        source: TranscriptSource,
    },
    /// Send text to the session's agent from the chat composer, during a turn
    /// too. A refusal is answered with [`DaemonMessage::Error`] carrying this
    /// `request_id`.
    ChatSend {
        session_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Answer the prompt card `prompt_id` shows. A refusal is answered with
    /// [`DaemonMessage::Error`] carrying this `request_id`.
    ChatAnswer {
        session_id: String,
        prompt_id: String,
        answer: ChatAnswerKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Pull the draft in the session's terminal prompt box into the chat:
    /// the daemon reads the whole draft, clears the box, and answers the
    /// requester alone with [`DaemonMessage::ChatDraft`] carrying this
    /// `request_id`. A refusal before any key is answered with
    /// [`DaemonMessage::Error`] carrying it.
    ChatPullDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Send the draft in the session's terminal prompt box as it stands, with
    /// one Enter. A refusal is answered with [`DaemonMessage::Error`]
    /// carrying this `request_id`.
    ChatSendDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Clear the draft in the session's terminal prompt box without reading
    /// it out: the daemon empties the box with the agent's line clears.
    /// Nothing answers a clear that emptied the box; a refusal, or a clear
    /// that left part of the draft, is answered with [`DaemonMessage::Error`]
    /// carrying this `request_id`.
    ChatClearDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Search the session's folder for the files whose path matches `query`,
    /// for a chat composer's `@` mention: answered to the requester alone
    /// with [`DaemonMessage::FileMatches`] carrying this `request_id`.
    /// `limit` is the client's cap on the matches returned, absent or zero
    /// counting as every match there is, and no answer carries more than 50.
    /// The folder is the session's first member worktree, else its cwd, the
    /// one an `UploadFile` saves into.
    SearchFiles {
        session_id: String,
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// List the commands and skills the session's agent can invoke, for a
    /// chat composer's `/` catalog: answered to the requester alone with
    /// [`DaemonMessage::Catalog`] carrying this `request_id`. The catalog is
    /// read on the session's own host, from its member worktrees (else its
    /// cwd) and the daemon user's home.
    ListCatalog {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the whole text of the result of tool call `tool_id` (a chat
    /// tool entry's id) in the session's transcript: answered to the
    /// requester alone with [`DaemonMessage::ToolResult`] carrying this
    /// `request_id`. Sent only to a daemon that lists [`FEATURE_CHAT_TOOL_RESULT`].
    GetToolResult {
        session_id: String,
        tool_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the Linear issues a client saw identified in terminal text:
    /// answered to every client with [`DaemonMessage::LinearIssues`], since
    /// the cache is shared. `request_id` is echoed only on an
    /// [`DaemonMessage::Error`]. Sent only to a daemon that lists
    /// [`FEATURE_LINEAR_LINKS`].
    GetLinearIssues {
        identifiers: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for one team's backlog issues on the Plan board. Answered to the
    /// requester alone with [`DaemonMessage::PlanBacklog`] carrying the
    /// `request_id`, or an `Error` echoing it. Sent only to a daemon that
    /// lists [`FEATURE_PLAN_BOARD`].
    GetPlanBacklog {
        team_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for one issue's whole detail for the Plan tab's docked pane.
    /// Answered to the requester alone with [`DaemonMessage::PlanIssueDetail`]
    /// carrying the `request_id`, or an `Error` echoing it. Sent only to a
    /// daemon that lists [`FEATURE_PLAN_BOARD`].
    GetPlanIssue {
        identifier: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Save the Linear team key a repo's issues are read from, or forget it
    /// when `team_key` is `None` (the daemon then infers the team). Success is
    /// a fresh [`DaemonMessage::PlanBoard`] to every watcher, and a refusal is
    /// an `Error` echoing the `request_id`. Sent only to a daemon that lists
    /// [`FEATURE_PLAN_BOARD`].
    SetRepoLinearTeam {
        repo_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Save the host's Linear API key in its secret store, replacing any
    /// saved before, or delete it when `key` is `None`. Local-only. Success
    /// is the [`DaemonMessage::LinearStatus`] broadcast; a refusal is an
    /// `Error` carrying the `request_id` and code `linear_refused`. The key
    /// redacts itself in `Debug` and is never logged. Sent only to a daemon
    /// that lists [`FEATURE_LINEAR_SETTINGS`].
    SetLinearKey {
        #[serde(default)]
        key: Option<Secret>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Turn Linear on or off for the host. Success is the
    /// [`DaemonMessage::LinearStatus`] broadcast. Sent only to a daemon that
    /// lists [`FEATURE_LINEAR_SETTINGS`].
    SetLinearEnabled {
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Check the key the host would use now against Linear, whatever the
    /// switch. The daemon answers the requester alone with
    /// [`DaemonMessage::LinearTest`] carrying the `request_id`. Sent only to
    /// a daemon that lists [`FEATURE_LINEAR_SETTINGS`].
    TestLinear {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Load a session's summary for this connection: every stretch line as
    /// it stands, answered with [`DaemonMessage::Summary`] carrying this
    /// `request_id`, then the changed lines as
    /// [`DaemonMessage::SummaryAppend`].
    LoadSummary {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Stop sending a session's summary to this connection. The daemon keeps
    /// reading the session while a connection has its chat or summary
    /// loaded.
    UnloadSummary {
        session_id: String,
    },
    /// Ask for the host's accounts. Answered to the requester alone with
    /// [`DaemonMessage::Accounts`], which echoes `request_id`. Read-only:
    /// served on any connection origin.
    ListAccounts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Switch the host agent's login to account `number`. Answered to the
    /// requester alone with [`DaemonMessage::Accounts`] after the switch,
    /// or with [`DaemonMessage::Error`] and an `account_*` code; both echo
    /// `request_id`. Served on any connection origin.
    SwitchAccount {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Add the host agent's current login to the account store, or refresh
    /// the stored account it already is. Answered like
    /// [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    AddCurrentLogin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Remove account `number` from the store. Answered like
    /// [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    RemoveAccount {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set account `number`'s alias; `None` or a blank alias removes it.
    /// Answered like [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    SetAccountAlias {
        number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alias: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Allow or forbid account `number` to spend its prepaid credits when the
    /// auto-switch engine falls back to paid usage. Answered like
    /// [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    SetAccountMaySpendCredits {
        number: u32,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the store's rotation order; `order` names every account once.
    /// Answered like [`ClientMessage::SwitchAccount`]. Local only.
    /// A tailnet connection is refused with `Error { code: local_only }`,
    /// which does not echo `request_id`.
    SetAccountOrder {
        order: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Turn auto-switch on or off, set the usage at which it switches away
    /// (`threshold_pct`, in percent), or both; a field left out keeps its
    /// value. Answered like [`ClientMessage::SwitchAccount`]; a request
    /// that sets neither field, or a threshold the host refuses, is answered
    /// `Error { code: account_refused }`. Served on any connection origin.
    SetAutoSwitch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        threshold_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set auto-switch's rules: the hysteresis, in percentage points
    /// (`hysteresis_pct`), the least time between two switches
    /// (`cooldown_secs`), how the engine picks its target (`strategy`), and
    /// the span the fleet forecast reads usage rise over, in minutes
    /// (`rate_window_minutes`); a field left out keeps its value. Answered
    /// like [`ClientMessage::SwitchAccount`]; a request that sets no field,
    /// or a rule the host refuses, is answered
    /// `Error { code: account_refused }`. Served on any connection origin.
    SetAutoSwitchRules {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hysteresis_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cooldown_secs: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strategy: Option<AutoSwitchStrategy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rate_window_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Start a daemon-driven login of a new account: the daemon runs the
    /// agent's own login in a terminal session of its own, and adds the
    /// account it ends with to the store. At most one runs at a time.
    /// Answered at once, to the requester only: `AccountLogin` `started`
    /// echoing `request_id`, or `Error` with an `account_*` code
    /// (`account_busy` while a login runs, `account_draining` while the
    /// daemon shuts down). Every connection then hears the run as
    /// [`DaemonMessage::AccountLogin`]. Local-only: a tailnet connection is
    /// answered `Error { code: local_only }`.
    StartAccountLogin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Cancel the running account login. Answered, to the requester only,
    /// by the run's terminal `AccountLogin` echoing `request_id`, or by
    /// `Error`: `account_refused` when no login runs, `account_busy` while
    /// it is starting or finishing. Local-only, as
    /// [`ClientMessage::StartAccountLogin`].
    CancelAccountLogin {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Set the slot count of the host's `kind` gate pool, 1 to 64; `None`
    /// clears it back to the gate's formula. Answered to the requester with
    /// [`DaemonMessage::GateSlotCountSet`], or with `Error`:
    /// `invalid_request` for a count outside 1 to 64, `gate_write_failed`
    /// when the write fails; each echoes `request_id`. Local-only: a tailnet
    /// connection is answered `Error { code: local_only }`, which does not
    /// echo `request_id`. Sent only to a daemon that lists
    /// [`FEATURE_GATE_STATE`].
    SetGateSlotCount {
        kind: GateSlotKind,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the host's recent gate runs. Answered to the requester with
    /// [`DaemonMessage::GateHistory`] echoing `request_id`. Sent only to a
    /// daemon that lists [`FEATURE_GATE_STATE`].
    GateHistory {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Ask for the host's costs report. Answered to the requester with
    /// [`DaemonMessage::Costs`] echoing `request_id`. Sent only to a daemon
    /// that lists [`FEATURE_COSTS`].
    GetCosts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// What another host's report already counted, per identity: this
        /// host leaves out the identity's share for every hour inside one of
        /// its spans, and its subscription when `subscription` is set.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skip: Vec<CostsCounted>,
    },
}

/// One history entry to recover, and how.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoverItem {
    /// The ended session's id: its history entry's `session_id`.
    pub history_id: String,
    /// The agent's conversation to resume, when one was chosen. `None`
    /// recovers as a fresh run.
    #[serde(default)]
    pub conversation_id: Option<String>,
    pub how: RecoverAs,
}

/// What a recovery starts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RecoverAs {
    /// The session's agent resuming the conversation, in the session's own
    /// target.
    Agent,
    /// Register `path` as a repo, then the agent resuming the conversation
    /// there.
    RegisterRepoThenAgent { path: String },
    /// A plain shell in the session's folder that types the agent's resume
    /// command for the chosen conversation; offered when the agent can
    /// resume in a shell.
    ShellResume,
    /// A plain shell in the session's folder, with nothing typed.
    Shell,
    /// A kind from a newer client. The item fails with an error.
    #[serde(other)]
    Unknown,
}

/// One history entry with what the client needs to offer it for recovery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionHistoryItem {
    pub entry: HistoryEntry,
    /// Conversations that may be the session's, newest first. Just the one
    /// when the entry knows its `conversation_id`.
    pub candidates: Vec<ConversationCandidate>,
    /// Whether the entry's folder is a git repo, registered or not.
    pub folder_is_git_repo: bool,
    /// The registered repo whose path is the entry's folder.
    #[serde(default)]
    pub folder_repo_id: Option<String>,
    /// Whether recovering the entry as a shell that resumes its conversation
    /// ([`RecoverAs::ShellResume`]) can work. Absent means false.
    #[serde(default)]
    pub shell_resume: bool,
}

/// An agent conversation a history entry may be recovered into.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationCandidate {
    /// The conversation id the agent's resume takes.
    pub id: String,
    /// When the conversation's transcript was last written.
    pub last_active: DateTime<Utc>,
    /// Its summary, else its first user message.
    #[serde(default)]
    pub title: Option<String>,
}

/// How one [`RecoverItem`] went: the new session's id, or why it failed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoverItemResult {
    pub history_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// Daemon -> Client
// ---------------------------------------------------------------------------

/// One entry in the `Worktrees` reply: a non-main git worktree for a repo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeInfo {
    /// Short branch name (e.g. `wt/brave-fox`, `feature/foo`). Empty for a
    /// worktree in detached-HEAD state.
    pub branch: String,
    /// Absolute path to the worktree directory on disk.
    pub path: String,
    /// Whether a session is using this worktree, and if so whether it's still
    /// running. `Active` entries are still launchable — a second agent in a
    /// live tree is allowed behind a confirm — but the picker flags them.
    pub status: RootWorktreeStatus,
    /// Absolute path of the group folder this worktree belongs to (a marked
    /// `wt.<slug>/<name>/` folder, or `wt.<slug>/` in older layouts), when
    /// it lives under the RT worktrees root. `None` for worktrees created
    /// outside RT, which are listed and launchable but carry no group metadata.
    #[serde(default)]
    pub group_path: Option<String>,
    /// Bytes used by the whole group. `None` when `group_path` is `None` or
    /// the size walk failed.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Most recent modified time (unix seconds) across the group. `None` under
    /// the same conditions as `size_bytes`.
    #[serde(default)]
    pub last_modified_unix: Option<i64>,
}

/// Status of one `wt.<branch>/` group as discovered by
/// [`ClientMessage::InspectWorktreesRoot`].
///
/// New variants must default-deserialize through `#[serde(other)] Unknown`
/// so a client speaking an older protocol still decodes the snapshot
/// (containing message keeps decoding, single entry's status renders as
/// "Unknown" in the UI).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RootWorktreeStatus {
    /// At least one live (non-stopped, non-abandoned) session is using a
    /// member of this group. Deletion is refused.
    Active,
    /// A session record references this group but is currently stopped
    /// or abandoned. Safe to delete after explicit user confirm — the
    /// session can be Resumed before deletion if the user changes their
    /// mind.
    Detached,
    /// No session in the registry references this group. Safe to delete
    /// without further consequences. This is the bucket that the bulk
    /// "Delete all stale" action targets.
    Stale,
    /// Forward-compat absorber for clients that decode a newer status
    /// kind we don't recognize yet. Treat as "Detached" for the purpose
    /// of bulk-delete safety.
    #[serde(other)]
    Unknown,
}

/// One member within a `wt.<branch>/` group: the on-disk worktree path
/// plus the originating repo's working-tree path (resolved from the
/// member's `.git` gitfile), used by the daemon to invoke
/// `git -C <repo> worktree remove`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RootWorktreeMember {
    pub worktree_path: String,
    /// Absolute path of the originating repo's working tree. `None` when
    /// the gitfile inside the worktree is unreadable, points at a
    /// non-existent repo, or has been corrupted. Deletion falls back to
    /// plain `fs::remove_dir_all` in that case.
    pub repo_path: Option<String>,
    /// Best-effort display name (leaf component of `repo_path` when
    /// known; otherwise leaf component of `worktree_path`).
    pub repo_name_hint: String,
}

/// How a `wt.<branch>/` group maps back onto something spawnable. Resolved by
/// the daemon from each member's originating repo, so the client can offer
/// "launch a session here" without re-deriving the mapping itself.
///
/// New variants must default-deserialize through `#[serde(other)] Unknown` so
/// a client speaking an older protocol still decodes the snapshot; an
/// unrecognized target renders as "launch unavailable" rather than breaking
/// the whole modal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorktreeLaunchTarget {
    /// Single-member group whose originating repo is registered.
    Single {
        repo_id: String,
        /// Branch checked out in the member worktree. `None` for a detached
        /// HEAD; clients fall back to the group's branch slug for labelling.
        branch: Option<String>,
        /// The worktree directory to pin the spawn to.
        worktree_path: String,
    },
    /// Multi-member group whose members are all repos of one workspace.
    Workspace {
        workspace_id: String,
        /// Branch checked out in the first member worktree; see
        /// [`WorktreeLaunchTarget::Single::branch`].
        branch: Option<String>,
        /// Members of that workspace this group has worktrees for. Workspace
        /// members missing here get a fresh worktree at the derived path.
        members: Vec<PinnedMemberWorktree>,
    },
    #[serde(other)]
    Unknown,
}

/// One `wt.<branch>/` group under the worktrees root.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RootWorktreeEntry {
    /// Absolute path of the group directory itself: a marked
    /// `wt.<branch>/<name>/` folder, or the `wt.<branch>/` directory for
    /// older layouts. This is the address `DeleteWorktreeAt` operates on.
    pub path: String,
    /// Display label: the repo or workspace name a marked group folder was
    /// created for, or for older layouts the "anchor" (common-ancestor
    /// prefix of member repo parents, sanitized). Pure display field.
    pub anchor: String,
    /// Branch slug (`<wt.>` prefix already stripped).
    pub branch_slug: String,
    /// One entry per member worktree in the group.
    /// A single-repo session has one member; a workspace session has
    /// one per workspace member.
    pub members: Vec<RootWorktreeMember>,
    pub status: RootWorktreeStatus,
    /// Session id referencing this group, if any. For Active and
    /// Detached statuses this points at the owning session. None for
    /// Stale.
    pub session_id: Option<String>,
    /// Total bytes used by all member directories under this group.
    /// Best-effort: `None` if the walk fails (permission errors, etc.).
    pub size_bytes: Option<u64>,
    /// Most recent modified timestamp (unix seconds) across the group's
    /// member directories. `None` if no readable metadata.
    pub last_modified_unix: Option<i64>,
    /// What a "launch a session here" would spawn, or `None` when the group
    /// can't be mapped onto a registered repo or workspace.
    #[serde(default)]
    pub launch: Option<WorktreeLaunchTarget>,
    /// Why `launch` is `None`, phrased for a disabled button's tooltip.
    #[serde(default)]
    pub launch_blocked_reason: Option<String>,
}

/// One process holding open handles inside a worktree directory that
/// `discard_session` failed to remove. Populated by the daemon's
/// Restart Manager probe on Windows; empty list on other platforms.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeLockingProcess {
    pub pid: u32,
    /// Friendly process name (typically the exe leaf, e.g. `node.exe`).
    pub name: String,
    /// Full command line joined with spaces. `None` when the process
    /// exited between the lock probe and the cmdline enrichment.
    #[serde(default)]
    pub cmdline: Option<String>,
}

/// One member worktree that survived every cleanup attempt during
/// `discard_session` (or its retry). Surfaced inside
/// [`DaemonMessage::WorktreeCleanupFailed`] so the frontend modal can
/// show the path, why it failed, and which processes are blocking it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeCleanupFailure {
    /// Absolute path of the member worktree dir that's still on disk.
    pub member_path: String,
    /// Absolute path of the originating repo. Sent so the retry handler
    /// can re-run `git worktree remove` without the frontend needing to
    /// look up which repo owns the worktree.
    pub repo_path: String,
    /// Concatenated error chain from the final cleanup attempt
    /// (e.g. `git worktree remove (retry): ...; fs::remove_dir_all: ...`).
    pub reason: String,
    /// Processes holding open handles inside `member_path`. Empty if
    /// the Restart Manager probe didn't return anything or the daemon
    /// is running on a non-Windows host.
    #[serde(default)]
    pub locking_processes: Vec<WorktreeLockingProcess>,
}

/// One cleanup target inside a [`ClientMessage::RetryWorktreeCleanup`]
/// request. The daemon validates `member_path` is under the configured
/// worktrees root before touching anything (defence against a
/// confused-deputy attack via a crafted message).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetryWorktreeTarget {
    pub member_path: String,
    pub repo_path: String,
}

/// Why a [`DaemonMessage::FileSnapshot`] carries no text. Set when the
/// daemon refuses to ship a side it judged non-text or over its size cap;
/// `old` and `new` are both empty in that case, so the client renders a
/// placeholder instead of a diff of garbage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnapshotUnavailable {
    /// A side is not text: a NUL byte in its first 8000 bytes, or bytes
    /// that are not valid UTF-8. Covers a PNG or an executable, and a file
    /// the worktree holds in a non-UTF-8 code page.
    Binary,
    /// A side is larger than the daemon's snapshot cap. `bytes` is the
    /// larger of the two sides' sizes and `limit` the cap that rejected it.
    TooLarge { bytes: u64, limit: u64 },
    /// Forward-compat fallback: a reason the current build doesn't know.
    /// The client renders its generic "cannot display this file" text.
    /// Daemon never constructs this directly.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "`SessionUpdated` carries the whole canonical `SessionSnapshot`, the \
              wire's session shape; boxing it would churn every daemon and client \
              match arm that reads the session"
)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonMessage {
    /// `protocol_version` is the negotiated wire version the daemon picked
    /// from the intersection of its `SUPPORTED_PROTOCOL_VERSIONS` and the
    /// client's advertised set. `supported_versions` echoes the daemon's full
    /// support list so the client can dim feature-gated UI when running
    /// against an older daemon. `features` names the capabilities this daemon
    /// has beyond the negotiated version (`FEATURE_*` constants); a client
    /// keeps strings it does not know and offers a capability only when it is
    /// listed. Absent (and never sent) when empty.
    Welcome {
        protocol_version: u32,
        #[serde(default)]
        supported_versions: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
        /// This daemon's stable id, kept across restarts
        /// ([`FEATURE_DAEMON_ID`]). Absent from a daemon that has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        daemon_id: Option<String>,
        /// Where the daemon sees this connection come from, decided by the
        /// listener that accepted it, never by anything the client sent. A
        /// hint for the client's UI (it may disable host-only controls); the
        /// daemon's own checks never read it back. Absent from an older
        /// daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<ConnectionOrigin>,
        /// The daemon build's version ([`BUILD_VERSION`]), so a client can
        /// tell how old the host is. Absent from an older daemon.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        build_version: Option<String>,
    },
    /// Reply to [`ClientMessage::ListAccounts`], sent to the requester only:
    /// every account the host knows and the auto-switch state. `auto` is
    /// `None` on a host that cannot run auto-switch, and carries
    /// `enabled: false` while it is off. `request_id`
    /// echoes the id the request set (`None` when it set none).
    Accounts {
        #[serde(default)]
        accounts: Vec<AccountSnapshot>,
        #[serde(default)]
        auto: Option<AutoSwitchState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Broadcast to every client when the accounts or the auto-switch state
    /// change; the same two fields as [`DaemonMessage::Accounts`].
    AccountsUpdated {
        #[serde(default)]
        accounts: Vec<AccountSnapshot>,
        #[serde(default)]
        auto: Option<AutoSwitchState>,
    },
    /// Broadcast to every client when something happens to the host's
    /// accounts, such as a switch. A daemon that sends it lists
    /// [`FEATURE_ACCOUNT_EVENTS`].
    AccountEvent {
        event: AccountEventKind,
    },
    /// The host's gate slots, sent at the initial state and on change by a
    /// daemon that lists [`FEATURE_GATE_STATE`]. `None` means no gate state.
    GateState {
        #[serde(default)]
        state: Option<Box<GateState>>,
    },
    /// One performance sample of the host machine's CPU and memory, sent
    /// each interval to a connection that sent
    /// [`ClientMessage::WatchPerf`] `on: true`, by a daemon that lists
    /// [`FEATURE_PERF_MONITOR`].
    Perf {
        sample: PerfSample,
    },
    /// Every live dispatch run, sent after `Welcome` beside `Sessions` and
    /// again to a connection whose stream lagged, by a daemon that lists
    /// [`FEATURE_DISPATCH_RUNS`].
    DispatchRuns {
        runs: Vec<DispatchRunSnapshot>,
    },
    /// A dispatch run appeared or changed.
    DispatchRunUpdated {
        run: DispatchRunSnapshot,
    },
    /// A dispatch run ended: its live-run file went, or its process died.
    DispatchRunRemoved {
        run_id: String,
    },
    /// The answer to a [`ClientMessage::SetGateSlotCount`] that was written,
    /// echoing its `kind`, `count` and `request_id`.
    GateSlotCountSet {
        kind: GateSlotKind,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`ClientMessage::GateHistory`]: the recent runs, every
    /// open run (a run may be in both lists), and one summary row per
    /// repository, command and remote flag over the last seven days.
    GateHistory {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default)]
        runs: Vec<GateHistoryRun>,
        #[serde(default)]
        open: Vec<GateHistoryRun>,
        #[serde(default)]
        summary: Vec<GateCommandSummary>,
    },
    /// The answer to [`ClientMessage::GetCosts`], echoing its `request_id`.
    /// `report` is `None` when this daemon keeps no costs (no accounts
    /// service, or an elevated daemon) or the report could not be built.
    Costs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<CostsReport>,
    },
    /// A daemon-driven account login's progress
    /// ([`ClientMessage::StartAccountLogin`]): `started` once its terminal
    /// session (`session_id`) runs, then exactly one of `succeeded`,
    /// `failed` or `cancelled`, with `message` saying why when there is
    /// more to say. Broadcast to every client with `request_id` `None`; the
    /// requester of a start, or of a cancel, also gets its answer directly,
    /// echoing its `request_id`.
    AccountLogin {
        state: AccountLoginState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    AuthFailed {
        reason: String,
    },
    /// Acknowledgement that the daemon has finished its
    /// [`ClientMessage::Shutdown`] teardown (`shutdown_all` complete; the
    /// daemon will exit imminently). Clients listening for this can close
    /// their window without waiting for the WebSocket itself to close —
    /// the daemon-side WS Close is wedged by the time the handler returns
    /// because of how axum drops the upgraded socket, and on Windows the
    /// TCP FIN can take several seconds to surface in `WebView2`.
    /// Additive on top of protocol v15 (no version bump): older clients
    /// route this through `InboundDaemonMessage::Unknown` and ignore it.
    ShutdownAck {},
    /// Per-member branch fate for a pending discard. Reply to
    /// [`ClientMessage::PreviewDiscard`].
    DiscardPreview {
        session_id: String,
        members: Vec<MemberBranchFate>,
    },
    Repos {
        repos: Vec<RepoEntry>,
    },
    Workspaces {
        workspaces: Vec<WorkspaceEntry>,
    },
    VscodeWorkspaceSuggestion {
        repo_id: String,
        suggestion: VscodeWorkspaceSuggestion,
    },
    VscodeWorkspacesScanned {
        path: String,
        suggestions: Vec<VscodeWorkspaceSuggestion>,
    },
    Branches {
        repo_id: String,
        branches: Vec<String>,
        current: Option<String>,
        /// Remote-tracking branches as short names (`origin/main`), so the
        /// base-branch picker can offer a ref that is actually current
        /// rather than only long-stale local ones.
        #[serde(default)]
        remote_branches: Vec<String>,
    },
    /// Reply to [`ClientMessage::ListWorktrees`]. Lists all non-main
    /// worktrees for the given repo, each annotated with whether an active
    /// session is currently using it.
    Worktrees {
        repo_id: String,
        worktrees: Vec<WorktreeInfo>,
    },
    /// Reply to [`ClientMessage::SuggestBranchName`]: a branch name free in
    /// every member repo. `target` echoes the request so a client with several
    /// open spawn forms can route the reply to the one that asked, and
    /// `request_id` echoes the id that request set (`None` when it set none).
    BranchNameSuggestion {
        target: SuggestTarget,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Broadcast whenever the worktrees root changes — fired both in
    /// response to [`ClientMessage::SetWorktreesRoot`] and at first
    /// `Welcome` so a freshly-connected client knows the current value
    /// without polling. `is_override` is true iff the active path came
    /// from the user setting (vs the env/default fallback).
    WorktreesRootChanged {
        root: String,
        is_override: bool,
    },
    /// Retired with LAN access: it stays decodable, and the daemon never
    /// sends it.
    LanStatus {
        enabled: bool,
        port: u16,
        fingerprint: Option<String>,
        addresses: Vec<String>,
    },
    /// Current keep-awake state. Broadcast in response to
    /// [`ClientMessage::SetKeepAwakeMode`] and whenever the hold engages or
    /// releases as sessions change, and sent once at initial state so a
    /// freshly-connected client can render the Settings UI without polling.
    /// `mode` is the persisted user setting and `enabled` is `mode` other
    /// than [`KeepAwakeMode::Off`]; `active` is true iff the OS hold is
    /// currently engaged — a session meets the mode's condition.
    KeepAwakeStatus {
        enabled: bool,
        #[serde(default)]
        mode: KeepAwakeMode,
        active: bool,
    },
    /// Whether the daemon's log filter runs at the detailed level. Broadcast
    /// in response to [`ClientMessage::SetDetailedLogging`] and sent once at
    /// initial state, so a freshly-connected client renders the switch
    /// without polling.
    DetailedLogging {
        enabled: bool,
    },
    /// Every registered agent's launch command, blank when unset. Sent once
    /// at initial state and broadcast after every
    /// [`ClientMessage::SetAgentCommand`].
    AgentCommands {
        commands: Vec<AgentCommandEntry>,
    },
    /// The host's effective default shell: the stored choice, or `auto` when
    /// nothing is stored or the stored id is unknown. Sent once at initial
    /// state and broadcast after every [`ClientMessage::SetDefaultShell`].
    DefaultShell {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
    /// The host's finished-subagent listing rule, as stored. Sent once at
    /// initial state and broadcast after every
    /// [`ClientMessage::SetSubagentListing`].
    SubagentListing {
        listing: SubagentListing,
    },
    /// The host's default-shell choices, in the order the Settings row lists
    /// them, Automatic first and Custom last. Sent only to the client that
    /// asked with [`ClientMessage::ListShellChoices`].
    ShellChoices {
        choices: Vec<ShellChoice>,
    },
    /// How far `agent`'s user settings file holds the daemon's hooks. Sent
    /// only to the client that asked with
    /// [`ClientMessage::GetAgentUserHooks`] or
    /// [`ClientMessage::SetAgentUserHooks`]; after a failed Set it carries the
    /// file's current state and `error`.
    AgentUserHooks {
        agent: AgentId,
        #[serde(default)]
        state: UserHooksWire,
        /// The settings file the state was read from, as the daemon's host
        /// writes it; `None` when the state is `unsupported`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// Why the request failed, naming the file and the cause.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// The request's `request_id`, echoed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Every registered agent's descriptor, in the daemon's order. Sent once
    /// per connection, after `Welcome` and before `Sessions`.
    Agents {
        agents: Vec<AgentDescriptor>,
    },
    /// Every agent's Settings page values, keyed by agent. Sent after
    /// [`DaemonMessage::Agents`] at initial state and broadcast after every
    /// [`ClientMessage::SetAgentSettings`].
    AgentSettings {
        settings: std::collections::BTreeMap<AgentId, OptionValues>,
    },
    /// Current remote (Tailscale) access status. Sent once at initial state
    /// and broadcast on every change: a [`ClientMessage::ConfigureRemote`],
    /// or the tailnet listener's own state moving (Tailscale going down, a
    /// certificate loading, a rename). `enabled` is the persisted
    /// `remote.json` switch, `port` its configured port, and `state` what the
    /// listener is doing. It never carries a token.
    RemoteStatus {
        enabled: bool,
        port: u16,
        state: RemoteState,
    },
    /// How the daemon's start-up resume went: `resumed` sessions came back
    /// continuing their own conversation, and `left_in_recover` stayed for
    /// Recover because they could not be resumed. Sent at most once to each
    /// client in a daemon run: at initial state when the resume has already
    /// finished, or when it finishes for a client that connected while it
    /// ran. A start with nothing to resume sends none.
    ResumeReport {
        resumed: u32,
        left_in_recover: u32,
    },
    /// The agent of session `session_id`, which runs inside the session's
    /// shell, ended and left the shell in the pane. Sent to every client once
    /// per agent run: on the agent's `SessionEnd` hook, or once the shell's
    /// prompt is back on screen when no hook said so.
    AgentExited {
        session_id: String,
    },
    /// Something the daemon did, or would not do, to session `session_id`'s
    /// terminal on its own, for the client to tell the user. Sent to every
    /// client.
    SessionNotice {
        session_id: String,
        notice: SessionNoticeKind,
    },
    /// Retired with LAN pairing: it stays decodable, and the daemon never
    /// sends it.
    PairingStarted {
        code: String,
        ttl_secs: u32,
    },
    /// Retired with LAN pairing: it stays decodable, and the daemon never
    /// sends it.
    PairingEnded {
        reason: PairingEndReason,
    },
    /// Reply to [`ClientMessage::InspectWorktreesRoot`]. Carries every
    /// `wt.<branch>/` group discovered under the current root, plus a
    /// snapshot of the root path itself so the client can reconcile
    /// against any concurrent root change.
    WorktreesRootSnapshot {
        root: String,
        is_override: bool,
        entries: Vec<RootWorktreeEntry>,
    },
    /// Emitted by `discard_session` (and by the retry handler) when one
    /// or more member worktrees survived every cleanup attempt — git
    /// remove failed, the retry failed, and `fs::remove_dir_all` also
    /// failed (the directory is wedged by open handles, almost always
    /// from grandchild processes the PTY kill didn't reach: dev servers,
    /// build subprocesses, the user's editor, etc.). The frontend shows
    /// the list of locking processes (Restart Manager API on Windows;
    /// empty list elsewhere) and offers Kill-and-retry / Open-in-Explorer
    /// / Ignore. See [`ClientMessage::RetryWorktreeCleanup`].
    WorktreeCleanupFailed {
        session_id: String,
        /// Human-readable label for the discarded session (e.g. the
        /// branch name) so the modal can identify which session this is
        /// about without the frontend having to look it up.
        session_label: String,
        failures: Vec<WorktreeCleanupFailure>,
    },
    Sessions {
        sessions: Vec<SessionSnapshot>,
    },
    SessionUpdated {
        session: SessionSnapshot,
        /// The `request_id` of the spawn, duplicate or session appearance
        /// change this reply answers; only on the reply sent to the
        /// requester, never on a broadcast.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    SessionRemoved {
        session_id: String,
    },
    /// An in-place spawn (`SpawnTarget::Single { use_worktree: false }`) would
    /// switch a dirty working tree to a different branch. The daemon declines
    /// rather than touch uncommitted work, and asks the client how to proceed;
    /// the client confirms by resending the same spawn with a `checkout_strategy`
    /// of `Carry` or `Stash`.
    CheckoutConfirmRequired {
        repo_id: String,
        branch: String,
        /// Count of uncommitted (index + worktree) changes that would be
        /// affected, for the confirmation prompt.
        dirty_count: u32,
        /// The `request_id` of the spawn this prompt declines; only the
        /// requester receives the prompt. Absent from older daemons.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`ClientMessage::GetSpawnConfig`]. `config` is `None` when
    /// the session no longer exists or pre-dates spawn-config persistence
    /// (orphan sidecars written before v13). UIs that prefilled a dialog
    /// optimistically should fall back to Settings defaults in that case.
    /// The config's `extra_env` carries references, never secret values.
    SpawnConfigReply {
        session_id: String,
        config: Option<SpawnConfig>,
    },
    PtyOutput {
        session_id: String,
        data_b64: String,
    },
    Attention {
        session_id: String,
        reason: AttentionReason,
    },
    /// A one-shot alert for a waiting session, for clients to toast.
    WaitingAlert {
        session_id: String,
        #[serde(default)]
        kind: Option<AlertKind>,
        /// At most 100 characters, for the toast body.
        notification: String,
        source: SummarySource,
    },
    WorkspaceSpawnPreview {
        workspace_id: String,
        branch_name: String,
        per_member: Vec<MemberSpawnPreview>,
        /// The `request_id` of the [`ClientMessage::PreviewWorkspaceSpawn`] this
        /// answers; absent when the request carried none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`ClientMessage::PreviewSpawn`].
    SpawnPreview {
        repo_id: String,
        branch_name: String,
        preview: MemberSpawnPreview,
        /// The `request_id` of the [`ClientMessage::PreviewSpawn`] this
        /// answers; absent when the request carried none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Reply to [`ClientMessage::FetchRepo`]. `error` carries git's message
    /// when the fetch failed; the client reports it as a freshness caveat
    /// rather than an error, since a stale comparison is still usable.
    RepoFetched {
        repo_id: String,
        error: Option<String>,
    },
    Commits {
        repo_id: String,
        commits: Vec<GitCommit>,
        /// Echoed from the request so the client can tell whether this is
        /// a fresh listing (`offset == 0`, replace local state) or an
        /// append for "load more" (`offset > 0`, push onto the existing
        /// list).
        #[serde(default)]
        offset: u32,
        /// Echoed from the request so the sidebar can route the response
        /// to the correct workspace section.
        #[serde(default)]
        worktree_path: Option<String>,
    },
    CommitDetail {
        repo_id: String,
        detail: GitCommitDetail,
    },
    FileDiff {
        repo_id: String,
        path: String,
        against: Option<String>,
        diff: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    RemoteUrl(GitRemoteUrl),
    RepoStatus {
        repo_id: String,
        /// Files with index-vs-HEAD differences (the "STAGED" bucket).
        /// `status` is the porcelain X column (`A`, `M`, `D`, `R`).
        index_changes: Vec<GitFileChange>,
        /// Files with worktree-vs-index differences (the "CHANGES" bucket).
        /// `status` is the porcelain Y column. Untracked files appear here
        /// with `status = "?"`.
        worktree_changes: Vec<GitFileChange>,
        /// `None` = registered repo's main tree; `Some(path)` = the session
        /// worktree the status was computed against. The sidebar uses this
        /// to route events to the correct workspace section.
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Successful response to [`ClientMessage::CommitRepo`].
    CommitOk {
        repo_id: String,
        sha: String,
        short_sha: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Failure response to a stage/unstage/commit/discard/stash request.
    /// `operation` is one of `"stage"`, `"unstage"`, `"commit"`,
    /// `"discard"`, `"stash_push"`, `"stash_pop"`, `"stash_apply"`,
    /// `"stash_drop"` so the UI can attribute the error.
    GitWriteError {
        repo_id: String,
        operation: String,
        error: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Response to [`ClientMessage::ListStashes`] and a broadcast after any
    /// successful stash push/pop/drop. Carries the full current stash list
    /// in `stash@{0}` → `stash@{N}` order (newest first).
    Stashes {
        repo_id: String,
        stashes: Vec<GitStash>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Response to [`ClientMessage::OpenDiffTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    DiffTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`ClientMessage::OpenViewerTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    ViewerTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`ClientMessage::OpenFollowTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    FollowTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`ClientMessage::OpenDashboardTab`]. Carries the tab id
    /// (new or pre-existing) so the requesting client can activate it.
    DashboardTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`ClientMessage::OpenCostsTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    CostsTabOpened {
        id: String,
        tab_id: String,
    },
    /// Response to [`ClientMessage::OpenPlanTab`]. Carries the tab id (new
    /// or pre-existing) so the requesting client can activate it.
    PlanTabOpened {
        id: String,
        tab_id: String,
    },
    /// The summarizer's settings, providers, key states and the day's spend.
    /// Sent on connect and on every change.
    SummarizerStatus {
        settings: SummarizerSettings,
        providers: Vec<SummarizerProvider>,
        keys: Vec<SummarizerKey>,
        spend_today_usd: f64,
        cap_reached: bool,
    },
    /// The answer to [`ClientMessage::TestSummary`], to its requester alone.
    SummaryTest {
        result: SummaryTestResult,
        latency_ms: u64,
        cost_usd: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Every session's facts and the day's totals, to Dashboard watchers
    /// only (see [`ClientMessage::WatchDashboard`]).
    DashboardFacts {
        facts: Vec<SessionFacts>,
        totals: DayTotals,
        /// When the issue cache last synced; `None` before the first sync.
        #[serde(default)]
        linear_synced_at: Option<DateTime<Utc>>,
    },
    /// The answer to [`ClientMessage::DumpScreen`]: the session's grid as
    /// plain-text rows (trailing spaces trimmed) and its rules' trace over it.
    ScreenDump {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        cols: u16,
        rows: u16,
        #[serde(default)]
        grid: Vec<String>,
        #[serde(default)]
        title: Option<String>,
        /// The session's agent; `None` for a plain shell.
        #[serde(default)]
        agent: Option<AgentId>,
        #[serde(default)]
        explanation: ScreenExplanation,
    },
    /// The answer to [`ClientMessage::SendFallbackPush`]: how many phones
    /// are registered for relay push (`phones`), and for how many of them the
    /// relay took the push (`sent`).
    FallbackPushSent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        phones: u32,
        sent: u32,
    },
    /// The answer to [`ClientMessage::GetSessionDetail`].
    SessionDetail {
        session_id: String,
        /// The whole summary ring, newest first.
        #[serde(default)]
        lines: Vec<SummaryLine>,
        /// The session's first real user prompt, at most 2 KB.
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        work: RecentWork,
        /// When the session started; `None` from a daemon that predates it.
        #[serde(default)]
        started_at: Option<DateTime<Utc>>,
        /// The worktree path of each of the session's members, in member
        /// order.
        #[serde(default)]
        worktrees: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The activity track's stretches over the last `hours` hours, to
    /// Dashboard watchers only.
    ActivityTracks {
        now: DateTime<Utc>,
        hours: u32,
        segments: Vec<ActivitySegment>,
    },
    /// Response to [`ClientMessage::GetFileSnapshot`]. `old` + `new` are
    /// the file contents Monaco's `DiffEditor` needs to render. `language`
    /// is an extension-derived hint (e.g. `"typescript"`, `"rust"`); the
    /// client uses it to set Monaco's model language for syntax
    /// highlighting. `unavailable` is set when the daemon refused a side
    /// as binary or oversized, in which case `old` and `new` are both
    /// empty; absent for an ordinary text diff.
    FileSnapshot {
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        old: String,
        new: String,
        language: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unavailable: Option<SnapshotUnavailable>,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// Failure response to [`ClientMessage::GetFileSnapshot`].
    FileSnapshotError {
        id: String,
        repo_id: String,
        path: String,
        against: Option<String>,
        error: String,
        #[serde(default)]
        worktree_path: Option<String>,
    },
    /// First response to [`ClientMessage::FetchFile`]. `resolved_path` is the
    /// canonical host path of the file, as display text; `size` is its
    /// length in bytes when the transfer began.
    FileFetchStarted {
        id: String,
        resolved_path: String,
        size: u64,
    },
    /// One piece of a [`ClientMessage::FetchFile`] or
    /// [`ClientMessage::FetchFolder`] transfer, base64-encoded. `seq` counts
    /// from 0; concatenating the chunks in order gives the file, or the
    /// folder's archive.
    FileChunk {
        id: String,
        seq: u64,
        data_b64: String,
    },
    /// The [`ClientMessage::FetchFile`] or [`ClientMessage::FetchFolder`]
    /// transfer finished; every chunk has been sent.
    FileFetchDone {
        id: String,
    },
    /// The [`ClientMessage::FetchFile`] or [`ClientMessage::FetchFolder`]
    /// transfer failed (refused path, directory for a file, file for a
    /// folder, a folder over its limits, unreadable file). No further
    /// messages for `id` follow.
    FileFetchError {
        id: String,
        error: String,
    },
    /// First response to an accepted [`ClientMessage::FetchFolder`].
    /// `resolved_path` is the canonical host path of the folder, as display
    /// text; `files` and `bytes` count the files the archive holds and their
    /// total size uncompressed, as the walk found them. A file that shrinks
    /// or goes after the walk sends less, never more.
    FolderFetchStarted {
        id: String,
        resolved_path: String,
        files: u64,
        bytes: u64,
    },
    /// The answer to [`ClientMessage::StatPath`]: what the path names, its
    /// size in bytes for a file (0 for anything else), and when it last
    /// changed.
    PathStat {
        id: String,
        kind: PathKind,
        size: u64,
        /// When it last changed, in milliseconds since the Unix epoch (UTC),
        /// when the host can say; absent from a host that cannot, and from a
        /// missing or refused path.
        #[serde(default)]
        modified: Option<i64>,
    },
    /// The answer to [`ClientMessage::StatPaths`]: one entry per target, in
    /// the request's order.
    PathStats {
        id: String,
        stats: Vec<PathStatEntry>,
    },
    /// The answer to [`ClientMessage::GetHostInfo`]: the host's OS, its
    /// user's home folder (none when the host cannot say) and its roots
    /// (each drive on Windows, as `C:\`; `/` elsewhere), as display text.
    HostInfo {
        id: String,
        os: HostOsKind,
        home: Option<String>,
        roots: Vec<String>,
    },
    /// The answer to [`ClientMessage::ListDir`]: one page of the folder's
    /// entries, in order. `path` is the path exactly as the client sent it,
    /// so it can be sent again for the next page or a subfolder.
    /// `next_cursor` is sent back for the next page; none ends the listing.
    /// `error` says why the folder could not be listed (with no entries).
    DirListing {
        id: String,
        path: String,
        entries: Vec<DirEntry>,
        #[serde(default)]
        next_cursor: Option<String>,
        #[serde(default)]
        error: Option<String>,
    },
    /// The answer to [`ClientMessage::ListSessionFolders`]: a workspace's
    /// member worktrees, registered paths and git worktrees, in member order,
    /// or for a shell the repo holding its working directory. A hint: the
    /// check at fetch time is the boundary. `error` carries an unknown
    /// session, or the reason a repo's worktrees could not be read, with the
    /// folders that did read.
    SessionFolders {
        id: String,
        folders: Vec<SessionFolder>,
        #[serde(default)]
        error: Option<String>,
    },
    /// The answer to [`ClientMessage::UploadFile`]: the file is saved at
    /// `path`, the absolute host path as display text.
    FileUploaded {
        request_id: String,
        session_id: String,
        path: String,
    },
    /// The host has launched the installer for `version`; it restarts
    /// shortly. The answer to [`ClientMessage::RemoteUpdate`].
    RemoteUpdateStarted {
        request_id: String,
        version: String,
    },
    /// How the last update of this host ended, from what the updater
    /// recorded; sent to every connection after its `Welcome` while the
    /// daemon holds one.
    HostUpdateResult {
        /// The version replaced; `None` on a first install.
        #[serde(default)]
        from: Option<String>,
        /// The version the update installs.
        to: String,
        /// Whether the update is in place.
        ok: bool,
        /// The line that says what happened.
        message: String,
    },
    /// A host update was asked for and will go ahead in `seconds` unless a
    /// local connection sends [`ClientMessage::CancelHostUpdate`] with this
    /// `update_id`. Sent only to local connections: to each one attached
    /// when the countdown starts, and with the seconds left to one that
    /// connects or lags during it. `update_id` is the daemon's own id,
    /// never the requester's `request_id`; `requested_by` is display text
    /// naming who asked.
    HostUpdateScheduled {
        update_id: String,
        requested_by: String,
        version: String,
        seconds: u32,
    },
    /// The countdown for `update_id` ended uncancelled: the update goes
    /// ahead now. Sent to local connections before the installer starts,
    /// so the app can quit first; the daemon waits a while for it to.
    HostUpdateLaunched {
        update_id: String,
    },
    /// The update counting down as `update_id` was cancelled and will not
    /// run. Sent only to local connections.
    HostUpdateCanceled {
        update_id: String,
    },
    /// The answer to [`ClientMessage::UpdateConnectedClients`]: how many
    /// connections were told to update themselves (`native`), told to reload
    /// (`phones`), and left out because they cannot update themselves
    /// (`too_old`).
    ConnectedClientsNotified {
        request_id: Option<String>,
        native: u32,
        phones: u32,
        too_old: u32,
    },
    /// The host asked this client to update itself by the rule every update
    /// follows: fetch the newest official release itself and check its hash.
    /// `update_id` is the host's id for the request; `requested_by` is
    /// display text naming who asked. The client runs the countdown.
    UpdateYourself {
        update_id: String,
        requested_by: String,
    },
    /// The host offers a newer phone app: reload the page. Sent to each phone
    /// connection.
    ReloadApp,
    /// Bytes of a file followed by [`ClientMessage::TailFile`], base64,
    /// at most 64 KiB a message. `path` is the path as the request named it;
    /// `offset` is the file offset of the first byte. `reset` marks a
    /// follow's first message (a restarted follow's included), and later
    /// means the file shrank, was replaced or rewritten, came back after
    /// going missing, or grew by more than 64 KiB since the last message
    /// (this data is then its last 64 KiB): the client drops what it holds,
    /// chunks that arrived before this one included, and starts over from
    /// this data.
    FileTail {
        session_id: String,
        path: String,
        data_b64: String,
        offset: u64,
        #[serde(default)]
        reset: bool,
    },
    /// Persisted scrollback bytes (raw PTY output for interactive sessions,
    /// raw stream-json lines for headless), base64-encoded. `truncated` is
    /// true when the on-disk ring buffer overflowed at some point and the
    /// caller should surface "earlier output discarded" to the user.
    Scrollback {
        session_id: String,
        data_b64: String,
        truncated: bool,
        /// The `request_id` of the [`ClientMessage::LoadScrollback`] this
        /// reply answers; only the requester receives it. When set, this
        /// reply is queued before any `PtyOutput` from the forwarder that
        /// request starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// True only when this reply came from a live snapshot, the
        /// connection's previous forwarder for the session has fully
        /// stopped, and a new forwarder starts after this reply: output the
        /// client held back before it is then already in the history. Known
        /// limit: under heavy output the lifecycle task's drain can lag, and
        /// the snapshot then misses chunks the old forwarder delivered.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forwarder_restarted: bool,
    },
    /// Initial tab snapshot sent on connect.
    Tabs {
        tabs: Vec<TabEntry>,
    },
    /// Sent instead of [`DaemonMessage::Tabs`] when a client connects with a
    /// `client_id` the daemon has never seen. The client shows a first-connect
    /// chooser and replies with [`ClientMessage::InitLayout`]; the daemon then
    /// creates the layout and sends `Tabs`. Clients that don't recognize this
    /// message (older builds) just won't render tabs until they send any tab
    /// mutation, which lazily creates an empty layout.
    LayoutInitRequired {
        /// Whether a pre-per-client global layout is available to adopt.
        has_legacy: bool,
        /// Count of currently-running sessions (for the "open all" option).
        active_session_count: u32,
        /// Other clients' non-empty layouts that can be cloned.
        clonable: Vec<ClonableLayout>,
    },
    /// Answer to [`ClientMessage::ListHostLayouts`]: the daemon's own hostname
    /// and every other client's non-empty layout on it. The host's own layout
    /// is the one whose `name` equals `host_name`, and none when either is
    /// `None`.
    HostLayouts {
        /// The daemon's own hostname; `None` when it cannot be read.
        #[serde(default)]
        host_name: Option<String>,
        layouts: Vec<HostLayout>,
        /// Echoed from the [`ClientMessage::ListHostLayouts`] answering it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Broadcast on any structural change to a single tab (create, rename,
    /// split, close pane, ratio adjustment, move, session-prune).
    TabUpdated {
        tab: TabEntry,
    },
    /// Broadcast when a tab is closed (explicit close or last pane removed).
    TabRemoved {
        tab_id: String,
    },
    /// Cheap broadcast for drag-reorder; avoids resending full `TabEntry`
    /// payloads.
    TabsReordered {
        ordered_ids: Vec<String>,
    },
    /// Manual sidebar-container order. Broadcast on initial connect (so
    /// new clients render in the persisted order) and after every
    /// successful `ReorderContainers`. An empty vec means "no manual
    /// order is set; client should fall back to alphabetical".
    ContainersReordered {
        ordered: Vec<ContainerRef>,
    },
    /// Broadcast after a successful `ReorderSessions` and replayed on
    /// initial connect for every container that has a stored order.
    SessionsReordered {
        container_id: String,
        ordered_ids: Vec<String>,
    },
    /// Response to [`ClientMessage::ParseVscodeWorkspace`].
    VscodeWorkspaceParsed {
        suggestion: VscodeWorkspaceSuggestion,
    },
    /// Response to [`ClientMessage::ListPresets`], echoing its `request_id`.
    Presets {
        target: PresetTarget,
        entries: Vec<PresetEntry>,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Streamed updates while a `LaunchPreset` batch runs. UI uses
    /// `current_tab_id` to auto-switch into the freshly populated tab.
    PresetLaunchProgress {
        #[serde(default)]
        job_id: String,
        preset_id: String,
        total: u32,
        launched: u32,
        /// Most-recent tab the launcher is filling. `None` when the preset's
        /// `tab_grouping` is `None` (sessions go to sidebar only).
        #[serde(default)]
        current_tab_id: Option<String>,
        /// All tabs created during this launch so far, in creation order.
        #[serde(default)]
        tab_ids: Vec<String>,
    },
    /// Emitted when a batch fails partway. Sessions and tabs already
    /// created are kept; the user can decide what to do with them.
    PresetLaunchFailed {
        #[serde(default)]
        job_id: String,
        preset_id: String,
        error: String,
        #[serde(default)]
        partial_session_ids: Vec<String>,
        #[serde(default)]
        partial_tab_ids: Vec<String>,
    },
    /// Streamed snapshot of the daemon-visible preset launch job. Future UI
    /// progress and cancellation surfaces key off this job id.
    PresetLaunchJobUpdated {
        job: PresetLaunchJobSnapshot,
    },
    /// Response to [`ClientMessage::PreviewPreset`]. Echoes the request `id`
    /// so the caller can correlate; carries the resolved prompts list.
    PresetPreview {
        id: String,
        prompts: Vec<String>,
    },
    /// Failure response to [`ClientMessage::PreviewPreset`]. The dialog
    /// surfaces `error` to the user; `id` correlates against the in-flight
    /// request so stale responses can be dropped.
    PresetPreviewError {
        id: String,
        error: String,
    },
    /// Successful response to [`ClientMessage::ResolvePresetScripts`].
    /// `values` carries the *full* resolved variable map (user inputs +
    /// script outputs), ready to be passed to `LaunchPreset` as-is.
    /// `executed_commands` lets the dialog confirm to the user which
    /// commands actually ran, even if their `args` contained env or var
    /// substitution that wasn't obvious in the unresolved form.
    PresetScriptsResolved {
        id: String,
        values: Vec<(String, String)>,
        executed_commands: Vec<ScriptCommandPreview>,
    },
    /// Failure response to [`ClientMessage::ResolvePresetScripts`].
    /// `variable_name` names the variable whose resolution failed (a script
    /// variable or any other), so the dialog can mark it; it is absent when
    /// the failure came before any variable was resolved.
    PresetScriptsError {
        id: String,
        error: String,
        #[serde(default)]
        variable_name: Option<String>,
    },
    Error {
        message: String,
        /// The `request_id` of the spawn, duplicate, session appearance
        /// change or git read (`RepoStatus`, `ListStashes`, `ListCommits`,
        /// `GetCommit`, `GetRemoteUrl`), spawn preview (`PreviewSpawn`,
        /// `PreviewWorkspaceSpawn`), branch-name suggestion
        /// (`SuggestBranchName`), preset list (`ListPresets`), an upload
        /// (`UploadFile`), a host update (`RemoteUpdate`) or chat request
        /// (`LoadChat`, `LoadSummary`, `ChatSend`, `ChatAnswer`) that failed,
        /// on the reply to its requester.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// The failure's stable machine-readable code, one of
        /// [`error_codes`]; a client keeps a code it does not know as an
        /// opaque string. `None` from a daemon that predates codes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// A user-requested action was refused or failed in a way that warrants a
    /// blocking modal rather than a transient toast — e.g. a worktree spawn
    /// that collided with an in-use worktree, or a "remove worktree" discard
    /// blocked because another live session still uses it. `title` is the
    /// modal heading, `detail` the explanation, and `hint` an optional
    /// actionable next step.
    ActionFailed {
        title: String,
        detail: String,
        #[serde(default)]
        hint: Option<String>,
        /// The `request_id` of the spawn, duplicate or session appearance
        /// change that failed, on the reply to its requester.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The ended-session history, newest end first. Sent to the requester of
    /// [`ClientMessage::ListSessionHistory`] with its `request_id`, and
    /// broadcast with `request_id: null` whenever the history changes.
    SessionHistory {
        #[serde(default)]
        request_id: Option<String>,
        items: Vec<SessionHistoryItem>,
    },
    /// The outcome of [`ClientMessage::RecoverSessions`], one result per item
    /// in request order, sent to the requester only.
    RecoverResult {
        #[serde(default)]
        request_id: Option<String>,
        results: Vec<RecoverItemResult>,
    },
    /// The answer to [`ClientMessage::ListEnvNames`], sent to the requester
    /// only with its `request_id`: every variable set to a non-empty value in
    /// the daemon's environment, the user environment or the system
    /// environment, with the scopes it is set in. Names only, never values.
    EnvNames {
        names: Vec<EnvName>,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// The asking device's pairing request is waiting for the owner, sent to
    /// that device with its request id.
    DevicePairPending {
        request_id: String,
        /// How long the request stays open for approval.
        expires_in_secs: u64,
    },
    /// How a device's pairing request ended, sent to the asking device.
    DevicePairDecided {
        request_id: String,
        outcome: DevicePairOutcome,
    },
    /// The issued token, sent once to the device that redeemed its code.
    /// `token` never prints in `{:?}`.
    DeviceToken {
        device_id: String,
        token: Secret,
    },
    /// A pairing step on the asking device failed; nothing was issued.
    DevicePairFailed {
        reason: String,
    },
    /// The waiting pairing requests, sent to the owner's local client.
    PendingDevices {
        requests: Vec<PendingDevice>,
    },
    /// The one-time code for a request the owner approved, or for a
    /// CLI-minted code when `request_id` is `None`; sent to the owner's local
    /// client. `code` never prints in `{:?}`.
    DevicePairCode {
        request_id: Option<String>,
        code: Secret,
        expires_in_secs: u64,
    },
    /// Every approved device, sent to the owner's local client.
    Devices {
        devices: Vec<DeviceInfo>,
    },
    /// This device's push state: the daemon's VAPID public key (base64url),
    /// `endpoint`, which no channel this daemon stores has, so it is always
    /// `None` (never printed in `{:?}`), and the two switches.
    PushStatus {
        vapid_public_key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        endpoint: Option<Secret>,
        /// The registered APNs or FCM device token (`None` when none is
        /// registered; never printed in `{:?}`), which the native
        /// app compares with its current token to re-register.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_token: Option<Secret>,
        needs_you: bool,
        finished: bool,
        /// Whether this subscription is held while the owner is at the desk:
        /// its Needs you push arrives when the owner leaves, if the session
        /// still needs the user, and its Finished push is dropped then. True
        /// when nothing is registered.
        #[serde(default = "default_true")]
        hold_at_desk: bool,
        /// The stored Finished grace in seconds; `None` when none is stored
        /// or nothing is registered, which is the daemon's default of 5 s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        finished_grace_secs: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`ClientMessage::LoadChat`], sent to the requester with
    /// its `request_id`: the session's chat as it stands. `hidden` counts the
    /// rows the display cap dropped in front of `entries`; `screen` is the
    /// composer and dialog as they are now.
    Chat {
        session_id: String,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        hidden: u32,
        screen: ChatScreen,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        /// True when the daemon's mirror is still reading the transcript, so
        /// this reply is not yet the whole chat; the full chat follows
        /// without a `request_id`.
        #[serde(default)]
        catching_up: bool,
    },
    /// Chat rows that arrived after the load, sent to loaders only. An entry
    /// whose id is already known replaces it. `removed` names the entries
    /// that leave the chat: a live answer the transcript's answer, sent in
    /// the same message, takes the place of.
    ChatAppend {
        session_id: String,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        removed: Vec<String>,
    },
    /// The answer to [`ClientMessage::FollowTranscript`], sent to the
    /// requester with its `request_id`: the source's transcript as it stands.
    /// `hidden` counts the entries the cap dropped in front of `entries`.
    /// Sent unsolicited (`request_id` `None`) to followers when the source's
    /// log restarts, which replaces what they hold.
    Transcript {
        source: TranscriptSource,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        hidden: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Transcript entries that arrived after the follow, sent to followers
    /// only. An entry whose id is already known replaces it. `ended` is true
    /// on the last append of a source that has ended.
    TranscriptAppend {
        source: TranscriptSource,
        #[serde(default)]
        entries: Vec<ChatEntry>,
        #[serde(default)]
        ended: bool,
    },
    /// The dialog or composer state changed, sent to loaders only.
    ChatScreenChanged {
        session_id: String,
        screen: ChatScreen,
    },
    /// The answer to [`ClientMessage::ChatPullDraft`], sent to the requester
    /// alone with its `request_id`: the draft's `text` as the box held it,
    /// and whether the box last read empty (`cleared`). Once any key of the
    /// clear was typed the pull answers with this, never an `Error`; a draft
    /// left in the box, whole or in part, has `cleared` false.
    ChatDraft {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        text: String,
        cleared: bool,
    },
    /// The answer to [`ClientMessage::SearchFiles`], sent to the requester
    /// with its `request_id`: the session folder's files whose path matches
    /// the query, best first, each with the reference the session's agent
    /// reads it by. `truncated` says more files matched than `matches`
    /// carries. An unknown session, or one with no folder, is answered with
    /// no matches and `truncated` false.
    FileMatches {
        session_id: String,
        #[serde(default)]
        matches: Vec<FileMatch>,
        #[serde(default)]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`ClientMessage::ListCatalog`], sent to the requester
    /// with its `request_id`: the commands and skills the session's agent can
    /// invoke, sorted by name. An unknown session, or one with no agent (a
    /// plain shell no agent was typed into), is answered with no entries.
    Catalog {
        session_id: String,
        #[serde(default)]
        entries: Vec<CatalogEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`ClientMessage::GetToolResult`], sent to the requester
    /// with its `request_id`: the tool result's text, which keeps at most
    /// [`TOOL_RESULT_FULL_CAP`] bytes of the result, cut at a character
    /// boundary and closed with a line saying how much it left out ("… N more
    /// lines", or "… N more characters" for text of one line), with
    /// `truncated` set when it left anything out; `text` is `None` for an
    /// unknown session, one whose agent keeps no transcript, a tool id the
    /// transcript holds no result for, or a background script's dispatch
    /// receipt.
    ToolResult {
        session_id: String,
        tool_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default)]
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The host's Linear context, sent to every client at connect and again
    /// whenever any of it changes: `team_keys` are the workspace's team keys,
    /// which an identifier must carry to count; `workspace` is the
    /// workspace's `urlKey`, which issue URLs are built from; and
    /// `key_configured` says whether the daemon has a Linear API key. Sent
    /// only by a daemon that lists [`FEATURE_LINEAR_LINKS`].
    LinearContext {
        #[serde(default)]
        team_keys: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
        #[serde(default)]
        key_configured: bool,
    },
    /// Linear issues fetched for the identifiers clients asked for, sent to
    /// every client since the cache is shared. An issue whose identifier is
    /// already known replaces it.
    LinearIssues {
        #[serde(default)]
        issues: Vec<LinearIssue>,
    },
    /// The host's Linear settings and connection status, sent to every
    /// client at connect and again whenever any of it changes: whether
    /// Linear is on, the state of the key in use, the workspace's name and
    /// team keys it reaches, and the display text of the last failed Linear
    /// request (cleared by the next success). Sent only by a daemon that
    /// lists [`FEATURE_LINEAR_SETTINGS`].
    LinearStatus {
        enabled: bool,
        key: LinearKeyState,
        #[serde(default)]
        workspace_name: Option<String>,
        #[serde(default)]
        team_keys: Vec<String>,
        #[serde(default)]
        last_error: Option<String>,
        /// True when the key in use is the one saved in the secret store,
        /// false for `LINEAR_API_KEY` or no key.
        #[serde(default)]
        key_saved: bool,
    },
    /// The Plan board, sent to every watcher at once on subscribe and on each
    /// change. Sent only by a daemon that lists [`FEATURE_PLAN_BOARD`].
    PlanBoard {
        board: PlanBoard,
    },
    /// The answer to [`ClientMessage::GetPlanBacklog`] for one team, sent to
    /// the requester alone with its `request_id`: the team's backlog issues,
    /// when the daemon last read the board, and whether that read was stale.
    PlanBacklog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        team_key: String,
        #[serde(default)]
        issues: Vec<PlanIssue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fetched_at: Option<DateTime<Utc>>,
        #[serde(default)]
        stale: bool,
    },
    /// The answer to [`ClientMessage::GetPlanIssue`], sent to the requester
    /// alone with its `request_id`: the issue's detail.
    PlanIssueDetail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        detail: Box<PlanIssueDetail>,
    },
    /// The answer to [`ClientMessage::TestLinear`], to the requester alone:
    /// exactly one of `workspace_name` (with the `team_keys` the key reaches)
    /// and `error` is set.
    LinearTest {
        #[serde(default)]
        workspace_name: Option<String>,
        #[serde(default)]
        team_keys: Vec<String>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The answer to [`ClientMessage::LoadSummary`], sent to the requester
    /// with its `request_id`: every stretch line of the session's chat as it
    /// stands. Sent unsolicited (`request_id` `None`) to summary loaders as a
    /// fresh start, after the transcript's first read and after the chat
    /// started over.
    Summary {
        session_id: String,
        #[serde(default)]
        lines: Vec<StretchLine>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// The stretch lines that changed since the last summary message, sent to
    /// summary loaders only. A line whose id is already known replaces it.
    SummaryAppend {
        session_id: String,
        #[serde(default)]
        lines: Vec<StretchLine>,
    },
    /// The work still running beside the session's chat, for the strip over
    /// its composer: the subagents, the background shells and the earliest
    /// pending wakeup. Sent to chat and summary loaders only, once per
    /// loader: to a new loader right after its `Chat` or `Summary` reply, and
    /// to every loader when it changes. Empty lists and no wakeup hide the
    /// strip.
    ChatWork {
        session_id: String,
        #[serde(default)]
        subagents: Vec<WorkSubagent>,
        #[serde(default)]
        shells: Vec<WorkShell>,
        /// When the earliest pending wakeup fires.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wakeup_at: Option<DateTime<Utc>>,
    },
    /// The model the session's main agent answers with, as its transcript's
    /// newest main-thread reply names it. Sent to chat loaders only: to a new
    /// loader right after its `Chat` reply when a model is known, and to
    /// every loader when it or its effort changes. A conversation switch sends one with no
    /// model until the new conversation's first reply names one.
    ChatModel {
        session_id: String,
        /// The model's id, as the agent names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The model in the form a person reads, which the agent plugin
        /// formats; the id itself when the plugin knows no better one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// The effort the agent reports for the main agent, verbatim; none
        /// when the newest reply names none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        /// The text the chat sends to open the agent's own model switcher;
        /// none when the agent has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        switch_command: Option<String>,
    },
}

/// One file a [`DaemonMessage::FileMatches`] answer carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileMatch {
    /// The file's path relative to the session's folder, `/`-separated.
    pub path: String,
    /// How the session's agent reads that file in a prompt, as its plugin's
    /// `file_reference` forms it.
    pub reference: String,
}

/// One command or skill a [`DaemonMessage::Catalog`] answer carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogEntry {
    /// The name the entry is invoked by, without its `/`.
    pub name: String,
    /// Whether the entry is a command or a skill.
    pub kind: CatalogEntryKind,
    /// The one-line description shown beside the name, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Where the entry was read from.
    pub source: CatalogEntrySource,
    /// Invoking the entry opens an overlay or dialog in the terminal that the
    /// chat cannot answer, so the chat sends the user there.
    #[serde(default)]
    pub opens_terminal: bool,
}

/// What a [`CatalogEntry`] is invoked as.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogEntryKind {
    /// A command the agent runs.
    Command,
    /// A skill the agent loads.
    Skill,
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}

/// Where a [`CatalogEntry`] was read from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CatalogEntrySource {
    /// A command the agent ships itself.
    BuiltIn,
    /// Saved under the agent's own home.
    User,
    /// Carried by the session's own folders.
    Project,
    /// A source this build does not know.
    #[serde(other)]
    Unknown,
}

/// One Linear issue a [`DaemonMessage::LinearIssues`] carries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinearIssue {
    /// The issue's identifier, such as `RT-134`: its team key and number.
    pub identifier: String,
    /// The issue's title.
    pub title: String,
    /// The issue's Linear URL.
    pub url: String,
    /// The issue's workflow state, when Linear reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<LinearState>,
    /// Linear's priority for the issue: 0 (none) to 4 (low).
    #[serde(default)]
    pub priority: u8,
    /// Linear's name for that priority, such as `Urgent`.
    #[serde(default)]
    pub priority_label: String,
    /// The name of the issue's project, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The names of the releases the issue belongs to.
    #[serde(default)]
    pub releases: Vec<String>,
    /// The display name of the issue's assignee, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// When the issue last changed in Linear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    /// When Linear reports the issue completed; `None` while it is not, or
    /// when the copy predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// When the daemon last fetched the issue.
    pub fetched_at: DateTime<Utc>,
    /// The last refresh of the issue failed, so this is the cached copy.
    #[serde(default)]
    pub stale: bool,
}

/// The workflow state of a [`LinearIssue`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinearState {
    /// The state's name, such as `In Progress`.
    pub name: String,
    /// What kind of state it is.
    pub kind: LinearStateKind,
    /// The state's colour, as Linear's `#rrggbb`.
    pub color: String,
}

/// What kind of workflow state a [`LinearState`] is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinearStateKind {
    /// An issue the team has not triaged yet.
    Triage,
    /// An issue the team has not scheduled.
    Backlog,
    /// An issue planned but not started.
    Unstarted,
    /// An issue being worked on.
    Started,
    /// An issue that is finished.
    Completed,
    /// An issue dropped without being finished.
    Canceled,
    /// A kind this build does not know.
    #[serde(other)]
    Unknown,
}

/// Parse-time wrapper around [`ClientMessage`] that captures unknown message
/// types as `Unknown { type_tag, raw }` instead of failing. The daemon reads
/// from the wire via [`Self::from_json_str`] and matches on the result:
/// `Known(msg)` to dispatch normally, `Unknown { .. }` to log, answering with
/// an `Error` only a frame that carries a top-level string `request_id`.
///
/// This is the wire-level implementation of forward-compatible deserialization:
/// a v(N+1) client speaking to a v(N) daemon may send message types the
/// daemon doesn't know yet. Today those would crash decoding; with the
/// wrapper, the daemon logs the unknown type and continues servicing the
/// connection.
#[derive(Debug, Clone)]
#[expect(
    clippy::large_enum_variant,
    reason = "a parse-time wrapper that lives only until dispatch; boxing the known message \
              would change every consumer to save bytes on a value never stored"
)]
pub enum InboundClientMessage {
    Known(ClientMessage),
    Unknown {
        type_tag: String,
        raw: serde_json::Value,
    },
}

impl InboundClientMessage {
    /// Parse a JSON frame received from a client. Returns `Err` only for
    /// frames that aren't valid JSON at all; unknown message types resolve
    /// to `Ok(Unknown { .. })`.
    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(s)?;
        if let Ok(known) = serde_json::from_value::<ClientMessage>(value.clone()) {
            return Ok(Self::Known(known));
        }
        let type_tag = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| "<missing-type>".to_string(), String::from);
        Ok(Self::Unknown {
            type_tag,
            raw: value,
        })
    }

    /// The frame's top-level `request_id` when it is a string, for answering
    /// a frame the daemon could not decode. `None` for a decoded message.
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Known(_) => None,
            Self::Unknown { raw, .. } => raw.get("request_id").and_then(serde_json::Value::as_str),
        }
    }

    /// Whether an undecodable frame's `type` names a [`ClientMessage`]
    /// variant, so its fields, not its type, were refused. `false` for a
    /// decoded message.
    #[must_use]
    pub fn names_known_type(&self) -> bool {
        match self {
            Self::Known(_) => false,
            Self::Unknown { raw, .. } => raw
                .get("type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(client_message_type_is_known),
        }
    }
}

/// Whether `type_tag` is the wire tag of a [`ClientMessage`] variant. Feeds
/// serde a map holding only the tag: an unknown tag fails with
/// `unknown_variant`, which [`TagProbeError`] records; a known one fails on a
/// missing field or decodes.
fn client_message_type_is_known(type_tag: &str) -> bool {
    use serde::de::value::MapDeserializer;
    let fields = std::iter::once(("type", type_tag));
    let probe: MapDeserializer<'_, _, TagProbeError> = MapDeserializer::new(fields);
    match ClientMessage::deserialize(probe) {
        Ok(_) => true,
        Err(err) => !err.unknown_variant,
    }
}

/// The error a [`client_message_type_is_known`] probe decodes with: it notes
/// whether serde refused the tag itself.
#[derive(Debug)]
struct TagProbeError {
    unknown_variant: bool,
}

impl std::fmt::Display for TagProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.unknown_variant {
            f.write_str("unknown message type")
        } else {
            f.write_str("known message type")
        }
    }
}

impl std::error::Error for TagProbeError {}

impl serde::de::Error for TagProbeError {
    fn custom<T: std::fmt::Display>(_msg: T) -> Self {
        Self {
            unknown_variant: false,
        }
    }

    fn unknown_variant(_variant: &str, _expected: &'static [&'static str]) -> Self {
        Self {
            unknown_variant: true,
        }
    }
}

/// Parse-time wrapper around [`DaemonMessage`]; symmetric to
/// [`InboundClientMessage`]. Used by clients (the native client, tests) that
/// consume daemon output, so a message type they do not know is logged and
/// dropped instead of failing the connection.
#[derive(Debug, Clone)]
pub enum InboundDaemonMessage {
    /// Boxed because `DaemonMessage` is a wide tagged enum (~264 bytes,
    /// dominated by `SessionUpdated`); keeping it in-line would force
    /// the wrapper to be that size for every Unknown frame too.
    Known(Box<DaemonMessage>),
    Unknown {
        type_tag: String,
        raw: serde_json::Value,
    },
}

impl InboundDaemonMessage {
    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(s)?;
        if let Ok(known) = serde_json::from_value::<DaemonMessage>(value.clone()) {
            return Ok(Self::Known(Box::new(known)));
        }
        let type_tag = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| "<missing-type>".to_string(), String::from);
        Ok(Self::Unknown {
            type_tag,
            raw: value,
        })
    }
}

/// A single resolved script invocation. The dialog renders these in the
/// "Scripts to run" preview list and as a confirmation strip in the
/// post-resolution toast.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScriptCommandPreview {
    pub variable_name: String,
    pub cmd: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberSpawnPreview {
    pub repo_id: String,
    pub repo_name: String,
    pub branch_exists: bool,
    /// Base branch *name* the daemon settled on — the caller's explicit
    /// value, else the repo's default. `None` when the target branch
    /// already exists and nothing will be created.
    pub effective_base: Option<String>,
    pub worktree_path: String,
    /// The ref actually handed to `git worktree add`. Differs from
    /// `effective_base` when the daemon upgraded a local branch name to its
    /// remote-tracking counterpart (`main` → `origin/main`).
    #[serde(default)]
    pub resolved_base_ref: Option<String>,
    /// Remote-tracking ref `effective_base` was compared against, when one
    /// exists.
    #[serde(default)]
    pub base_remote_ref: Option<String>,
    /// How many commits the *local* `effective_base` trails
    /// `base_remote_ref`. Non-zero means the local branch is stale; the UI
    /// surfaces it so forking from a long-untouched local ref stops being
    /// a silent surprise.
    #[serde(default)]
    pub base_behind_remote: Option<u32>,
    /// Whether a worktree directory already sits at `worktree_path`. When
    /// true the daemon binds to it as-is unless the client asks for
    /// [`WorktreeReusePolicy::RecreateFromBase`], and `effective_base` is
    /// therefore ignored.
    #[serde(default)]
    pub worktree_exists: bool,
    /// Abbreviated HEAD of the existing worktree, when there is one.
    #[serde(default)]
    pub existing_worktree_head: Option<String>,
    /// Whether the existing worktree has uncommitted changes. Recreating it
    /// would discard them, so the client must warn before offering that.
    #[serde(default)]
    pub existing_worktree_dirty: bool,
    /// How many commits the existing worktree's HEAD trails the resolved
    /// base. This is the number that catches "this branch forked from a
    /// main that has since moved N commits".
    #[serde(default)]
    pub existing_worktree_behind_base: Option<u32>,
    /// Abbreviated tip of a pre-existing branch when it exists but no
    /// worktree directory does — the leftover a discarded session leaves
    /// behind. A fresh worktree add attaches that branch at this tip
    /// unless the spawn asks for
    /// [`WorktreeReusePolicy::RecreateFromBase`].
    #[serde(default)]
    pub existing_branch_head: Option<String>,
    /// How many commits that branch-only leftover trails the resolved base.
    #[serde(default)]
    pub existing_branch_behind_base: Option<u32>,
}

/// What to do when a worktree directory already exists at the path a spawn
/// wants to use. Grows a catch-all so an older daemon decoding a newer
/// choice falls back to the non-destructive path.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeReusePolicy {
    /// Bind to the existing worktree untouched. The base branch is ignored —
    /// the worktree keeps whatever fork point it was created with.
    #[default]
    Reuse,
    /// Remove the existing worktree and re-add it from the resolved base.
    /// Destructive: uncommitted work in that worktree is lost.
    RecreateFromBase,
    /// Create a fresh branch and worktree, and refuse the spawn outright when
    /// either the worktree directory or the branch already exists — the
    /// leftover of a discarded session.
    ///
    /// Sent by callers that never showed a collision prompt (launch-last,
    /// presets) so a stale leftover is never attached silently. Not the serde
    /// default: an older client's omitted field still means [`Self::Reuse`].
    RefuseLeftover,
    #[serde(other)]
    Unknown,
}

/// Which repo or workspace a branch-name suggestion is for.
///
/// Echoed back on [`DaemonMessage::BranchNameSuggestion`] so a client with
/// several open spawn forms can route the reply to the one that asked. A
/// client with two waits that share one target also sets `request_id` on the
/// request, and the reply echoes it; a request that set none gets none back.
#[derive(Debug, Clone, Hash, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SuggestTarget {
    Repo {
        repo_id: String,
    },
    Workspace {
        workspace_id: String,
    },
    #[serde(other)]
    Unknown,
}

/// What remote access is doing, as [`DaemonMessage::RemoteStatus`] reports
/// it. `Off` whenever the `remote.json` switch is off. With the switch on,
/// `CertFailed` can also mean the listener never started (a certificate dir
/// that could not be created); every other arm is the running listener's
/// state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteState {
    /// Remote access is switched off; no listener runs.
    Off,
    /// The listener started and has not heard from Tailscale yet, or its
    /// first certificate check is still running.
    Starting,
    /// The `tailscale` CLI was not found.
    NotInstalled,
    /// The CLI could not reach `tailscaled`.
    NotRunning,
    /// `tailscaled` refused this Windows user: it is in use by another user,
    /// or runs in server mode.
    OtherWindowsUser,
    /// Tailscale is logged out or stopped.
    NotConnected,
    /// The CLI timed out, printed output that does not parse, or failed
    /// another way; `reason` is a fixed text naming which of the three, with
    /// no file path, CLI output or address in it. The CLI's own error text is
    /// in the daemon log.
    TailscaleError { reason: String },
    /// HTTPS certificates are disabled in the tailnet's admin console, so the
    /// listener stays down.
    HttpsDisabled,
    /// This host's node is tagged, so it has no owner to admit and the
    /// listener binds nothing.
    HostTagged,
    /// No certificate is in service for another reason, or the listener's
    /// certificate dir could not be created; `reason` says which.
    CertFailed { reason: String },
    /// The configured port stayed in use on every tailnet address, so the
    /// listener did not start.
    PortInUse,
    /// Every tailnet address failed to bind for another reason; `reason` is a
    /// fixed text with no file path, OS error text or tailnet address in it.
    /// The bind error itself is in the daemon log.
    BindFailed { reason: String },
    /// Serving at `https://{name}:{port}`. `cert_expires_at` is the
    /// certificate's `notAfter` in Unix seconds, `None` when it could not be
    /// read. `cli_slow` is set while the Tailscale CLI keeps timing out or
    /// failing transiently and the listener serves on regardless; the next
    /// good answer clears it. Absent (an older daemon) reads as `false`.
    Serving {
        name: String,
        port: u16,
        cert_expires_at: Option<u64>,
        #[serde(default)]
        cli_slow: bool,
    },
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------
// Git inspection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitCommit {
    pub sha: String,
    pub short_sha: String,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitFileChange {
    pub path: String,
    /// Single-character status from `git status --porcelain` or `git
    /// diff-tree`: `M`, `A`, `D`, `R`, `?`, etc.
    pub status: String,
    /// Source path for renames (`R` status); `None` otherwise.
    pub from_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitCommitDetail {
    pub commit: GitCommit,
    pub body: String,
    pub parent_shas: Vec<String>,
    pub changes: Vec<GitFileChange>,
}

/// One stash entry from `git stash list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitStash {
    /// Stash ref, e.g. `stash@{0}`. Stable for the duration of the listing
    /// only — drop/pop renumbers subsequent stashes, so the UI must
    /// re-request after every write.
    pub id: String,
    /// `%gs` from `git stash list` — the subject line including the
    /// "WIP on <branch>: <sha> <message>" prefix git generates.
    pub subject: String,
    /// ISO-8601 timestamp from `%aI`.
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitRemoteUrl {
    pub repo_id: String,
    /// Raw URL from `git remote get-url origin` (or other remote).
    pub raw_url: String,
    /// Canonicalized https form for browser links, when recognizable
    /// (github / gitlab / bitbucket). `None` for unknown forge formats.
    pub web_url: Option<String>,
    /// Forge identifier: `github`, `gitlab`, `bitbucket`, or `unknown`.
    pub forge: String,
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect/panic; failure messages aid debugging"
)]
mod tests {
    use super::*;

    #[test]
    fn session_history_item_shell_resume_defaults_to_false() {
        let json = serde_json::json!({
            "entry": {
                "session_id": "s1", "label": "label", "kind": "single",
                "mode": "interactive", "agent": "claude", "members": [],
                "ended_at": "2026-09-28T09:00:00Z",
                "end": {"type": "stopped_by_user"}, "source": "record"
            },
            "candidates": [],
            "folder_is_git_repo": false
        });
        let item: SessionHistoryItem =
            serde_json::from_value(json).expect("an item from before the field decodes");
        assert!(!item.shell_resume, "no key means the shell cannot resume");
    }

    #[test]
    fn retired_lan_variants_still_decode() {
        for json in [
            r#"{"type":"configure_lan","enabled":true,"port":8787}"#,
            r#"{"type":"start_pairing"}"#,
            r#"{"type":"cancel_pairing"}"#,
        ] {
            let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
            let decoded = InboundClientMessage::from_json_str(json)
                .expect("a retired client message decodes");
            let InboundClientMessage::Known(msg) = decoded else {
                panic!("{json} decodes as a known message");
            };
            assert_eq!(
                serde_json::to_value(&msg).expect("serializes"),
                value,
                "{json} round-trips"
            );
        }
        for json in [
            r#"{"type":"lan_status","enabled":false,"port":8787,"fingerprint":null,"addresses":[]}"#,
            r#"{"type":"pairing_started","code":"123456","ttl_secs":120}"#,
            r#"{"type":"pairing_ended","reason":"cancelled"}"#,
        ] {
            let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
            let msg: DaemonMessage =
                serde_json::from_str(json).expect("a retired daemon message decodes");
            assert_eq!(
                serde_json::to_value(&msg).expect("serializes"),
                value,
                "{json} round-trips"
            );
        }
    }

    #[test]
    fn device_pair_messages_round_trip() {
        let client_messages = [
            ClientMessage::DevicePairRequest,
            ClientMessage::DevicePairCancel,
            ClientMessage::DevicePairRedeem {
                request_id: "r1".to_owned(),
                code: Secret("123456".to_owned()),
            },
            ClientMessage::ListPendingDevices,
            ClientMessage::ApproveDevice {
                request_id: "r1".to_owned(),
            },
            ClientMessage::DenyDevice {
                request_id: "r1".to_owned(),
            },
            ClientMessage::MintDevicePairCode,
            ClientMessage::ListDevices,
            ClientMessage::RevokeDevice {
                device_id: "d1".to_owned(),
            },
            ClientMessage::ForgetDevice {
                device_id: "d1".to_owned(),
            },
        ];
        for msg in client_messages {
            let json = serde_json::to_string(&msg).expect("serializes");
            let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
            let InboundClientMessage::Known(back) = decoded else {
                panic!("{json} decodes as a known message");
            };
            assert_eq!(
                serde_json::to_value(&back).expect("serializes"),
                serde_json::to_value(&msg).expect("serializes"),
                "{json} round-trips"
            );
        }

        for json in [
            r#"{"type":"device_pair_pending","request_id":"r1","expires_in_secs":300}"#,
            r#"{"type":"device_pair_decided","request_id":"r1","outcome":"approved"}"#,
            r#"{"type":"device_token","device_id":"d1","token":"tok"}"#,
            r#"{"type":"device_pair_failed","reason":"no"}"#,
            r#"{"type":"pending_devices","requests":[{"request_id":"r1","name":"phone","login":"o@example.com","asked_at":"2026-10-23T10:00:00Z","approved":false}]}"#,
            r#"{"type":"device_pair_code","request_id":null,"code":"123456","expires_in_secs":120}"#,
            r#"{"type":"devices","devices":[{"device_id":"d1","name":"phone","login":"o@example.com","created_at":"2026-10-23T10:00:00Z","last_seen":null,"revoked":false,"connected":2}]}"#,
        ] {
            let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
            let msg: DaemonMessage = serde_json::from_str(json).expect("a device message decodes");
            assert_eq!(
                serde_json::to_value(&msg).expect("serializes"),
                value,
                "{json} round-trips"
            );
        }
    }

    #[test]
    fn an_unknown_push_kind_decodes_as_unknown() {
        let json = r#"{"type":"register_push","registration":{"kind":"carrier_pigeon","token":"x"},"needs_you":true,"finished":false,"request_id":"r"}"#;
        let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
        let InboundClientMessage::Known(ClientMessage::RegisterPush {
            registration,
            needs_you,
            finished,
            hold_at_desk,
            finished_grace_secs: _,
            request_id,
        }) = decoded
        else {
            panic!("{json} decodes as RegisterPush");
        };
        assert_eq!(registration, PushRegistration::Unknown);
        assert!(needs_you);
        assert!(!finished);
        assert!(hold_at_desk, "a registration without the switch is held");
        assert_eq!(request_id, "r");
    }

    #[test]
    fn push_status_omits_a_missing_endpoint() {
        let msg = DaemonMessage::PushStatus {
            vapid_public_key: "BKey".to_owned(),
            endpoint: None,
            device_token: None,
            needs_you: true,
            finished: true,
            hold_at_desk: true,
            finished_grace_secs: None,
            request_id: Some("r1".to_owned()),
        };
        let value = serde_json::to_value(&msg).expect("serializes");
        assert_eq!(value["type"], "push_status");
        assert!(value.get("endpoint").is_none(), "{value}");
        let back: DaemonMessage = serde_json::from_value(value.clone()).expect("decodes");
        assert_eq!(serde_json::to_value(&back).expect("serializes"), value);
    }

    #[test]
    fn report_presence_round_trips() {
        let msg = ClientMessage::ReportPresence { active: true };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"report_presence""#), "{json}");
        assert!(json.contains(r#""active":true"#), "{json}");
        let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
        let InboundClientMessage::Known(back) = decoded else {
            panic!("{json} decodes as a known message");
        };
        assert_eq!(
            serde_json::to_value(&back).expect("serializes"),
            serde_json::to_value(&msg).expect("serializes"),
        );
        assert_eq!(FEATURE_CLIENT_PRESENCE, "client_presence");
    }

    #[test]
    fn register_push_without_hold_at_desk_reads_true() {
        let json = r#"{"type":"register_push","registration":{"kind":"apns","token":"a1b2c3d4e5f6","environment":"production","p256dh":"BPubKey","auth":"authsecret"},"needs_you":true,"finished":false,"request_id":"r1"}"#;
        let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
        let InboundClientMessage::Known(ClientMessage::RegisterPush { hold_at_desk, .. }) = decoded
        else {
            panic!("{json} decodes as RegisterPush");
        };
        assert!(hold_at_desk, "a phone that sends no switch is held");
    }

    #[test]
    fn register_push_without_finished_grace_reads_none() {
        let json = r#"{"type":"register_push","registration":{"kind":"apns","token":"a1b2c3d4e5f6","environment":"production","p256dh":"BPubKey","auth":"authsecret"},"needs_you":true,"finished":true,"request_id":"r1"}"#;
        let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
        let InboundClientMessage::Known(ClientMessage::RegisterPush {
            finished_grace_secs,
            ..
        }) = decoded
        else {
            panic!("{json} decodes as RegisterPush");
        };
        assert_eq!(
            finished_grace_secs, None,
            "a phone that sends no grace takes the daemon's default"
        );
    }

    #[test]
    fn register_push_round_trips_finished_grace() {
        let msg = ClientMessage::RegisterPush {
            registration: PushRegistration::Apns {
                token: Secret("a1b2c3d4e5f6".to_owned()),
                environment: ApnsEnvironment::Production,
                p256dh: "BPubKey".to_owned(),
                auth: Secret("authsecret".to_owned()),
            },
            needs_you: true,
            finished: true,
            hold_at_desk: true,
            finished_grace_secs: Some(20),
            request_id: "r1".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""finished_grace_secs":20"#), "{json}");
        let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
        let InboundClientMessage::Known(back) = decoded else {
            panic!("{json} decodes as a known message");
        };
        assert_eq!(
            serde_json::to_value(&back).expect("serializes"),
            serde_json::to_value(&msg).expect("serializes"),
        );

        let status = |finished_grace_secs| DaemonMessage::PushStatus {
            vapid_public_key: "BKey".to_owned(),
            endpoint: None,
            device_token: None,
            needs_you: true,
            finished: true,
            hold_at_desk: true,
            finished_grace_secs,
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_string(&status(Some(20))).expect("serializes");
        assert!(json.contains(r#""finished_grace_secs":20"#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(
                back,
                DaemonMessage::PushStatus {
                    finished_grace_secs: Some(20),
                    ..
                }
            ),
            "{back:?}"
        );
        let json = serde_json::to_string(&status(None)).expect("serializes");
        assert!(!json.contains("finished_grace_secs"), "{json}");
    }

    #[test]
    fn push_status_round_trips_hold_at_desk() {
        let msg = DaemonMessage::PushStatus {
            vapid_public_key: "BKey".to_owned(),
            endpoint: None,
            device_token: None,
            needs_you: true,
            finished: false,
            hold_at_desk: false,
            finished_grace_secs: None,
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""hold_at_desk":false"#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert_eq!(
            serde_json::to_value(&back).expect("serializes"),
            serde_json::to_value(&msg).expect("serializes"),
        );
        let without: DaemonMessage = serde_json::from_str(
            r#"{"type":"push_status","vapid_public_key":"BKey","needs_you":true,"finished":false}"#,
        )
        .expect("a status without the switch decodes");
        assert!(
            matches!(
                without,
                DaemonMessage::PushStatus {
                    hold_at_desk: true,
                    ..
                }
            ),
            "{without:?}"
        );
    }

    #[test]
    fn apns_push_registration_round_trips() {
        let msg = ClientMessage::RegisterPush {
            registration: PushRegistration::Apns {
                token: Secret("a1b2c3d4e5f6".to_owned()),
                environment: ApnsEnvironment::Sandbox,
                p256dh: "BPubKey".to_owned(),
                auth: Secret("authsecret".to_owned()),
            },
            needs_you: true,
            finished: false,
            hold_at_desk: true,
            finished_grace_secs: None,
            request_id: "r1".to_owned(),
        };
        let wire: serde_json::Value = serde_json::to_value(&msg).expect("serializes");
        assert_eq!(wire["registration"]["kind"], "apns");
        assert_eq!(wire["registration"]["environment"], "sandbox");
        assert_eq!(wire["registration"]["token"], "a1b2c3d4e5f6");
        assert_eq!(wire["registration"]["auth"], "authsecret");
        let json = serde_json::to_string(&msg).expect("serializes");
        let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
        let InboundClientMessage::Known(back) = decoded else {
            panic!("{json} decodes as a known message");
        };
        assert_eq!(
            serde_json::to_value(&back).expect("serializes"),
            serde_json::to_value(&msg).expect("serializes"),
        );
        let printed = format!("{msg:?}");
        assert!(!printed.contains("a1b2c3d4e5f6"), "{printed}");
        assert!(!printed.contains("authsecret"), "{printed}");
    }

    #[test]
    fn fcm_push_registration_round_trips() {
        let msg = ClientMessage::RegisterPush {
            registration: PushRegistration::Fcm {
                token: Secret("fcmtok123".to_owned()),
                p256dh: "BPubKey".to_owned(),
                auth: Secret("authsecret".to_owned()),
            },
            needs_you: true,
            finished: false,
            hold_at_desk: true,
            finished_grace_secs: None,
            request_id: "r1".to_owned(),
        };
        let wire: serde_json::Value = serde_json::to_value(&msg).expect("serializes");
        assert_eq!(wire["registration"]["kind"], "fcm");
        assert_eq!(wire["registration"]["token"], "fcmtok123");
        assert_eq!(wire["registration"]["auth"], "authsecret");
        let json = serde_json::to_string(&msg).expect("serializes");
        let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
        let InboundClientMessage::Known(back) = decoded else {
            panic!("{json} decodes as a known message");
        };
        assert_eq!(
            serde_json::to_value(&back).expect("serializes"),
            serde_json::to_value(&msg).expect("serializes"),
        );
        let printed = format!("{msg:?}");
        assert!(!printed.contains("fcmtok123"), "{printed}");
        assert!(!printed.contains("authsecret"), "{printed}");
    }

    #[test]
    fn an_unknown_apns_environment_decodes_as_unknown_push() {
        let json = r#"{"type":"register_push","registration":{"kind":"apns","token":"a1b2c3d4e5f6","environment":"staging","p256dh":"BPubKey","auth":"authsecret"},"needs_you":true,"finished":false,"request_id":"r"}"#;
        let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
        let InboundClientMessage::Known(ClientMessage::RegisterPush {
            registration: PushRegistration::Apns { environment, .. },
            ..
        }) = decoded
        else {
            panic!("{json} decodes as an apns registration");
        };
        assert_eq!(environment, ApnsEnvironment::Unknown);
    }

    #[test]
    fn push_notice_round_trips() {
        let notice = PushNotice {
            v: PUSH_NOTICE_VERSION,
            kind: PushNoticeKind::NeedsYou,
            title: "rustling-tulip".to_owned(),
            body: "fix the push wire".to_owned(),
            session_id: "s1".to_owned(),
            host: Some("host.tailnet.ts.net".to_owned()),
            badge: 3,
            waited_since: None,
            waiting: None,
            as_of: None,
        };
        let json = serde_json::to_string(&notice).expect("serializes");
        assert!(json.contains(r#""kind":"needs_you""#), "{json}");
        let back: PushNotice = serde_json::from_str(&json).expect("decodes");
        assert_eq!(back, notice);
        let value = serde_json::to_value(&notice).expect("serializes");
        assert_eq!(value["host"], "host.tailnet.ts.net");
        let no_host = PushNotice {
            host: None,
            ..notice.clone()
        };
        let value = serde_json::to_value(&no_host).expect("serializes");
        assert!(value.get("host").is_none(), "{value}");
        let back: PushNotice = serde_json::from_value(value).expect("decodes");
        assert_eq!(back, no_host);
    }

    #[test]
    fn a_cleared_push_notice_round_trips() {
        let notice = PushNotice {
            v: PUSH_NOTICE_VERSION,
            kind: PushNoticeKind::Cleared,
            title: String::new(),
            body: String::new(),
            session_id: "s1".to_owned(),
            host: Some("host.tailnet.ts.net".to_owned()),
            badge: 2,
            waited_since: None,
            waiting: None,
            as_of: None,
        };
        let json = serde_json::to_string(&notice).expect("serializes");
        assert!(json.contains(r#""kind":"cleared""#), "{json}");
        let back: PushNotice = serde_json::from_str(&json).expect("decodes");
        assert_eq!(back, notice);
    }

    #[test]
    fn push_notice_waited_since_round_trips_on_needs_you_and_cleared() {
        let since: DateTime<Utc> = "2026-11-14T12:00:00Z".parse().expect("a timestamp");
        for kind in [PushNoticeKind::NeedsYou, PushNoticeKind::Cleared] {
            let without = PushNotice {
                v: PUSH_NOTICE_VERSION,
                kind,
                title: String::new(),
                body: String::new(),
                session_id: "s1".to_owned(),
                host: None,
                badge: 1,
                waited_since: None,
                waiting: None,
                as_of: None,
            };
            let value = serde_json::to_value(&without).expect("serializes");
            assert!(value.get("waited_since").is_none(), "{value}");
            let back: PushNotice = serde_json::from_value(value).expect("decodes");
            assert_eq!(back, without);

            let with = PushNotice {
                waited_since: Some(since),
                ..without
            };
            let value = serde_json::to_value(&with).expect("serializes");
            assert_eq!(value["waited_since"], "2026-11-14T12:00:00Z");
            let back: PushNotice = serde_json::from_value(value).expect("decodes");
            assert_eq!(back, with);
        }
    }

    #[test]
    fn push_notice_waiting_and_as_of_round_trip_with_and_without() {
        let as_of: DateTime<Utc> = "2026-11-14T12:07:00.123456789Z"
            .parse()
            .expect("a timestamp");
        let without = PushNotice {
            v: PUSH_NOTICE_VERSION,
            kind: PushNoticeKind::Cleared,
            title: String::new(),
            body: String::new(),
            session_id: "s1".to_owned(),
            host: Some("host.tailnet.ts.net".to_owned()),
            badge: 1,
            waited_since: None,
            waiting: None,
            as_of: None,
        };
        let value = serde_json::to_value(&without).expect("serializes");
        assert!(value.get("waiting").is_none(), "{value}");
        assert!(value.get("as_of").is_none(), "{value}");
        let back: PushNotice = serde_json::from_value(value).expect("decodes");
        assert_eq!(back, without);

        let with = PushNotice {
            waiting: Some(vec!["s2".to_owned(), "s3".to_owned()]),
            as_of: Some(as_of),
            ..without
        };
        let value = serde_json::to_value(&with).expect("serializes");
        assert_eq!(value["waiting"], serde_json::json!(["s2", "s3"]));
        assert_eq!(value["as_of"], "2026-11-14T12:07:00.123456789Z");
        let back: PushNotice = serde_json::from_value(value).expect("decodes");
        assert_eq!(back, with, "as_of keeps its nanoseconds");

        let empty = PushNotice {
            waiting: Some(Vec::new()),
            ..with
        };
        let value = serde_json::to_value(&empty).expect("serializes");
        assert_eq!(
            value["waiting"],
            serde_json::json!([]),
            "an empty list is sent"
        );
        let back: PushNotice = serde_json::from_value(value).expect("decodes");
        assert_eq!(back, empty);
    }

    #[test]
    fn a_push_notice_without_waited_since_still_decodes() {
        let json = r#"{"v":1,"kind":"needs_you","title":"Needs you","body":"b","session_id":"s1","badge":1}"#;
        let notice: PushNotice = serde_json::from_str(json).expect("decodes");
        assert_eq!(notice.kind, PushNoticeKind::NeedsYou);
        assert_eq!(notice.waited_since, None);
    }

    #[test]
    fn an_unknown_push_notice_kind_decodes_as_unknown() {
        let json = r#"{"v":1,"kind":"stopped","title":"t","body":"b","session_id":"s1","badge":0}"#;
        let notice: PushNotice = serde_json::from_str(json).expect("decodes");
        assert_eq!(notice.kind, PushNoticeKind::Unknown);
        assert_eq!(notice.host, None, "a notice without a host has none");
    }

    #[test]
    fn push_status_without_device_token_decodes() {
        let without: DaemonMessage = serde_json::from_str(
            r#"{"type":"push_status","vapid_public_key":"BKey","needs_you":true,"finished":false}"#,
        )
        .expect("a status without a device token decodes");
        let DaemonMessage::PushStatus { device_token, .. } = without else {
            panic!("want PushStatus");
        };
        assert_eq!(device_token, None);
        let msg = DaemonMessage::PushStatus {
            vapid_public_key: "BKey".to_owned(),
            endpoint: None,
            device_token: Some(Secret("tok123".to_owned())),
            needs_you: true,
            finished: false,
            hold_at_desk: true,
            finished_grace_secs: None,
            request_id: None,
        };
        let value = serde_json::to_value(&msg).expect("serializes");
        assert_eq!(value["device_token"], "tok123");
        let printed = format!("{msg:?}");
        assert!(!printed.contains("tok123"), "{printed}");
    }

    #[test]
    fn device_info_connected_defaults_to_zero() {
        let info: DeviceInfo = serde_json::from_str(
            r#"{"device_id":"d1","name":"phone","login":"o@example.com","created_at":"2026-10-23T10:00:00Z","last_seen":null,"revoked":true}"#,
        )
        .expect("a device without the count decodes");
        assert_eq!(info.connected, 0);
        assert!(info.revoked);
        assert_eq!(FEATURE_DEVICE_BLOCK, "device_block");
    }

    #[test]
    fn an_unknown_device_pair_outcome_decodes_as_unknown() {
        let msg: DaemonMessage = serde_json::from_str(
            r#"{"type":"device_pair_decided","request_id":"r1","outcome":"teleported"}"#,
        )
        .expect("an outcome a newer daemon invented still decodes");
        assert!(
            matches!(
                msg,
                DaemonMessage::DevicePairDecided {
                    outcome: DevicePairOutcome::Unknown,
                    ..
                }
            ),
            "{msg:?}"
        );
    }

    #[test]
    fn secret_debug_does_not_print_the_value() {
        let redeem = ClientMessage::DevicePairRedeem {
            request_id: "r1".to_owned(),
            code: Secret("246810".to_owned()),
        };
        let printed = format!("{redeem:?}");
        assert!(
            !printed.contains("246810"),
            "the code does not print: {printed}"
        );
        assert!(printed.contains("<redacted>"), "{printed}");

        let token = DaemonMessage::DeviceToken {
            device_id: "d1".to_owned(),
            token: Secret("tok-abcdef".to_owned()),
        };
        let printed = format!("{token:?}");
        assert!(
            !printed.contains("tok-abcdef"),
            "the token does not print: {printed}"
        );
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    #[test]
    fn secret_serializes_as_a_bare_string() {
        let json = r#"{"type":"device_pair_redeem","request_id":"r","code":"123456"}"#;
        let decoded: ClientMessage =
            serde_json::from_str(json).expect("a bare code string decodes");
        let ClientMessage::DevicePairRedeem { request_id, code } = decoded else {
            panic!("{json} decodes as a redeem");
        };
        assert_eq!(request_id, "r");
        assert_eq!(code.0, "123456", "the code survives the wire unchanged");
        assert_eq!(
            serde_json::to_string(&ClientMessage::DevicePairRedeem { request_id, code })
                .expect("serializes"),
            json,
            "and re-encodes as the same bare string"
        );
    }

    #[test]
    fn a_workspace_entry_defaults_to_not_watching_its_file() {
        let entry: WorkspaceEntry =
            serde_json::from_str(r#"{"id":"w1","name":"ws","member_repo_ids":[]}"#)
                .expect("an entry without the field decodes");
        assert!(
            !entry.watch_vscode_workspace,
            "a workspace written before watching existed is not watched"
        );
        let json = serde_json::to_string(&entry).expect("serializes");
        let back: WorkspaceEntry = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, entry);

        let watched = WorkspaceEntry {
            watch_vscode_workspace: true,
            ..entry
        };
        let json = serde_json::to_string(&watched).expect("serializes");
        let back: WorkspaceEntry = serde_json::from_str(&json).expect("round-trips");
        assert!(back.watch_vscode_workspace, "the flag survives the wire");
    }

    #[test]
    fn appearance_normalizes_colours_and_drops_blanks() {
        let normalized = AppearanceOverrides {
            accent_color: Some(" #ABCDEF ".to_owned()),
            terminal_background_color: Some(String::new()),
            terminal_frame_color: Some("#0a0B0c".to_owned()),
            terminal_font_family: Some("   ".to_owned()),
            terminal_font_size: Some(8),
            terminal_font_bold: Some(true),
            terminal_font_weight: Some(600),
            terminal_frame_width: None,
        }
        .normalized()
        .expect("valid");
        assert_eq!(
            normalized,
            AppearanceOverrides {
                accent_color: Some("#abcdef".to_owned()),
                terminal_frame_color: Some("#0a0b0c".to_owned()),
                terminal_font_size: Some(8),
                terminal_font_bold: Some(true),
                terminal_font_weight: Some(600),
                ..AppearanceOverrides::default()
            },
            "blank colours and families are unset"
        );
        let family = AppearanceOverrides {
            terminal_font_family: Some("  Fira Code ".to_owned()),
            terminal_font_size: Some(32),
            ..AppearanceOverrides::default()
        }
        .normalized()
        .expect("valid");
        assert_eq!(family.terminal_font_family.as_deref(), Some("Fira Code"));
        assert_eq!(family.terminal_font_size, Some(32));
    }

    #[test]
    fn appearance_weight_round_trips_and_an_unoffered_weight_is_unset() {
        let medium = AppearanceOverrides {
            terminal_font_weight: Some(500),
            ..AppearanceOverrides::default()
        };
        let json = serde_json::to_string(&medium).expect("serializes");
        let back: AppearanceOverrides = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, medium);
        assert_eq!(back.normalized().expect("valid"), medium);

        let older: AppearanceOverrides =
            serde_json::from_str(r#"{"terminal_font_bold": true}"#).expect("decodes");
        assert_eq!(
            older.terminal_font_weight, None,
            "a missing weight is unset"
        );
        assert_eq!(older.terminal_font_bold, Some(true));

        for weight in [0, 300, 450, 800, 900] {
            let odd = AppearanceOverrides {
                terminal_font_weight: Some(weight),
                ..AppearanceOverrides::default()
            };
            assert_eq!(
                odd.normalized().expect("valid").terminal_font_weight,
                None,
                "weight {weight}"
            );
        }
        for weight in TERMINAL_FONT_WEIGHTS {
            let offered = AppearanceOverrides {
                terminal_font_weight: Some(weight),
                ..AppearanceOverrides::default()
            };
            assert_eq!(
                offered.normalized().expect("valid").terminal_font_weight,
                Some(weight)
            );
        }
    }

    #[test]
    fn appearance_refuses_bad_hex_and_sizes_out_of_range() {
        for bad in ["blue", "#abc", "abcdef", "#abcdeg", "#abcdef0", "#+bcdef"] {
            let error = AppearanceOverrides {
                accent_color: Some(bad.to_owned()),
                ..AppearanceOverrides::default()
            }
            .normalized();
            assert_eq!(
                error,
                Err(AppearanceError::Color {
                    field: "accent color",
                    value: bad.to_owned(),
                }),
                "{bad:?} is not #RRGGBB"
            );
        }
        let frame = AppearanceOverrides {
            terminal_frame_color: Some("#12".to_owned()),
            ..AppearanceOverrides::default()
        }
        .normalized()
        .expect_err("not #RRGGBB");
        assert_eq!(
            frame.to_string(),
            "terminal frame color must use #RRGGBB format"
        );
        for size in [7, 33] {
            let error = AppearanceOverrides {
                terminal_font_size: Some(size),
                ..AppearanceOverrides::default()
            }
            .normalized()
            .expect_err("out of range");
            assert_eq!(error, AppearanceError::FontSize(size));
            assert_eq!(
                error.to_string(),
                "terminal font size must be between 8 and 32"
            );
        }
    }

    #[test]
    fn normalized_keeps_a_frame_width_of_zero_or_six() {
        for width in [0, 6] {
            let own = AppearanceOverrides {
                terminal_frame_width: Some(width),
                ..AppearanceOverrides::default()
            };
            assert_eq!(own.normalized().expect("in range"), own, "width {width}");
        }
    }

    #[test]
    fn normalized_refuses_a_frame_width_past_six() {
        let error = AppearanceOverrides {
            terminal_frame_width: Some(7),
            ..AppearanceOverrides::default()
        }
        .normalized();
        assert_eq!(error, Err(AppearanceError::FrameWidth(7)));
        assert_eq!(
            AppearanceError::FrameWidth(7).to_string(),
            "terminal frame width must be between 0 and 6"
        );
    }

    #[test]
    fn appearance_without_a_frame_width_decodes_unset() {
        let older: AppearanceOverrides =
            serde_json::from_str(r##"{"accent_color": "#123456"}"##).expect("decodes");
        assert_eq!(older.terminal_frame_width, None);
        assert_eq!(older.accent_color.as_deref(), Some("#123456"));
    }

    #[test]
    fn appearance_reports_a_bad_colour_before_a_bad_size() {
        let error = AppearanceOverrides {
            accent_color: Some("blue".to_owned()),
            terminal_font_size: Some(40),
            ..AppearanceOverrides::default()
        }
        .normalized()
        .expect_err("both fields are invalid");
        assert_eq!(error.to_string(), "accent color must use #RRGGBB format");
    }

    #[test]
    fn set_session_appearance_request_id_is_optional_and_round_trips() {
        let decoded: ClientMessage = serde_json::from_str(
            r#"{"type":"set_session_appearance","session_id":"s1","appearance":{}}"#,
        )
        .expect("a message without request_id decodes");
        assert!(matches!(
            decoded,
            ClientMessage::SetSessionAppearance {
                request_id: None,
                ..
            }
        ));
        let msg = ClientMessage::SetSessionAppearance {
            session_id: "s1".to_owned(),
            appearance: AppearanceOverrides::default(),
            request_id: Some("req-7".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""request_id":"req-7""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(
            back,
            ClientMessage::SetSessionAppearance { request_id: Some(id), .. } if id == "req-7"
        ));
    }

    /// The tab-layout requests, each carrying `request_id`.
    fn tab_layout_requests(request_id: Option<&str>) -> [ClientMessage; 12] {
        let request_id = request_id.map(str::to_owned);
        [
            ClientMessage::SplitPane {
                tab_id: "t1".to_owned(),
                pane_id: "p1".to_owned(),
                direction: SplitDirection::Vertical,
                place: SplitPlace::Second,
                touch: false,
                new_session_id: None,
                host: None,
                follow: None,
                request_id: request_id.clone(),
            },
            ClientMessage::CreateTab {
                name: None,
                initial_session_id: Some("s1".to_owned()),
                host: None,
                follow: None,
                request_id: request_id.clone(),
            },
            ClientMessage::ForgetHostSessions {
                host: "ssh:devbox".to_owned(),
                session_ids: vec!["s1".to_owned()],
                all: false,
                request_id: request_id.clone(),
            },
            ClientMessage::RebindHostSessions {
                host: "ssh:devbox".to_owned(),
                rebinds: vec![HostRebind {
                    old_id: "s1".to_owned(),
                    new_id: "s2".to_owned(),
                }],
                request_id: request_id.clone(),
            },
            ClientMessage::RehostPanes {
                from: "ssh:devbox".to_owned(),
                to: Some("tailnet:laptop".to_owned()),
                session_ids: vec!["s1".to_owned()],
                request_id: request_id.clone(),
            },
            ClientMessage::UnbindHostPanes {
                host: Some("ssh:devbox".to_owned()),
                request_id: request_id.clone(),
            },
            ClientMessage::BindHostSessions {
                host: Some("ssh:devbox".to_owned()),
                session_ids: vec!["s1".to_owned()],
                arrangement: HostArrangement::Auto {
                    layout: RearrangeLayout::Grid {
                        cols: 0,
                        aspect: None,
                    },
                    max_per_tab: Some(4),
                },
                request_id: request_id.clone(),
            },
            ClientMessage::MergeTabs {
                tab_ids: vec!["t1".to_owned(), "t2".to_owned()],
                name: None,
                layout: MergeLayout::TileVertical,
                request_id: request_id.clone(),
            },
            ClientMessage::MovePane {
                src_tab_id: "t1".to_owned(),
                src_pane_id: "p1".to_owned(),
                dst_tab_id: "t2".to_owned(),
                dst_pane_id: "p2".to_owned(),
                edge: PaneDropEdge::Replace,
                touch: false,
                request_id: request_id.clone(),
            },
            ClientMessage::SwapPanes {
                src_tab_id: "t1".to_owned(),
                src_pane_id: "p1".to_owned(),
                dst_tab_id: "t2".to_owned(),
                dst_pane_id: "p2".to_owned(),
                request_id: request_id.clone(),
            },
            ClientMessage::ReorderTabs {
                ordered_ids: vec!["t2".to_owned(), "t1".to_owned()],
                request_id: request_id.clone(),
            },
            ClientMessage::ExtractToNewTab {
                source_tab_id: "t1".to_owned(),
                pane_ids: vec!["p1".to_owned()],
                name: None,
                layout: None,
                request_id,
            },
        ]
    }

    fn tab_layout_request_id(msg: &ClientMessage) -> Option<&str> {
        match msg {
            ClientMessage::SplitPane { request_id, .. }
            | ClientMessage::CreateTab { request_id, .. }
            | ClientMessage::MergeTabs { request_id, .. }
            | ClientMessage::MovePane { request_id, .. }
            | ClientMessage::SwapPanes { request_id, .. }
            | ClientMessage::ReorderTabs { request_id, .. }
            | ClientMessage::ExtractToNewTab { request_id, .. }
            | ClientMessage::ForgetHostSessions { request_id, .. }
            | ClientMessage::RebindHostSessions { request_id, .. }
            | ClientMessage::RehostPanes { request_id, .. }
            | ClientMessage::UnbindHostPanes { request_id, .. }
            | ClientMessage::BindHostSessions { request_id, .. } => request_id.as_deref(),
            other => panic!("not a tab-layout request: {other:?}"),
        }
    }

    #[test]
    fn tab_layout_request_id_is_optional_and_round_trips() {
        for msg in tab_layout_requests(None) {
            let json = serde_json::to_string(&msg).expect("serializes");
            assert!(!json.contains("request_id"), "None is omitted: {json}");
            let back: ClientMessage =
                serde_json::from_str(&json).expect("a request without request_id decodes");
            assert_eq!(tab_layout_request_id(&back), None, "{json}");
        }
        for msg in tab_layout_requests(Some("req-9")) {
            let json = serde_json::to_string(&msg).expect("serializes");
            assert!(json.contains(r#""request_id":"req-9""#), "{json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            assert_eq!(tab_layout_request_id(&back), Some("req-9"), "{json}");
        }
        let old: ClientMessage =
            serde_json::from_str(r#"{"type":"create_tab","name":null,"initial_session_id":null}"#)
                .expect("an older client's create_tab decodes");
        assert_eq!(tab_layout_request_id(&old), None);
    }

    #[test]
    fn move_pane_touch_flag_is_optional_and_defaults_false() {
        let decoded: ClientMessage = serde_json::from_str(
            r#"{"type":"move_pane","src_tab_id":"t1","src_pane_id":"p1","dst_tab_id":"t2","dst_pane_id":"p2","edge":"right"}"#,
        )
        .expect("a move without touch decodes");
        assert!(matches!(
            decoded,
            ClientMessage::MovePane { touch: false, .. }
        ));

        let mut msg = ClientMessage::MovePane {
            src_tab_id: "t1".to_owned(),
            src_pane_id: "p1".to_owned(),
            dst_tab_id: "t2".to_owned(),
            dst_pane_id: "p2".to_owned(),
            edge: PaneDropEdge::Right,
            touch: true,
            request_id: None,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""touch":true"#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(back, ClientMessage::MovePane { touch: true, .. }));

        let ClientMessage::MovePane { touch, .. } = &mut msg else {
            panic!("built a move_pane");
        };
        *touch = false;
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(!json.contains("touch"), "false is omitted: {json}");
    }

    #[test]
    fn grid_node_pane_host_defaults_to_none_and_round_trips() {
        let node: GridNode =
            serde_json::from_str(r#"{"kind":"pane","pane_id":"p1","session_id":"s1"}"#)
                .expect("a pane without host decodes");
        assert!(
            matches!(&node, GridNode::Pane { host: None, .. }),
            "{node:?}"
        );
        let json = serde_json::to_string(&node).expect("serializes");
        assert!(!json.contains("host"), "None is omitted: {json}");

        let foreign = GridNode::Pane {
            pane_id: "p2".to_owned(),
            session_id: Some("s2".to_owned()),
            host: Some("ssh:devbox".to_owned()),
            follow: None,
        };
        let json = serde_json::to_string(&foreign).expect("serializes");
        assert!(json.contains(r#""host":"ssh:devbox""#), "{json}");
        let back: GridNode = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, foreign);
    }

    #[test]
    fn pane_follow_round_trips_and_absent_follow_is_omitted() {
        let following = GridNode::Pane {
            pane_id: "p1".to_owned(),
            session_id: None,
            host: None,
            follow: Some(PaneFollow::DispatchRun {
                run_id: "run-1".to_owned(),
            }),
        };
        let json = serde_json::to_string(&following).expect("serializes");
        assert!(
            json.contains(r#""follow":{"kind":"dispatch_run","run_id":"run-1"}"#),
            "{json}"
        );
        let back: GridNode = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, following);

        let plain = GridNode::Pane {
            pane_id: "p2".to_owned(),
            session_id: Some("s2".to_owned()),
            host: None,
            follow: None,
        };
        let json = serde_json::to_string(&plain).expect("serializes");
        assert!(!json.contains("follow"), "None is omitted: {json}");
    }

    #[test]
    fn unknown_pane_follow_kind_decodes_as_unknown() {
        let node: GridNode = serde_json::from_str(
            r#"{"kind":"pane","pane_id":"p1","follow":{"kind":"hologram","id":"x"}}"#,
        )
        .expect("a pane with an unknown follow kind still decodes");
        let GridNode::Pane {
            pane_id, follow, ..
        } = node
        else {
            panic!("a pane decodes as a pane");
        };
        assert_eq!(pane_id, "p1");
        assert_eq!(follow, Some(PaneFollow::Unknown));
        assert_eq!(
            serde_json::to_string(&PaneFollow::Unknown).expect("an unknown follow serializes"),
            r#"{"kind":"unknown"}"#,
            "an unknown follow is written back by its kind alone, losing a newer follow's fields"
        );
    }

    #[test]
    fn run_subagent_pane_follow_round_trips() {
        let follow = PaneFollow::RunSubagent {
            run_id: "r1".to_owned(),
            agent_id: "a1".to_owned(),
        };
        let json = serde_json::to_string(&follow).expect("serializes");
        assert_eq!(
            json,
            r#"{"kind":"run_subagent","run_id":"r1","agent_id":"a1"}"#
        );
        let back: PaneFollow = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, follow);
    }

    #[test]
    fn pane_follow_subagent_round_trips() {
        let follow = PaneFollow::Subagent {
            session_id: "s1".to_owned(),
            agent_id: "a1b2".to_owned(),
        };
        let json = serde_json::to_string(&follow).expect("serializes");
        assert_eq!(
            json,
            r#"{"kind":"subagent","session_id":"s1","agent_id":"a1b2"}"#
        );
        let back: PaneFollow = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, follow);
    }

    #[test]
    fn create_tab_split_and_replace_default_follow_to_none() {
        let messages = [
            r#"{"type":"create_tab","name":null,"initial_session_id":"s1"}"#,
            r#"{"type":"split_pane","tab_id":"t","pane_id":"p","direction":"horizontal","place":"second","new_session_id":null}"#,
            r#"{"type":"replace_pane_session","tab_id":"t","pane_id":"p","session_id":"s1"}"#,
        ];
        for json in messages {
            let msg: ClientMessage = serde_json::from_str(json).expect(json);
            let follow = match msg {
                ClientMessage::CreateTab { follow, .. }
                | ClientMessage::SplitPane { follow, .. }
                | ClientMessage::ReplacePaneSession { follow, .. } => follow,
                other => panic!("unexpected message {other:?}"),
            };
            assert_eq!(follow, None, "{json}");
        }
    }

    /// `CreateTab`, `SplitPane` and `ReplacePaneSession`, each naming `host`.
    fn host_tab_requests(host: Option<&str>) -> [ClientMessage; 3] {
        let host = host.map(str::to_owned);
        [
            ClientMessage::CreateTab {
                name: None,
                initial_session_id: Some("s1".to_owned()),
                host: host.clone(),
                request_id: None,
                follow: None,
            },
            ClientMessage::SplitPane {
                tab_id: "t1".to_owned(),
                pane_id: "p1".to_owned(),
                direction: SplitDirection::Vertical,
                place: SplitPlace::Second,
                touch: false,
                new_session_id: Some("s2".to_owned()),
                host: host.clone(),
                request_id: None,
                follow: None,
            },
            ClientMessage::ReplacePaneSession {
                tab_id: "t1".to_owned(),
                pane_id: "p1".to_owned(),
                session_id: Some("s3".to_owned()),
                host,
                follow: None,
            },
        ]
    }

    fn tab_request_host(msg: &ClientMessage) -> Option<&str> {
        match msg {
            ClientMessage::CreateTab { host, .. }
            | ClientMessage::SplitPane { host, .. }
            | ClientMessage::ReplacePaneSession { host, .. } => host.as_deref(),
            other => panic!("not a host-carrying tab request: {other:?}"),
        }
    }

    #[test]
    fn create_tab_split_and_replace_carry_an_optional_host() {
        for msg in host_tab_requests(None) {
            let json = serde_json::to_string(&msg).expect("serializes");
            assert!(!json.contains("host"), "None is omitted: {json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("decodes without host");
            assert_eq!(tab_request_host(&back), None, "{json}");
        }
        for msg in host_tab_requests(Some("tailnet:laptop")) {
            let json = serde_json::to_string(&msg).expect("serializes");
            assert!(json.contains(r#""host":"tailnet:laptop""#), "{json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            assert_eq!(tab_request_host(&back), Some("tailnet:laptop"), "{json}");
        }
    }

    #[test]
    fn diff_tab_host_round_trips() {
        let local: TabContent =
            serde_json::from_str(r#"{"kind":"diff","repo_id":"r1","path":"a.rs","against":null}"#)
                .expect("a diff tab without host decodes");
        assert!(
            matches!(&local, TabContent::Diff { host: None, .. }),
            "{local:?}"
        );
        let json = serde_json::to_string(&local).expect("serializes");
        assert!(!json.contains("host"), "None is omitted: {json}");

        let foreign = TabContent::Diff {
            repo_id: "r1".to_owned(),
            path: "a.rs".to_owned(),
            against: None,
            worktree_path: None,
            host: Some("ssh:devbox".to_owned()),
        };
        let json = serde_json::to_string(&foreign).expect("serializes");
        assert!(json.contains(r#""host":"ssh:devbox""#), "{json}");
        let back: TabContent = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, foreign);

        let open = ClientMessage::OpenDiffTab {
            id: "req-1".to_owned(),
            repo_id: "r1".to_owned(),
            path: "a.rs".to_owned(),
            against: None,
            worktree_path: None,
            host: Some("ssh:devbox".to_owned()),
        };
        let json = serde_json::to_string(&open).expect("serializes");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(&back, ClientMessage::OpenDiffTab { host: Some(h), .. } if h == "ssh:devbox"),
            "{json}"
        );
        let old: ClientMessage = serde_json::from_str(
            r#"{"type":"open_diff_tab","id":"req-2","repo_id":"r1","path":"a.rs","against":null}"#,
        )
        .expect("an open_diff_tab without host decodes");
        assert!(matches!(old, ClientMessage::OpenDiffTab { host: None, .. }));
    }

    #[test]
    fn forget_host_sessions_round_trips_and_all_defaults_false() {
        let decoded: ClientMessage = serde_json::from_str(
            r#"{"type":"forget_host_sessions","host":"ssh:devbox","session_ids":["s1","s2"]}"#,
        )
        .expect("a forget without all or request_id decodes");
        assert!(
            matches!(
                &decoded,
                ClientMessage::ForgetHostSessions { host, session_ids, all: false, request_id: None }
                    if host == "ssh:devbox" && session_ids == &["s1", "s2"]
            ),
            "{decoded:?}"
        );

        let msg = ClientMessage::ForgetHostSessions {
            host: "tailnet:laptop".to_owned(),
            session_ids: Vec::new(),
            all: true,
            request_id: Some("req-4".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"forget_host_sessions""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::ForgetHostSessions { host, session_ids, all: true, request_id: Some(id) }
                    if host == "tailnet:laptop" && session_ids.is_empty() && id == "req-4"
            ),
            "{json}"
        );
    }

    #[test]
    fn unbind_host_panes_round_trips() {
        let msg = ClientMessage::UnbindHostPanes {
            host: None,
            request_id: None,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(json, r#"{"type":"unbind_host_panes","host":null}"#);
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                back,
                ClientMessage::UnbindHostPanes {
                    host: None,
                    request_id: None
                }
            ),
            "{json}"
        );

        let msg = ClientMessage::UnbindHostPanes {
            host: Some("ssh:devbox".to_owned()),
            request_id: Some("req-1".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                back,
                ClientMessage::UnbindHostPanes { host: Some(ref host), request_id: Some(ref id) }
                    if host == "ssh:devbox" && id == "req-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn bind_host_sessions_round_trips_both_arrangements() {
        let auto_arrangement = HostArrangement::Auto {
            layout: RearrangeLayout::Grid {
                cols: 0,
                aspect: Some(1.6),
            },
            max_per_tab: Some(4),
        };
        let msg = ClientMessage::BindHostSessions {
            host: None,
            session_ids: vec!["s1".to_owned(), "s2".to_owned()],
            arrangement: auto_arrangement.clone(),
            request_id: Some("req-2".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""arrangement":{"kind":"auto","#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        match back {
            ClientMessage::BindHostSessions {
                host,
                session_ids,
                arrangement,
                request_id,
            } => {
                assert_eq!(host, None);
                assert_eq!(session_ids, ["s1", "s2"]);
                assert_eq!(arrangement, auto_arrangement);
                assert_eq!(request_id.as_deref(), Some("req-2"));
            }
            other => panic!("decoded as another message: {other:?}"),
        }

        let follow_arrangement = HostArrangement::Follow {
            tabs: vec![sample_tab()],
        };
        let msg = ClientMessage::BindHostSessions {
            host: Some("ssh:devbox".to_owned()),
            session_ids: vec!["s1".to_owned()],
            arrangement: follow_arrangement.clone(),
            request_id: None,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(!json.contains("request_id"), "None is omitted: {json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        match back {
            ClientMessage::BindHostSessions {
                host,
                session_ids,
                arrangement,
                request_id,
            } => {
                assert_eq!(host.as_deref(), Some("ssh:devbox"));
                assert_eq!(session_ids, ["s1"]);
                assert_eq!(arrangement, follow_arrangement);
                assert_eq!(request_id, None);
            }
            other => panic!("decoded as another message: {other:?}"),
        }
    }

    #[test]
    fn an_unknown_host_arrangement_decodes_as_unknown() {
        let decoded: HostArrangement =
            serde_json::from_str(r#"{"kind":"mirror","x":1}"#).expect("decodes");
        assert_eq!(decoded, HostArrangement::Unknown);
    }

    #[test]
    fn auto_arrangement_max_per_tab_defaults_to_none() {
        let decoded: HostArrangement =
            serde_json::from_str(r#"{"kind":"auto","layout":{"kind":"balanced"}}"#)
                .expect("an auto arrangement without max_per_tab decodes");
        assert!(
            matches!(
                decoded,
                HostArrangement::Auto {
                    layout: RearrangeLayout::Balanced,
                    max_per_tab: None
                }
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn list_host_layouts_and_reply_round_trip() {
        let ask = ClientMessage::ListHostLayouts {
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_string(&ask).expect("serializes");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        match back {
            ClientMessage::ListHostLayouts { request_id } => {
                assert_eq!(request_id.as_deref(), Some("r1"));
            }
            other => panic!("decoded as another message: {other:?}"),
        }

        let reply = DaemonMessage::HostLayouts {
            host_name: Some("box".to_owned()),
            layouts: vec![HostLayout {
                client_id: "c1".to_owned(),
                name: Some("box".to_owned()),
                tabs: Vec::new(),
            }],
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_string(&reply).expect("serializes");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        match back {
            DaemonMessage::HostLayouts {
                host_name,
                layouts,
                request_id,
            } => {
                assert_eq!(host_name.as_deref(), Some("box"));
                assert_eq!(
                    layouts,
                    vec![HostLayout {
                        client_id: "c1".to_owned(),
                        name: Some("box".to_owned()),
                        tabs: Vec::new(),
                    }]
                );
                assert_eq!(request_id.as_deref(), Some("r1"));
            }
            other => panic!("decoded as another message: {other:?}"),
        }
    }

    #[test]
    fn a_host_layout_without_names_round_trips() {
        let reply = DaemonMessage::HostLayouts {
            host_name: None,
            layouts: vec![HostLayout {
                client_id: "c1".to_owned(),
                name: None,
                tabs: Vec::new(),
            }],
            request_id: None,
        };
        let json = serde_json::to_string(&reply).expect("serializes");
        assert!(json.contains(r#""host_name":null"#), "{json}");
        assert!(json.contains(r#""name":null"#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        match back {
            DaemonMessage::HostLayouts {
                host_name,
                layouts,
                request_id,
            } => {
                assert_eq!(host_name, None);
                assert_eq!(
                    layouts,
                    vec![HostLayout {
                        client_id: "c1".to_owned(),
                        name: None,
                        tabs: Vec::new(),
                    }]
                );
                assert_eq!(request_id, None);
            }
            other => panic!("decoded as another message: {other:?}"),
        }
    }

    #[test]
    fn feature_host_layouts_is_its_wire_name() {
        assert_eq!(FEATURE_HOST_LAYOUTS, "host_layouts");
    }

    #[test]
    fn upload_file_round_trips() {
        let msg = ClientMessage::UploadFile {
            request_id: "req-1".to_owned(),
            session_id: "s1".to_owned(),
            name: "shot.png".to_owned(),
            data_b64: "aGk=".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"upload_file""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::UploadFile { request_id, session_id, name, data_b64 }
                    if request_id == "req-1"
                        && session_id == "s1"
                        && name == "shot.png"
                        && data_b64 == "aGk="
            ),
            "{json}"
        );
    }

    #[test]
    fn remote_update_round_trips() {
        let msg = ClientMessage::RemoteUpdate {
            request_id: "req-1".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"remote_update""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::RemoteUpdate { request_id } if request_id == "req-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn update_connected_clients_round_trips() {
        let msg = ClientMessage::UpdateConnectedClients {
            request_id: Some("req-1".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(
            json.contains(r#""type":"update_connected_clients""#),
            "{json}"
        );
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::UpdateConnectedClients { request_id: Some(id) } if id == "req-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn connected_clients_notified_round_trips() {
        let msg = DaemonMessage::ConnectedClientsNotified {
            request_id: Some("req-1".to_owned()),
            native: 2,
            phones: 1,
            too_old: 3,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(
            json.contains(r#""type":"connected_clients_notified""#),
            "{json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::ConnectedClientsNotified {
                    request_id: Some(id),
                    native: 2,
                    phones: 1,
                    too_old: 3,
                } if id == "req-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn update_yourself_round_trips() {
        let msg = DaemonMessage::UpdateYourself {
            update_id: "client-update-1".to_owned(),
            requested_by: crate::THIS_PC_REQUESTER.to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"update_yourself""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::UpdateYourself { update_id, requested_by }
                    if update_id == "client-update-1"
                        && requested_by == crate::THIS_PC_REQUESTER
            ),
            "{json}"
        );
    }

    #[test]
    fn reload_app_round_trips() {
        let msg = DaemonMessage::ReloadApp;
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"reload_app""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(back, DaemonMessage::ReloadApp), "{json}");
    }

    #[test]
    fn remote_update_started_round_trips() {
        let msg = DaemonMessage::RemoteUpdateStarted {
            request_id: "req-1".to_owned(),
            version: "0.9.0".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"remote_update_started""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::RemoteUpdateStarted { request_id, version }
                    if request_id == "req-1" && version == "0.9.0"
            ),
            "{json}"
        );
    }

    #[test]
    fn host_update_result_round_trips() {
        let msg = DaemonMessage::HostUpdateResult {
            from: Some("0.8.0".to_owned()),
            to: "0.9.0".to_owned(),
            ok: true,
            message: "Updated to 0.9.0.".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"host_update_result""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::HostUpdateResult { from, to, ok, message }
                    if from.as_deref() == Some("0.8.0")
                        && to == "0.9.0"
                        && *ok
                        && message == "Updated to 0.9.0."
            ),
            "{json}"
        );

        let first_install =
            r#"{"type":"host_update_result","to":"0.9.0","ok":false,"message":"Failed."}"#;
        let back: DaemonMessage =
            serde_json::from_str(first_install).expect("decodes without from");
        assert!(
            matches!(
                &back,
                DaemonMessage::HostUpdateResult { from: None, to, ok: false, message }
                    if to == "0.9.0" && message == "Failed."
            ),
            "{back:?}"
        );
    }

    #[test]
    fn cancel_host_update_round_trips() {
        let msg = ClientMessage::CancelHostUpdate {
            update_id: "hu-1".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"cancel_host_update""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::CancelHostUpdate { update_id } if update_id == "hu-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn host_update_scheduled_round_trips() {
        let msg = DaemonMessage::HostUpdateScheduled {
            update_id: "hu-1".to_owned(),
            requested_by: "phone.example.ts.net".to_owned(),
            version: "0.9.0".to_owned(),
            seconds: 10,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"host_update_scheduled""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::HostUpdateScheduled { update_id, requested_by, version, seconds }
                    if update_id == "hu-1"
                        && requested_by == "phone.example.ts.net"
                        && version == "0.9.0"
                        && *seconds == 10
            ),
            "{json}"
        );
    }

    #[test]
    fn host_update_launched_round_trips() {
        let msg = DaemonMessage::HostUpdateLaunched {
            update_id: "hu-1".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"host_update_launched""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::HostUpdateLaunched { update_id } if update_id == "hu-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn host_update_canceled_round_trips() {
        let msg = DaemonMessage::HostUpdateCanceled {
            update_id: "hu-1".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"host_update_canceled""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::HostUpdateCanceled { update_id } if update_id == "hu-1"
            ),
            "{json}"
        );
    }

    #[test]
    fn file_uploaded_round_trips() {
        let msg = DaemonMessage::FileUploaded {
            request_id: "req-1".to_owned(),
            session_id: "s1".to_owned(),
            path: r"C:\work\.tmp\rt-uploads\shot.png".to_owned(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"file_uploaded""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::FileUploaded { request_id, session_id, path }
                    if request_id == "req-1"
                        && session_id == "s1"
                        && path == r"C:\work\.tmp\rt-uploads\shot.png"
            ),
            "{json}"
        );
    }

    #[test]
    fn rebind_host_sessions_round_trips() {
        let decoded: ClientMessage = serde_json::from_str(
            r#"{"type":"rebind_host_sessions","host":"ssh:devbox","rebinds":[{"old_id":"a","new_id":"b"}]}"#,
        )
        .expect("a rebind without request_id decodes");
        let rebind = HostRebind {
            old_id: "a".to_owned(),
            new_id: "b".to_owned(),
        };
        assert!(
            matches!(
                &decoded,
                ClientMessage::RebindHostSessions { host, rebinds, request_id: None }
                    if host == "ssh:devbox" && rebinds == std::slice::from_ref(&rebind)
            ),
            "{decoded:?}"
        );

        let msg = ClientMessage::RebindHostSessions {
            host: "tailnet:laptop".to_owned(),
            rebinds: vec![rebind.clone()],
            request_id: Some("req-5".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"rebind_host_sessions""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::RebindHostSessions { host, rebinds, request_id: Some(id) }
                    if host == "tailnet:laptop" && rebinds == std::slice::from_ref(&rebind) && id == "req-5"
            ),
            "{json}"
        );
    }

    #[test]
    fn rehost_panes_round_trips_with_and_without_to() {
        let decoded: ClientMessage = serde_json::from_str(
            r#"{"type":"rehost_panes","from":"ssh:devbox","to":"tailnet:laptop","session_ids":["s1","s2"]}"#,
        )
        .expect("a rehost decodes");
        assert!(
            matches!(
                &decoded,
                ClientMessage::RehostPanes { from, to: Some(to), session_ids, request_id: None }
                    if from == "ssh:devbox" && to == "tailnet:laptop" && session_ids == &["s1", "s2"]
            ),
            "{decoded:?}"
        );

        let msg = ClientMessage::RehostPanes {
            from: "ssh:devbox".to_owned(),
            to: None,
            session_ids: vec!["s1".to_owned()],
            request_id: Some("req-6".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"rehost_panes""#), "{json}");
        assert!(!json.contains(r#""to""#), "None is omitted: {json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                ClientMessage::RehostPanes { from, to: None, request_id: Some(id), .. }
                    if from == "ssh:devbox" && id == "req-6"
            ),
            "{json}"
        );
    }

    #[test]
    fn welcome_daemon_id_is_optional_and_round_trips() {
        assert_eq!(FEATURE_DAEMON_ID, "daemon_id");
        let old: DaemonMessage =
            serde_json::from_str(r#"{"type":"welcome","protocol_version":23}"#)
                .expect("a welcome without daemon_id decodes");
        assert!(
            matches!(
                old,
                DaemonMessage::Welcome {
                    daemon_id: None,
                    ..
                }
            ),
            "{old:?}"
        );

        let bare = DaemonMessage::Welcome {
            protocol_version: 23,
            supported_versions: vec![23],
            features: Vec::new(),
            daemon_id: None,
            origin: None,
            build_version: None,
        };
        let json = serde_json::to_string(&bare).expect("serializes");
        assert!(!json.contains("daemon_id"), "None is omitted: {json}");

        let welcome = DaemonMessage::Welcome {
            protocol_version: 23,
            supported_versions: vec![23],
            features: vec![FEATURE_DAEMON_ID.to_owned()],
            daemon_id: Some("3f1c0c1e-8f5b-4d5e-9c1a-2b7d9e0a4c11".to_owned()),
            origin: None,
            build_version: None,
        };
        let json = serde_json::to_string(&welcome).expect("serializes");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::Welcome { daemon_id: Some(id), .. }
                    if id == "3f1c0c1e-8f5b-4d5e-9c1a-2b7d9e0a4c11"
            ),
            "{json}"
        );
    }

    #[test]
    fn welcome_origin_round_trips() {
        for (origin, wire) in [
            (ConnectionOrigin::Local, "local"),
            (ConnectionOrigin::Remote, "remote"),
        ] {
            let welcome = DaemonMessage::Welcome {
                protocol_version: 23,
                supported_versions: vec![23],
                features: Vec::new(),
                daemon_id: None,
                origin: Some(origin),
                build_version: None,
            };
            let json = serde_json::to_string(&welcome).expect("serializes");
            assert!(
                json.contains(&format!(r#""origin":"{wire}""#)),
                "the origin is on the wire: {json}"
            );
            let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
            assert!(
                matches!(&back, DaemonMessage::Welcome { origin: Some(o), .. } if *o == origin),
                "{back:?}"
            );
        }

        let bare = DaemonMessage::Welcome {
            protocol_version: 23,
            supported_versions: vec![23],
            features: Vec::new(),
            daemon_id: None,
            origin: None,
            build_version: None,
        };
        let json = serde_json::to_string(&bare).expect("serializes");
        assert!(!json.contains("origin"), "None is omitted: {json}");
    }

    #[test]
    fn welcome_without_origin_reads_none() {
        let old: DaemonMessage =
            serde_json::from_str(r#"{"type":"welcome","protocol_version":23}"#)
                .expect("an older daemon's welcome decodes");
        assert!(
            matches!(old, DaemonMessage::Welcome { origin: None, .. }),
            "{old:?}"
        );
    }

    #[test]
    fn welcome_without_build_version_reads_none() {
        let old: DaemonMessage =
            serde_json::from_str(r#"{"type":"welcome","protocol_version":23}"#)
                .expect("an older daemon's welcome decodes");
        assert!(
            matches!(
                old,
                DaemonMessage::Welcome {
                    build_version: None,
                    ..
                }
            ),
            "{old:?}"
        );
    }

    #[test]
    fn hello_without_client_fields_reads_none() {
        let old = r#"{"type":"hello","protocol_version":23,"auth_token":"abc"}"#;
        let parsed: ClientMessage =
            serde_json::from_str(old).expect("an older client's hello decodes");
        assert!(
            matches!(
                parsed,
                ClientMessage::Hello {
                    client_version: None,
                    client_kind: None,
                    ..
                }
            ),
            "{parsed:?}"
        );
    }

    #[test]
    fn hello_without_client_features_decodes() {
        let old = r#"{"type":"hello","protocol_version":23,"auth_token":"abc"}"#;
        let parsed: ClientMessage =
            serde_json::from_str(old).expect("an older client's hello decodes");
        assert!(
            matches!(
                &parsed,
                ClientMessage::Hello { client_features, .. } if client_features.is_empty()
            ),
            "{parsed:?}"
        );
    }

    #[test]
    fn an_unknown_client_kind_reads_unknown() {
        let later = r#"{
            "type": "hello",
            "protocol_version": 23,
            "auth_token": "abc",
            "client_kind": "toaster"
        }"#;
        let parsed: ClientMessage =
            serde_json::from_str(later).expect("a kind this build does not know still decodes");
        assert!(
            matches!(
                parsed,
                ClientMessage::Hello {
                    client_kind: Some(ClientKind::Unknown),
                    ..
                }
            ),
            "{parsed:?}"
        );
    }

    #[test]
    fn build_version_is_the_workspace_version() {
        assert_eq!(BUILD_VERSION, env!("CARGO_PKG_VERSION"));
        assert_ne!(BUILD_VERSION, "", "a build never reports an empty version");
    }

    #[test]
    fn connection_origin_unknown_value_reads_unknown() {
        let later: DaemonMessage = serde_json::from_str(
            r#"{"type":"welcome","protocol_version":23,"origin":"from_the_moon"}"#,
        )
        .expect("a welcome with an origin this build does not know still decodes");
        assert!(
            matches!(
                later,
                DaemonMessage::Welcome {
                    origin: Some(ConnectionOrigin::Unknown),
                    ..
                }
            ),
            "{later:?}"
        );
    }

    #[test]
    fn list_accounts_round_trips() {
        let old: ClientMessage = serde_json::from_str(r#"{"type":"list_accounts"}"#)
            .expect("a request without an id decodes");
        assert!(
            matches!(old, ClientMessage::ListAccounts { request_id: None }),
            "{old:?}"
        );

        let bare = ClientMessage::ListAccounts { request_id: None };
        let json = serde_json::to_string(&bare).expect("serializes");
        assert_eq!(json, r#"{"type":"list_accounts"}"#, "None is omitted");

        let asked = ClientMessage::ListAccounts {
            request_id: Some("acc-1".to_owned()),
        };
        let json = serde_json::to_string(&asked).expect("serializes");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(&back, ClientMessage::ListAccounts { request_id: Some(id) } if id == "acc-1"),
            "{back:?}"
        );
    }

    #[test]
    fn account_write_messages_round_trip() {
        let cases: Vec<(ClientMessage, &str, &str)> = vec![
            (
                ClientMessage::SwitchAccount {
                    number: 2,
                    request_id: Some("r1".to_owned()),
                },
                r#"{"type":"switch_account","number":2,"request_id":"r1"}"#,
                r#"{"type":"switch_account","number":2}"#,
            ),
            (
                ClientMessage::AddCurrentLogin {
                    request_id: Some("r1".to_owned()),
                },
                r#"{"type":"add_current_login","request_id":"r1"}"#,
                r#"{"type":"add_current_login"}"#,
            ),
            (
                ClientMessage::RemoveAccount {
                    number: 3,
                    request_id: Some("r1".to_owned()),
                },
                r#"{"type":"remove_account","number":3,"request_id":"r1"}"#,
                r#"{"type":"remove_account","number":3}"#,
            ),
            (
                ClientMessage::SetAccountAlias {
                    number: 1,
                    alias: Some("work".to_owned()),
                    request_id: Some("r1".to_owned()),
                },
                r#"{"type":"set_account_alias","number":1,"alias":"work","request_id":"r1"}"#,
                r#"{"type":"set_account_alias","number":1}"#,
            ),
            (
                ClientMessage::SetAccountMaySpendCredits {
                    number: 1,
                    enabled: true,
                    request_id: Some("r1".to_owned()),
                },
                r#"{"type":"set_account_may_spend_credits","number":1,"enabled":true,"request_id":"r1"}"#,
                r#"{"type":"set_account_may_spend_credits","number":1,"enabled":false}"#,
            ),
            (
                ClientMessage::SetAccountOrder {
                    order: vec![2, 1],
                    request_id: Some("r1".to_owned()),
                },
                r#"{"type":"set_account_order","order":[2,1],"request_id":"r1"}"#,
                r#"{"type":"set_account_order","order":[2,1]}"#,
            ),
        ];
        for (msg, json, bare) in cases {
            let sent = serde_json::to_string(&msg).expect("serializes");
            assert_eq!(sent, json);
            let back: ClientMessage = serde_json::from_str(&sent).expect("round-trips");
            assert_eq!(
                serde_json::to_string(&back).expect("serializes"),
                json,
                "{back:?}"
            );

            let old: ClientMessage =
                serde_json::from_str(bare).expect("a request without an id decodes");
            let id = match &old {
                ClientMessage::SwitchAccount { request_id, .. }
                | ClientMessage::AddCurrentLogin { request_id }
                | ClientMessage::RemoveAccount { request_id, .. }
                | ClientMessage::SetAccountAlias { request_id, .. }
                | ClientMessage::SetAccountMaySpendCredits { request_id, .. }
                | ClientMessage::SetAccountOrder { request_id, .. } => request_id.clone(),
                other => panic!("not an account write: {other:?}"),
            };
            assert_eq!(id, None, "{old:?}");
            assert_eq!(
                serde_json::to_string(&old).expect("serializes"),
                bare,
                "None is omitted"
            );
        }
        let cleared: ClientMessage =
            serde_json::from_str(r#"{"type":"set_account_alias","number":1}"#)
                .expect("an alias-less request decodes");
        assert!(
            matches!(
                cleared,
                ClientMessage::SetAccountAlias {
                    number: 1,
                    alias: None,
                    ..
                }
            ),
            "{cleared:?}"
        );
    }

    #[test]
    fn error_codes_list_the_account_codes() {
        for code in [
            error_codes::ACCOUNT_BUSY,
            error_codes::ACCOUNT_DRAINING,
            error_codes::ACCOUNT_UNKNOWN,
            error_codes::ACCOUNT_REFUSED,
            error_codes::ACCOUNT_UNSUPPORTED,
            error_codes::ACCOUNT_FAILED,
        ] {
            assert!(code.starts_with("account_"), "{code}");
            assert!(error_codes::ALL.contains(&code), "{code} is not in ALL");
        }
    }

    /// An account snapshot with every field set, so a test sees each key.
    fn full_account_snapshot() -> AccountSnapshot {
        let at = DateTime::parse_from_rfc3339("2026-11-04T10:00:00Z")
            .expect("a valid timestamp")
            .with_timezone(&Utc);
        AccountSnapshot {
            number: 2,
            email: "owner@example.com".to_owned(),
            alias: Some("work".to_owned()),
            organization_name: Some("Example Org".to_owned()),
            kind: AccountKind::Oauth,
            active: true,
            disabled: false,
            status: AccountUsageStatus::Ok,
            five_hour: Some(AccountUsageWindow {
                pct: 42.5,
                resets_at: Some(at),
            }),
            seven_day: Some(AccountUsageWindow {
                pct: 12.0,
                resets_at: None,
            }),
            model_limits: vec![AccountModelLimit {
                model: "big-model".to_owned(),
                pct: 80.0,
                resets_at: Some(at),
            }],
            extra_usage: Some(AccountExtraUsage {
                enabled: true,
                user_disabled: false,
                spend_limit_reached: false,
                limit: Some(50.0),
                used: Some(7.29),
                currency: Some("USD".to_owned()),
                resets_at: Some(at),
            }),
            prepaid: Some(AccountPrepaid {
                amount_minor: 102_003,
                exponent: 2,
                currency: Some("USD".to_owned()),
                auto_reload: Some(false),
                fetched_at: Some(at),
            }),
            may_spend_credits: true,
            fetched_at: Some(at),
            error: Some("http-429".to_owned()),
        }
    }

    #[test]
    fn account_snapshot_carries_spend_prepaid_and_the_credits_opt_in() {
        let sent = full_account_snapshot();
        let json = serde_json::to_string(&sent).expect("serializes");
        assert!(json.contains(r#""may_spend_credits":true"#), "{json}");
        assert!(json.contains(r#""amount_minor":102003"#), "{json}");
        let back: AccountSnapshot = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, sent);
    }

    #[test]
    fn an_account_snapshot_without_spend_or_prepaid_decodes() {
        let old: AccountSnapshot = serde_json::from_str(
            r#"{"number":1,"email":"a@b.c","kind":"oauth","active":true,"disabled":false,"status":"ok","extra_usage":{"enabled":true,"limit":20.0}}"#,
        )
        .expect("a snapshot from before spend and prepaid decodes");
        assert_eq!(old.prepaid, None);
        assert!(!old.may_spend_credits);
        let extra = old.extra_usage.expect("the extra usage stays");
        assert!(extra.enabled);
        assert_eq!(extra.limit, Some(20.0));
        assert_eq!(extra.used, None);
        assert_eq!(extra.currency, None);
        assert_eq!(extra.resets_at, None);
    }

    fn full_auto_switch_state() -> AutoSwitchState {
        AutoSwitchState {
            enabled: true,
            threshold_pct: 90.0,
            hysteresis_pct: 5.0,
            cooldown_secs: 600,
            strategy: AutoSwitchStrategy::ConsumeFirst,
            rate_window_minutes: Some(120),
            paused_reason: Some("another engine holds the lease".to_owned()),
            warm_up_done: true,
            last_decision: Some("stay".to_owned()),
            fleet_verdict: Some(FleetVerdict {
                window: FleetWindow::FiveHour,
                members: 2,
                accounts: 3,
                remaining: 120.0,
                rate: 30.5,
                rate_window: FleetWindow::SevenDay,
                runs_dry: true,
                blocked_at: None,
                resumes_at: None,
                first_reset: None,
            }),
        }
    }

    #[test]
    fn accounts_reply_round_trips_without_auto() {
        let old: DaemonMessage = serde_json::from_str(r#"{"type":"accounts","accounts":[]}"#)
            .expect("a reply without auto or an id decodes");
        assert!(
            matches!(
                &old,
                DaemonMessage::Accounts { accounts, auto: None, request_id: None }
                    if accounts.is_empty()
            ),
            "{old:?}"
        );

        let reply = DaemonMessage::Accounts {
            accounts: vec![full_account_snapshot()],
            auto: None,
            request_id: Some("acc-1".to_owned()),
        };
        let json = serde_json::to_string(&reply).expect("serializes");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::Accounts { accounts, auto: None, request_id: Some(id) }
                    if *accounts == [full_account_snapshot()] && id == "acc-1"
            ),
            "{back:?}"
        );

        let later: DaemonMessage = serde_json::from_str(
            r#"{"type":"accounts","accounts":[{"number":1,"email":"a@b.c","kind":"later_kind","active":false,"disabled":false,"status":"later_status"}]}"#,
        )
        .expect("a snapshot with values this build does not know still decodes");
        assert!(
            matches!(
                &later,
                DaemonMessage::Accounts { accounts, .. }
                    if accounts[0].kind == AccountKind::Unknown
                        && accounts[0].status == AccountUsageStatus::Unknown
            ),
            "{later:?}"
        );
    }

    #[test]
    fn accounts_updated_round_trips() {
        let update = DaemonMessage::AccountsUpdated {
            accounts: vec![full_account_snapshot()],
            auto: Some(full_auto_switch_state()),
        };
        let json = serde_json::to_string(&update).expect("serializes");
        assert!(json.contains(r#""type":"accounts_updated""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                &back,
                DaemonMessage::AccountsUpdated { accounts, auto: Some(auto) }
                    if *accounts == [full_account_snapshot()] && *auto == full_auto_switch_state()
            ),
            "{back:?}"
        );
    }

    #[test]
    fn set_auto_switch_round_trips() {
        let cases = [
            (
                Some(true),
                Some(85.0),
                Some("r1"),
                r#"{"type":"set_auto_switch","enabled":true,"threshold_pct":85.0,"request_id":"r1"}"#,
            ),
            (
                None,
                Some(90.5),
                None,
                r#"{"type":"set_auto_switch","threshold_pct":90.5}"#,
            ),
            (
                Some(false),
                None,
                Some("r2"),
                r#"{"type":"set_auto_switch","enabled":false,"request_id":"r2"}"#,
            ),
            (None, None, None, r#"{"type":"set_auto_switch"}"#),
        ];
        for (enabled, threshold_pct, request_id, json) in cases {
            let msg = ClientMessage::SetAutoSwitch {
                enabled,
                threshold_pct,
                request_id: request_id.map(str::to_owned),
            };
            let sent = serde_json::to_string(&msg).expect("serializes");
            assert_eq!(sent, json, "a field left out is omitted");
            let back: ClientMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(
                    &back,
                    ClientMessage::SetAutoSwitch { enabled: e, threshold_pct: t, request_id: id }
                        if *e == enabled && *t == threshold_pct && id.as_deref() == request_id
                ),
                "{back:?}"
            );
        }
    }

    #[test]
    fn set_auto_switch_rules_round_trips() {
        let msg = ClientMessage::SetAutoSwitchRules {
            hysteresis_pct: Some(7.5),
            cooldown_secs: Some(600),
            strategy: Some(AutoSwitchStrategy::ConsumeFirst),
            rate_window_minutes: Some(120),
            request_id: Some("r1".to_owned()),
        };
        let sent = serde_json::to_string(&msg).expect("serializes");
        let want = concat!(
            r#"{"type":"set_auto_switch_rules","hysteresis_pct":7.5,"cooldown_secs":600,"#,
            r#""strategy":"consume_first","rate_window_minutes":120,"request_id":"r1"}"#
        );
        assert_eq!(sent, want);
        let back: ClientMessage = serde_json::from_str(&sent).expect("decodes");
        assert!(
            matches!(
                &back,
                ClientMessage::SetAutoSwitchRules {
                    hysteresis_pct: Some(hysteresis_pct),
                    cooldown_secs: Some(cooldown_secs),
                    strategy: Some(strategy),
                    rate_window_minutes: Some(rate_window_minutes),
                    request_id: Some(id),
                } if (*hysteresis_pct - 7.5).abs() < f64::EPSILON
                    && *cooldown_secs == 600
                    && *strategy == AutoSwitchStrategy::ConsumeFirst
                    && *rate_window_minutes == 120
                    && id == "r1"
            ),
            "{back:?}"
        );

        let empty: ClientMessage = serde_json::from_str(r#"{"type":"set_auto_switch_rules"}"#)
            .expect("the empty form decodes");
        assert!(
            matches!(
                &empty,
                ClientMessage::SetAutoSwitchRules {
                    hysteresis_pct: None,
                    cooldown_secs: None,
                    strategy: None,
                    rate_window_minutes: None,
                    request_id: None,
                }
            ),
            "{empty:?}"
        );
    }

    #[test]
    fn an_unknown_strategy_decodes_as_unknown() {
        let msg: ClientMessage =
            serde_json::from_str(r#"{"type":"set_auto_switch_rules","strategy":"newest"}"#)
                .expect("a strategy this build does not know still decodes");

        assert!(
            matches!(
                &msg,
                ClientMessage::SetAutoSwitchRules {
                    strategy: Some(AutoSwitchStrategy::Unknown),
                    ..
                }
            ),
            "{msg:?}"
        );
    }

    #[test]
    fn an_auto_switch_state_without_rules_fields_decodes() {
        let state: AutoSwitchState = serde_json::from_str(concat!(
            r#"{"enabled":true,"threshold_pct":90.0,"hysteresis_pct":5.0,"#,
            r#""cooldown_secs":600}"#
        ))
        .expect("a state from before the rules fields decodes");

        assert_eq!(state.strategy, AutoSwitchStrategy::Best);
        assert_eq!(state.rate_window_minutes, None);
    }

    #[test]
    fn account_event_round_trips_each_kind() {
        let at = DateTime::parse_from_rfc3339("2026-11-04T10:00:00Z")
            .expect("a valid timestamp")
            .with_timezone(&Utc);
        let cases = [
            (
                AccountEventKind::Switched {
                    from: Some(1),
                    to: 2,
                    trigger: "manual".to_owned(),
                },
                r#"{"type":"account_event","event":{"kind":"switched","from":1,"to":2,"trigger":"manual"}}"#,
            ),
            (
                AccountEventKind::Switched {
                    from: None,
                    to: 3,
                    trigger: "at-limit".to_owned(),
                },
                r#"{"type":"account_event","event":{"kind":"switched","from":null,"to":3,"trigger":"at-limit"}}"#,
            ),
            (
                AccountEventKind::AllExhausted {
                    earliest_reset_at: Some(at),
                },
                r#"{"type":"account_event","event":{"kind":"all_exhausted","earliest_reset_at":"2026-11-04T10:00:00Z"}}"#,
            ),
            (
                AccountEventKind::AllExhausted {
                    earliest_reset_at: None,
                },
                r#"{"type":"account_event","event":{"kind":"all_exhausted","earliest_reset_at":null}}"#,
            ),
            (
                AccountEventKind::Quarantined { number: 4 },
                r#"{"type":"account_event","event":{"kind":"quarantined","number":4}}"#,
            ),
            (
                AccountEventKind::Unquarantined { number: 4 },
                r#"{"type":"account_event","event":{"kind":"unquarantined","number":4}}"#,
            ),
            (
                AccountEventKind::Halted {
                    message: "a rollback failed".to_owned(),
                },
                r#"{"type":"account_event","event":{"kind":"halted","message":"a rollback failed"}}"#,
            ),
        ];
        for (event, json) in cases {
            let msg = DaemonMessage::AccountEvent {
                event: event.clone(),
            };
            assert_eq!(serde_json::to_string(&msg).expect("serializes"), json);
            let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(&back, DaemonMessage::AccountEvent { event: got } if *got == event),
                "{back:?}"
            );
        }
        let bare: DaemonMessage =
            serde_json::from_str(r#"{"type":"account_event","event":{"kind":"all_exhausted"}}"#)
                .expect("an exhaustion with no reset decodes");
        assert!(
            matches!(
                &bare,
                DaemonMessage::AccountEvent {
                    event: AccountEventKind::AllExhausted {
                        earliest_reset_at: None
                    }
                }
            ),
            "{bare:?}"
        );
    }

    #[test]
    fn an_unknown_account_event_kind_reads_unknown() {
        let later: DaemonMessage = serde_json::from_str(
            r#"{"type":"account_event","event":{"kind":"later_kind","number":7}}"#,
        )
        .expect("an event this build does not know still decodes");
        assert!(
            matches!(
                &later,
                DaemonMessage::AccountEvent {
                    event: AccountEventKind::Unknown
                }
            ),
            "{later:?}"
        );
    }

    #[test]
    fn account_login_requests_round_trip() {
        let cases = [
            (
                ClientMessage::StartAccountLogin {
                    request_id: Some("l1".to_owned()),
                },
                r#"{"type":"start_account_login","request_id":"l1"}"#,
            ),
            (
                ClientMessage::StartAccountLogin { request_id: None },
                r#"{"type":"start_account_login"}"#,
            ),
            (
                ClientMessage::CancelAccountLogin {
                    request_id: Some("l2".to_owned()),
                },
                r#"{"type":"cancel_account_login","request_id":"l2"}"#,
            ),
            (
                ClientMessage::CancelAccountLogin { request_id: None },
                r#"{"type":"cancel_account_login"}"#,
            ),
        ];
        for (msg, json) in cases {
            assert_eq!(serde_json::to_string(&msg).expect("serializes"), json);
            let back: ClientMessage = serde_json::from_str(json).expect("decodes");
            assert_eq!(
                serde_json::to_string(&back).expect("serializes again"),
                json,
                "{back:?}"
            );
        }
    }

    #[test]
    fn account_login_round_trips_each_state() {
        let cases = [
            (
                DaemonMessage::AccountLogin {
                    state: AccountLoginState::Started,
                    session_id: Some("s1".to_owned()),
                    message: None,
                    request_id: Some("l1".to_owned()),
                },
                r#"{"type":"account_login","state":"started","session_id":"s1","request_id":"l1"}"#,
            ),
            (
                DaemonMessage::AccountLogin {
                    state: AccountLoginState::Succeeded,
                    session_id: Some("s1".to_owned()),
                    message: None,
                    request_id: None,
                },
                r#"{"type":"account_login","state":"succeeded","session_id":"s1"}"#,
            ),
            (
                DaemonMessage::AccountLogin {
                    state: AccountLoginState::Failed,
                    session_id: Some("s1".to_owned()),
                    message: Some("the login exited with code 3".to_owned()),
                    request_id: None,
                },
                r#"{"type":"account_login","state":"failed","session_id":"s1","message":"the login exited with code 3"}"#,
            ),
            (
                DaemonMessage::AccountLogin {
                    state: AccountLoginState::Cancelled,
                    session_id: None,
                    message: Some("the daemon is shutting down".to_owned()),
                    request_id: Some("l2".to_owned()),
                },
                r#"{"type":"account_login","state":"cancelled","message":"the daemon is shutting down","request_id":"l2"}"#,
            ),
        ];
        for (msg, json) in cases {
            assert_eq!(serde_json::to_string(&msg).expect("serializes"), json);
            let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
            assert_eq!(
                serde_json::to_string(&back).expect("serializes again"),
                json,
                "{back:?}"
            );
        }
        let bare: DaemonMessage =
            serde_json::from_str(r#"{"type":"account_login","state":"started"}"#)
                .expect("a login message with only its state decodes");
        assert!(
            matches!(
                &bare,
                DaemonMessage::AccountLogin {
                    state: AccountLoginState::Started,
                    session_id: None,
                    message: None,
                    request_id: None,
                }
            ),
            "{bare:?}"
        );
    }

    #[test]
    fn an_unknown_account_login_state_reads_unknown() {
        let later: DaemonMessage = serde_json::from_str(
            r#"{"type":"account_login","state":"later_state","session_id":"s1"}"#,
        )
        .expect("a state this build does not know still decodes");
        assert!(
            matches!(
                &later,
                DaemonMessage::AccountLogin {
                    state: AccountLoginState::Unknown,
                    ..
                }
            ),
            "{later:?}"
        );
    }

    #[test]
    fn account_snapshot_has_no_credential_fields() {
        fn keys(value: &serde_json::Value, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, inner) in map {
                        out.push(key.clone());
                        keys(inner, out);
                    }
                }
                serde_json::Value::Array(items) => {
                    for item in items {
                        keys(item, out);
                    }
                }
                _ => {}
            }
        }
        let reply = DaemonMessage::Accounts {
            accounts: vec![full_account_snapshot()],
            auto: Some(full_auto_switch_state()),
            request_id: None,
        };
        let value = serde_json::to_value(&reply).expect("serializes");
        let mut seen = Vec::new();
        keys(&value, &mut seen);
        assert!(
            seen.contains(&"email".to_owned()),
            "walked the snapshot: {seen:?}"
        );
        for key in &seen {
            let lower = key.to_lowercase();
            assert!(
                !["token", "key", "credential"]
                    .iter()
                    .any(|banned| lower.contains(banned)),
                "no field may carry a secret, but {key} looks like one"
            );
        }
    }

    #[test]
    fn git_read_request_id_is_optional_and_round_trips() {
        let decoded: ClientMessage =
            serde_json::from_str(r#"{"type":"repo_status","repo_id":"r1"}"#)
                .expect("a git read without request_id decodes");
        assert!(matches!(
            decoded,
            ClientMessage::RepoStatus {
                request_id: None,
                ..
            }
        ));
        let msg = ClientMessage::RepoStatus {
            repo_id: "r1".to_owned(),
            worktree_path: None,
            request_id: Some("q1".to_owned()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""request_id":"q1""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(
            back,
            ClientMessage::RepoStatus { request_id: Some(id), .. } if id == "q1"
        ));
    }

    #[test]
    fn env_names_round_trips() {
        let decoded: ClientMessage = serde_json::from_str(r#"{"type":"list_env_names"}"#)
            .expect("a list_env_names without request_id decodes");
        assert!(matches!(
            decoded,
            ClientMessage::ListEnvNames { request_id: None }
        ));
        let request = ClientMessage::ListEnvNames {
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_string(&request).expect("serializes");
        assert!(json.contains(r#""type":"list_env_names""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(
            back,
            ClientMessage::ListEnvNames { request_id: Some(id) } if id == "r1"
        ));

        let names = vec![
            EnvName {
                name: "DEEPSEEK_API_KEY".to_owned(),
                scopes: vec![EnvScope::User],
            },
            EnvName {
                name: "Path".to_owned(),
                scopes: vec![EnvScope::Process, EnvScope::User, EnvScope::System],
            },
        ];
        for request_id in [None, Some("r2".to_owned())] {
            let reply = DaemonMessage::EnvNames {
                names: names.clone(),
                request_id: request_id.clone(),
            };
            let json = serde_json::to_string(&reply).expect("serializes");
            assert!(json.contains(r#""type":"env_names""#), "{json}");
            assert!(
                json.contains(r#""scopes":["process","user","system"]"#),
                "{json}"
            );
            let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
            let DaemonMessage::EnvNames {
                names: back_names,
                request_id: back_id,
            } = back
            else {
                panic!("decoded as another message: {json}");
            };
            assert_eq!(back_names, names);
            assert_eq!(back_id, request_id);
        }
        let bare: DaemonMessage = serde_json::from_str(r#"{"type":"env_names","names":[]}"#)
            .expect("an env_names without request_id decodes");
        assert!(matches!(
            bare,
            DaemonMessage::EnvNames { request_id: None, ref names } if names.is_empty()
        ));
    }

    #[test]
    fn an_unknown_env_scope_decodes_as_unknown() {
        let name: EnvName = serde_json::from_str(r#"{"name":"A","scopes":["user","volatile"]}"#)
            .expect("an unknown scope decodes in place");
        assert_eq!(name.scopes, [EnvScope::User, EnvScope::Unknown]);
    }

    #[test]
    fn a_session_summary_round_trips() {
        let summary = SessionSummary {
            kind: Some(AlertKind::NeedsAnswer),
            headline: "waits for the schema choice".to_string(),
            lines: vec![
                SummaryLine {
                    text: "Asks which of the two migrations runs first".to_string(),
                    at: "2026-10-27T00:05:00Z".parse().expect("a valid timestamp"),
                    source: SummarySource::Model,
                    provisional: true,
                },
                SummaryLine {
                    text: "Wrote two migrations".to_string(),
                    at: "2026-10-27T00:00:00Z".parse().expect("a valid timestamp"),
                    source: SummarySource::Template,
                    provisional: false,
                },
            ],
            updated_at: "2026-10-27T00:05:00Z".parse().expect("a valid timestamp"),
            source: SummarySource::Model,
        };
        let json = serde_json::to_string(&summary).expect("a summary serializes");
        let back: SessionSummary = serde_json::from_str(&json).expect("a summary decodes");
        assert_eq!(back, summary);
    }

    #[test]
    fn a_session_summary_takes_its_defaults() {
        let summary: SessionSummary = serde_json::from_str(
            r#"{"headline":"h","updated_at":"2026-10-27T00:00:00Z","source":"template"}"#,
        )
        .expect("a bare summary decodes");
        assert_eq!(summary.kind, None);
        assert_eq!(summary.lines, Vec::<SummaryLine>::new());
    }

    #[test]
    fn a_summary_line_takes_its_defaults() {
        let line: SummaryLine =
            serde_json::from_str(r#"{"text":"t","at":"2026-10-27T00:00:00Z","source":"model"}"#)
                .expect("a bare line decodes");
        assert!(!line.provisional);
    }

    #[test]
    fn an_unknown_alert_kind_and_source_decode_as_unknown() {
        let kind: AlertKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
        assert_eq!(kind, AlertKind::Unknown);
        let source: SummarySource =
            serde_json::from_str(r#""later""#).expect("an unknown source decodes");
        assert_eq!(source, SummarySource::Unknown);
    }

    #[test]
    fn a_waiting_alert_round_trips() {
        let alert = DaemonMessage::WaitingAlert {
            session_id: "s1".to_string(),
            kind: Some(AlertKind::NeedsAnswer),
            notification: "Needs your answer".to_string(),
            source: SummarySource::Model,
        };
        let json = serde_json::to_string(&alert).expect("an alert serializes");
        let back: DaemonMessage = serde_json::from_str(&json).expect("an alert decodes");
        let DaemonMessage::WaitingAlert {
            session_id,
            kind,
            notification,
            source,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(session_id, "s1");
        assert_eq!(kind, Some(AlertKind::NeedsAnswer));
        assert_eq!(notification, "Needs your answer");
        assert_eq!(source, SummarySource::Model);
    }

    fn dashboard_time(minute: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_790_000_000 + minute * 60, 0).expect("valid timestamp")
    }

    fn sample_summarizer_settings() -> SummarizerSettings {
        SummarizerSettings {
            enabled: true,
            provider: "cli-small".to_string(),
            key_source: SummarizerKeySource::Env {
                variable: "SUMMARY_KEY".to_string(),
            },
            daily_cap_usd: 0.5,
        }
    }

    #[test]
    fn summarizer_requests_round_trip() {
        for request_id in [None, Some("req-1".to_string())] {
            let set = ClientMessage::SetSummarizerSettings {
                settings: sample_summarizer_settings(),
                request_id: request_id.clone(),
            };
            let json = serde_json::to_string(&set).expect("serialize");
            assert!(
                json.contains(r#""type":"set_summarizer_settings""#),
                "{json}"
            );
            assert!(json.contains(r#""kind":"env""#), "{json}");
            assert_eq!(json.contains("request_id"), request_id.is_some(), "{json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            let ClientMessage::SetSummarizerSettings {
                settings,
                request_id: echoed,
            } = back
            else {
                panic!("decoded as another message: {json}");
            };
            assert_eq!(settings, sample_summarizer_settings());
            assert_eq!(echoed, request_id);

            let test = ClientMessage::TestSummary {
                request_id: request_id.clone(),
            };
            let json = serde_json::to_string(&test).expect("serialize");
            assert!(json.contains(r#""type":"test_summary""#), "{json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            let ClientMessage::TestSummary { request_id: echoed } = back else {
                panic!("decoded as another message: {json}");
            };
            assert_eq!(echoed, request_id);
        }
    }

    #[test]
    fn summarizer_settings_take_their_defaults() {
        let settings: SummarizerSettings =
            serde_json::from_str(r#"{"enabled":false,"provider":"p","daily_cap_usd":1.0}"#)
                .expect("bare settings decode");
        assert_eq!(settings.key_source, SummarizerKeySource::Stored);
    }

    #[test]
    fn a_summarizer_key_round_trips_and_never_prints() {
        let set = ClientMessage::SetSummarizerKey {
            provider: "api-small".to_string(),
            key: Some(Secret("sk-very-secret".to_string())),
            request_id: Some("req-2".to_string()),
        };
        let debug = format!("{set:?}");
        assert!(!debug.contains("sk-very-secret"), "{debug}");
        let json = serde_json::to_string(&set).expect("serialize");
        assert!(json.contains(r#""type":"set_summarizer_key""#), "{json}");
        assert!(json.contains(r#""key":"sk-very-secret""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::SetSummarizerKey {
            provider,
            key,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(provider, "api-small");
        assert_eq!(key, Some(Secret("sk-very-secret".to_string())));
        assert_eq!(request_id, Some("req-2".to_string()));

        let delete: ClientMessage =
            serde_json::from_str(r#"{"type":"set_summarizer_key","provider":"api-small"}"#)
                .expect("a key delete decodes");
        assert!(matches!(
            delete,
            ClientMessage::SetSummarizerKey {
                key: None,
                request_id: None,
                ..
            }
        ));
    }

    #[test]
    fn summarizer_status_and_test_reply_round_trip() {
        let providers = vec![SummarizerProvider {
            id: "api-small".to_string(),
            name: "Small model (API)".to_string(),
            needs_key: true,
            privacy: "Sends the last turns to the provider.".to_string(),
        }];
        let keys = vec![SummarizerKey {
            provider: "api-small".to_string(),
            state: KeyState::EnvMissing,
        }];
        let status = DaemonMessage::SummarizerStatus {
            settings: sample_summarizer_settings(),
            providers: providers.clone(),
            keys: keys.clone(),
            spend_today_usd: 0.12,
            cap_reached: true,
        };
        let json = serde_json::to_string(&status).expect("serialize");
        assert!(json.contains(r#""type":"summarizer_status""#), "{json}");
        assert!(json.contains(r#""state":"env_missing""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::SummarizerStatus {
            settings,
            providers: back_providers,
            keys: back_keys,
            spend_today_usd,
            cap_reached,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(settings, sample_summarizer_settings());
        assert_eq!(back_providers, providers);
        assert_eq!(back_keys, keys);
        assert_eq!(spend_today_usd.to_bits(), 0.12_f64.to_bits());
        assert!(cap_reached);

        let result = SummaryTestResult {
            kind: Some(AlertKind::WorkingUpdate),
            headline: "runs the test suite".to_string(),
            notification: "Running the tests".to_string(),
            source: SummarySource::Model,
        };
        let reply = DaemonMessage::SummaryTest {
            result: result.clone(),
            latency_ms: 840,
            cost_usd: 0.001,
            request_id: Some("req-3".to_string()),
        };
        let json = serde_json::to_string(&reply).expect("serialize");
        assert!(json.contains(r#""type":"summary_test""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::SummaryTest {
            result: back_result,
            latency_ms,
            cost_usd,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(back_result, result);
        assert_eq!(latency_ms, 840);
        assert_eq!(cost_usd.to_bits(), 0.001_f64.to_bits());
        assert_eq!(request_id, Some("req-3".to_string()));
    }

    #[test]
    fn an_unknown_key_state_decodes_as_unknown() {
        let state: KeyState = serde_json::from_str(r#""later""#).expect("an unknown state decodes");
        assert_eq!(state, KeyState::Unknown);
    }

    #[test]
    fn an_unknown_key_source_decodes_as_unknown() {
        let source: SummarizerKeySource = serde_json::from_str(r#"{"kind":"later","vault":"v"}"#)
            .expect("an unknown key source decodes");
        assert_eq!(source, SummarizerKeySource::Unknown);
    }

    fn sample_session_facts() -> SessionFacts {
        let shell = AgentNode {
            key: "bg:b1".to_string(),
            kind: AgentKind::Shell,
            name: "cargo test".to_string(),
            task: String::new(),
            activity: Vec::new(),
            state: AgentState::Finished,
            started_at: dashboard_time(2),
            stuck: None,
            model: None,
            effort: None,
            children: Vec::new(),
        };
        let dispatch = AgentNode {
            key: "dispatch:run-7".to_string(),
            kind: AgentKind::Dispatch,
            name: "implementer".to_string(),
            task: "RT-482".to_string(),
            activity: vec![0, 3, 5],
            state: AgentState::Running,
            started_at: dashboard_time(0),
            stuck: Some(StuckReason::ToolFailures { count: 3 }),
            model: None,
            effort: None,
            children: vec![shell],
        };
        SessionFacts {
            session_id: "s1".to_string(),
            now: NowLine {
                kind: NowKind::RunningTool,
                text: "Running Bash · 1m: cargo test".to_string(),
                since: Some(dashboard_time(1)),
            },
            agents: vec![dispatch],
            context_percent: Some(81),
            tokens_in: 120_000,
            tokens_out: 9_000,
            cost_usd: 1.25,
            activity: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            stuck: vec![StuckReason::ContextHigh],
            last_activity_at: Some(dashboard_time(3)),
            issue: Some("RT-482".to_string()),
            model: Some("model-x".to_string()),
        }
    }

    fn full_perf_sample() -> PerfSample {
        PerfSample {
            at: dashboard_time(4),
            interval_ms: 2000,
            machine: MachineSample {
                cpu_percent: Some(37.5),
                mem_used_bytes: 8_000_000_000,
                mem_total_bytes: 16_000_000_000,
            },
        }
    }

    #[test]
    fn perf_messages_round_trip() {
        assert_eq!(FEATURE_PERF_MONITOR, "perf_monitor");
        for on in [true, false] {
            let watch = ClientMessage::WatchPerf { on };
            let json = serde_json::to_string(&watch).expect("serialize");
            assert!(json.contains(r#""type":"watch_perf""#), "{json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            assert!(
                matches!(back, ClientMessage::WatchPerf { on: back_on } if back_on == on),
                "{json}"
            );
        }

        let perf = DaemonMessage::Perf {
            sample: full_perf_sample(),
        };
        let json = serde_json::to_string(&perf).expect("serialize");
        assert!(json.starts_with(r#"{"type":"perf""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(&back, DaemonMessage::Perf { sample } if *sample == full_perf_sample()),
            "{json}"
        );
    }

    #[test]
    fn a_perf_sample_without_optional_fields_decodes() {
        for json in [
            r#"{"type":"perf","sample":{"at":"2026-11-12T10:00:00Z"}}"#,
            r#"{"type":"perf","sample":{"at":"2026-11-12T10:00:00Z","machine":{}}}"#,
        ] {
            let back: DaemonMessage = serde_json::from_str(json).expect("a bare sample decodes");
            let DaemonMessage::Perf { sample } = back else {
                panic!("not a perf message: {back:?}");
            };
            assert_eq!(sample.interval_ms, 0, "{json}");
            assert_eq!(sample.machine, MachineSample::default(), "{json}");
        }
    }

    #[test]
    fn dashboard_facts_messages_round_trip() {
        let watch = ClientMessage::WatchDashboard { on: true };
        let json = serde_json::to_string(&watch).expect("serialize");
        assert!(json.contains(r#""type":"watch_dashboard""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(back, ClientMessage::WatchDashboard { on: true }),
            "{json}"
        );

        let totals = DayTotals {
            cost_usd: 4.5,
            tokens: 300_000,
            commits: 7,
            issues_done: 2,
            releases: vec![ReleaseProgress {
                name: "vNext".to_string(),
                done: 11,
                total: 18,
            }],
        };
        let message = DaemonMessage::DashboardFacts {
            facts: vec![sample_session_facts()],
            totals: totals.clone(),
            linear_synced_at: Some(dashboard_time(4)),
        };
        let json = serde_json::to_string(&message).expect("serialize");
        assert!(json.contains(r#""type":"dashboard_facts""#), "{json}");
        assert!(
            json.contains(r#""kind":"tool_failures","count":3"#),
            "{json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::DashboardFacts {
            facts,
            totals: back_totals,
            linear_synced_at,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(facts, vec![sample_session_facts()]);
        assert_eq!(back_totals, totals);
        assert_eq!(linear_synced_at, Some(dashboard_time(4)));
    }

    #[test]
    fn bare_dashboard_facts_take_their_defaults() {
        let facts: SessionFacts = serde_json::from_str(
            r#"{"session_id":"s1","now":{"kind":"thinking","text":"Thinking"}}"#,
        )
        .expect("bare facts decode");
        assert_eq!(facts.now.kind, NowKind::Thinking);
        assert_eq!(facts.now.since, None);
        assert_eq!(facts.agents, Vec::<AgentNode>::new());
        assert_eq!(facts.context_percent, None);
        assert_eq!(facts.activity, Vec::<u16>::new());
        assert_eq!(facts.stuck, Vec::<StuckReason>::new());
        assert_eq!(facts.last_activity_at, None);
        assert_eq!(facts.issue, None);

        let message: DaemonMessage =
            serde_json::from_str(r#"{"type":"dashboard_facts","facts":[],"totals":{}}"#)
                .expect("a bare facts message decodes");
        let DaemonMessage::DashboardFacts {
            totals,
            linear_synced_at,
            ..
        } = message
        else {
            panic!("decoded as another message");
        };
        assert_eq!(totals, DayTotals::default());
        assert_eq!(linear_synced_at, None);

        let quiet = sample_session_facts().agents[0].children[0].clone();
        let json = serde_json::to_string(&quiet).expect("serialize");
        assert!(
            !json.contains("activity"),
            "an agent with no counts sends none: {json}"
        );
    }

    #[test]
    fn an_agent_node_round_trips_its_model_and_effort() {
        let node = AgentNode {
            key: "subagent:a1".to_string(),
            kind: AgentKind::Subagent,
            name: "look at the parser".to_string(),
            task: String::new(),
            activity: Vec::new(),
            state: AgentState::Running,
            started_at: dashboard_time(0),
            stuck: None,
            model: Some("Opus 5.5".to_string()),
            effort: Some("high".to_string()),
            children: Vec::new(),
        };
        let json = serde_json::to_string(&node).expect("serialize");
        assert!(json.contains(r#""model":"Opus 5.5""#), "{json}");
        assert!(json.contains(r#""effort":"high""#), "{json}");
        let back: AgentNode = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, node);

        let mut quiet = node.clone();
        quiet.model = None;
        quiet.effort = None;
        let json = serde_json::to_string(&quiet).expect("serialize");
        assert!(!json.contains("model"), "no model sends no key: {json}");
        assert!(!json.contains("effort"), "no effort sends no key: {json}");

        let bare: AgentNode = serde_json::from_str(
            r#"{"key":"bg:b1","kind":"shell","name":"bg shell b1","state":"running","started_at":"2026-10-28T12:00:00Z"}"#,
        )
        .expect("a node without them decodes");
        assert_eq!(bare.model, None);
        assert_eq!(bare.effort, None);
    }

    #[test]
    fn an_unknown_now_kind_decodes_as_unknown() {
        let kind: NowKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
        assert_eq!(kind, NowKind::Unknown);
    }

    #[test]
    fn an_unknown_stuck_reason_decodes_as_unknown() {
        let reason: StuckReason = serde_json::from_str(r#"{"kind":"later","minutes":4}"#)
            .expect("an unknown reason decodes");
        assert_eq!(reason, StuckReason::Unknown);
    }

    #[test]
    fn an_unknown_agent_kind_decodes_as_unknown() {
        let kind: AgentKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
        assert_eq!(kind, AgentKind::Unknown);
    }

    #[test]
    fn an_unknown_agent_state_decodes_as_unknown() {
        let state: AgentState =
            serde_json::from_str(r#""later""#).expect("an unknown state decodes");
        assert_eq!(state, AgentState::Unknown);
    }

    #[test]
    fn screen_dump_messages_round_trip() {
        let ask = ClientMessage::DumpScreen {
            session_id: "s1".to_string(),
            request_id: Some("req-9".to_string()),
        };
        let json = serde_json::to_string(&ask).expect("serialize");
        assert!(json.contains(r#""type":"dump_screen""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::DumpScreen {
            session_id,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(session_id, "s1");
        assert_eq!(request_id, Some("req-9".to_string()));

        let explanation = ScreenExplanation {
            verdict: "idle".to_string(),
            winner: Some("idle_prompt_box".to_string()),
            from_title: false,
            rules: vec![ScreenRuleTrace {
                name: "idle_prompt_box".to_string(),
                priority: 500,
                region: "prompt_box_body".to_string(),
                verdict: "idle".to_string(),
                matched: true,
                vetoed_by: Some(2),
                preview: "❯ ".to_string(),
            }],
            rejected: vec!["screen rule \"x\": bad".to_string()],
        };
        let dump = DaemonMessage::ScreenDump {
            session_id: "s1".to_string(),
            request_id: Some("req-9".to_string()),
            cols: 80,
            rows: 2,
            grid: vec!["one".to_string(), String::new()],
            title: Some("t".to_string()),
            agent: Some(AgentId("agent-x".to_string())),
            explanation: explanation.clone(),
        };
        let json = serde_json::to_string(&dump).expect("serialize");
        assert!(json.contains(r#""type":"screen_dump""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::ScreenDump {
            session_id,
            request_id,
            cols,
            rows,
            grid,
            title,
            agent,
            explanation: back_explanation,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(session_id, "s1");
        assert_eq!(request_id, Some("req-9".to_string()));
        assert_eq!((cols, rows), (80, 2));
        assert_eq!(grid, ["one", ""]);
        assert_eq!(title, Some("t".to_string()));
        assert_eq!(agent, Some(AgentId("agent-x".to_string())));
        assert_eq!(back_explanation, explanation);

        let bare: DaemonMessage =
            serde_json::from_str(r#"{"type":"screen_dump","session_id":"s1","cols":1,"rows":1}"#)
                .expect("a bare dump decodes");
        let DaemonMessage::ScreenDump {
            grid, explanation, ..
        } = bare
        else {
            panic!("decoded as another message");
        };
        assert_eq!(grid, Vec::<String>::new());
        assert_eq!(explanation, ScreenExplanation::default());
    }

    #[test]
    fn fallback_push_messages_round_trip() {
        let ask = ClientMessage::SendFallbackPush {
            request_id: Some("req-7".to_string()),
        };
        let json = serde_json::to_string(&ask).expect("serialize");
        assert!(json.contains(r#""type":"send_fallback_push""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::SendFallbackPush { request_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(request_id, Some("req-7".to_string()));

        let sent = DaemonMessage::FallbackPushSent {
            request_id: Some("req-7".to_string()),
            phones: 2,
            sent: 1,
        };
        let json = serde_json::to_string(&sent).expect("serialize");
        assert!(json.contains(r#""type":"fallback_push_sent""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::FallbackPushSent {
            request_id,
            phones,
            sent,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(request_id, Some("req-7".to_string()));
        assert_eq!((phones, sent), (2, 1));
    }

    #[test]
    fn session_detail_messages_round_trip() {
        let get = ClientMessage::GetSessionDetail {
            session_id: "s1".to_string(),
            request_id: Some("req-4".to_string()),
        };
        let json = serde_json::to_string(&get).expect("serialize");
        assert!(json.contains(r#""type":"get_session_detail""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::GetSessionDetail {
            session_id,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(session_id, "s1");
        assert_eq!(request_id, Some("req-4".to_string()));

        let lines = vec![SummaryLine {
            text: "Fixed the flaky tab test".to_string(),
            at: dashboard_time(5),
            source: SummarySource::Model,
            provisional: false,
        }];
        let work = RecentWork {
            commits: vec![WorkCommit {
                sha: "a".repeat(40),
                short_sha: "aaaaaaa".to_string(),
                subject: "fix: keep the tab".to_string(),
                at: dashboard_time(5),
            }],
            issues_done: vec![WorkIssue {
                key: "RT-1".to_string(),
                title: "Keep the tab".to_string(),
            }],
            files: vec![WorkFile {
                path: "src/a.rs".to_string(),
                status: "M".to_string(),
                added: 3,
                deleted: 1,
            }],
            files_total: 51,
            landed: Some(WorkTotals {
                files: 4,
                added: 30,
                deleted: 2,
            }),
            pull_request: Some(WorkPullRequest {
                number: 12,
                state: PullRequestState::Open,
                checks: PullRequestChecks::Pending,
            }),
        };
        let detail = DaemonMessage::SessionDetail {
            session_id: "s1".to_string(),
            lines: lines.clone(),
            prompt: Some("Fix the build".to_string()),
            work: work.clone(),
            started_at: Some(dashboard_time(1)),
            worktrees: vec!["D:/src/r1.wt/fix-tab".to_string()],
            request_id: Some("req-4".to_string()),
        };
        let json = serde_json::to_string(&detail).expect("serialize");
        assert!(json.contains(r#""type":"session_detail""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::SessionDetail {
            session_id,
            lines: back_lines,
            prompt,
            work: back_work,
            started_at,
            worktrees,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(session_id, "s1");
        assert_eq!(back_lines, lines);
        assert_eq!(prompt, Some("Fix the build".to_string()));
        assert_eq!(back_work, work);
        assert_eq!(started_at, Some(dashboard_time(1)));
        assert_eq!(worktrees, vec!["D:/src/r1.wt/fix-tab".to_string()]);
        assert_eq!(request_id, Some("req-4".to_string()));

        let bare: DaemonMessage =
            serde_json::from_str(r#"{"type":"session_detail","session_id":"s1"}"#)
                .expect("a bare detail decodes");
        let DaemonMessage::SessionDetail {
            lines,
            prompt,
            work,
            request_id,
            ..
        } = bare
        else {
            panic!("decoded as another message");
        };
        assert_eq!(lines, Vec::<SummaryLine>::new());
        assert_eq!(prompt, None);
        assert_eq!(work, RecentWork::default());
        assert_eq!(request_id, None);
    }

    #[test]
    fn a_session_detail_without_the_new_fields_still_reads() {
        let today = r#"{"type":"session_detail","session_id":"s1","lines":[],"prompt":"Fix the build","work":{"commits":[],"issues_done":[],"files":[],"files_total":0},"request_id":"req-4"}"#;
        let old: DaemonMessage = serde_json::from_str(today).expect("today's detail decodes");
        let DaemonMessage::SessionDetail {
            prompt,
            started_at,
            worktrees,
            request_id,
            ..
        } = old
        else {
            panic!("decoded as another message");
        };
        assert_eq!(prompt, Some("Fix the build".to_string()));
        assert_eq!(started_at, None, "no start from an older daemon");
        assert_eq!(
            worktrees,
            Vec::<String>::new(),
            "no worktrees from an older daemon"
        );
        assert_eq!(request_id, Some("req-4".to_string()));
    }

    #[test]
    fn an_unknown_pull_request_state_decodes_as_unknown() {
        let state: PullRequestState =
            serde_json::from_str(r#""later""#).expect("an unknown state decodes");
        assert_eq!(state, PullRequestState::Unknown);
    }

    #[test]
    fn an_unknown_pull_request_checks_decodes_as_unknown() {
        let checks: PullRequestChecks =
            serde_json::from_str(r#""later""#).expect("an unknown checks value decodes");
        assert_eq!(checks, PullRequestChecks::Unknown);
    }

    #[test]
    fn activity_tracks_round_trip() {
        let segments = vec![
            ActivitySegment {
                repo: "rustling-tulip".to_string(),
                key: "session-s1".to_string(),
                kind: SegmentKind::Session,
                label: "RT-482".to_string(),
                activity: Some(SegmentActivity::Working),
                from: dashboard_time(0),
                to: Some(dashboard_time(5)),
            },
            ActivitySegment {
                repo: "rustling-tulip".to_string(),
                key: "hold-1".to_string(),
                kind: SegmentKind::Hold,
                label: "gate".to_string(),
                activity: None,
                from: dashboard_time(5),
                to: None,
            },
        ];
        let tracks = DaemonMessage::ActivityTracks {
            now: dashboard_time(6),
            hours: 8,
            segments: segments.clone(),
        };
        let json = serde_json::to_string(&tracks).expect("serialize");
        assert!(json.contains(r#""type":"activity_tracks""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::ActivityTracks {
            now,
            hours,
            segments: back_segments,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(now, dashboard_time(6));
        assert_eq!(hours, 8);
        assert_eq!(back_segments, segments);
    }

    #[test]
    fn an_unknown_segment_kind_and_activity_decode_as_unknown() {
        let kind: SegmentKind =
            serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
        assert_eq!(kind, SegmentKind::Unknown);
        let activity: SegmentActivity =
            serde_json::from_str(r#""later""#).expect("an unknown activity decodes");
        assert_eq!(activity, SegmentActivity::Unknown);
    }

    #[test]
    fn answer_prompt_round_trips_every_choice() {
        let option = serde_json::to_string(&PromptChoice::Option { index: 2 }).expect("serialize");
        assert_eq!(option, r#"{"kind":"option","index":2}"#);
        for choice in [
            PromptChoice::Option { index: 2 },
            PromptChoice::Allow,
            PromptChoice::AllowAlways,
            PromptChoice::Deny,
            PromptChoice::TypeSomething {
                text: "use mul".to_string(),
            },
            PromptChoice::DenyWithText {
                text: "use 6*8".to_string(),
            },
        ] {
            let answer = ClientMessage::AnswerPrompt {
                session_id: "s1".to_string(),
                since: dashboard_time(7),
                choice: choice.clone(),
                request_id: Some("req-5".to_string()),
            };
            let json = serde_json::to_string(&answer).expect("serialize");
            assert!(json.contains(r#""type":"answer_prompt""#), "{json}");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            let ClientMessage::AnswerPrompt {
                session_id,
                since,
                choice: back_choice,
                request_id,
            } = back
            else {
                panic!("decoded as another message: {json}");
            };
            assert_eq!(session_id, "s1");
            assert_eq!(since, dashboard_time(7));
            assert_eq!(back_choice, choice);
            assert_eq!(request_id, Some("req-5".to_string()));
        }
    }

    #[test]
    fn a_typed_prompt_choice_carries_its_text() {
        let cases = [
            (
                PromptChoice::TypeSomething {
                    text: "use mul".to_string(),
                },
                r#"{"kind":"type_something","text":"use mul"}"#,
            ),
            (
                PromptChoice::DenyWithText {
                    text: "use 6*8".to_string(),
                },
                r#"{"kind":"deny_with_text","text":"use 6*8"}"#,
            ),
        ];
        for (choice, wire) in cases {
            let json = serde_json::to_string(&choice).expect("serialize");
            assert_eq!(json, wire);
            let back: PromptChoice = serde_json::from_str(wire).expect("decodes");
            assert_eq!(back, choice);
        }
    }

    #[test]
    fn an_unknown_prompt_choice_decodes_as_unknown() {
        let choice: PromptChoice = serde_json::from_str(r#"{"kind":"later","text":"x"}"#)
            .expect("an unknown choice decodes");
        assert_eq!(choice, PromptChoice::Unknown);
    }

    #[test]
    fn a_dashboard_tab_round_trips() {
        let tab = TabEntry {
            id: "tab-d".to_string(),
            name: "Dashboard".to_string(),
            content: TabContent::Dashboard,
            created_at: dashboard_time(0),
            picked_layout: None,
        };
        let json = serde_json::to_string(&tab).expect("serialize");
        assert!(json.contains(r#""content":{"kind":"dashboard"}"#), "{json}");
        let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, tab);
        assert!(back.grid().is_none(), "a dashboard tab has no grid");
        assert!(back.grid_mut().is_none(), "a dashboard tab has no grid");

        let open = ClientMessage::OpenDashboardTab {
            id: "open-1".to_string(),
        };
        let json = serde_json::to_string(&open).expect("serialize");
        assert!(json.contains(r#""type":"open_dashboard_tab""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::OpenDashboardTab { id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");

        let opened = DaemonMessage::DashboardTabOpened {
            id: "open-1".to_string(),
            tab_id: "tab-d".to_string(),
        };
        let json = serde_json::to_string(&opened).expect("serialize");
        assert!(json.contains(r#""type":"dashboard_tab_opened""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::DashboardTabOpened { id, tab_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");
        assert_eq!(tab_id, "tab-d");
    }

    #[test]
    fn costs_tab_content_round_trips() {
        let tab = TabEntry {
            id: "tab-c".to_string(),
            name: "Costs".to_string(),
            content: TabContent::Costs,
            created_at: dashboard_time(0),
            picked_layout: None,
        };
        let json = serde_json::to_string(&tab).expect("serialize");
        assert!(json.contains(r#""content":{"kind":"costs"}"#), "{json}");
        let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, tab);
        assert!(back.grid().is_none(), "a costs tab has no grid");
        assert!(back.grid_mut().is_none(), "a costs tab has no grid");
    }

    #[test]
    fn open_costs_tab_round_trips() {
        let open = ClientMessage::OpenCostsTab {
            id: "open-1".to_string(),
        };
        let json = serde_json::to_string(&open).expect("serialize");
        assert!(json.contains(r#""type":"open_costs_tab""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::OpenCostsTab { id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");

        let opened = DaemonMessage::CostsTabOpened {
            id: "open-1".to_string(),
            tab_id: "tab-c".to_string(),
        };
        let json = serde_json::to_string(&opened).expect("serialize");
        assert!(json.contains(r#""type":"costs_tab_opened""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::CostsTabOpened { id, tab_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");
        assert_eq!(tab_id, "tab-c");
    }

    #[test]
    fn plan_tab_content_round_trips() {
        let tab = TabEntry {
            id: "tab-p".to_string(),
            name: "Plan".to_string(),
            content: TabContent::Plan,
            created_at: dashboard_time(0),
            picked_layout: None,
        };
        let json = serde_json::to_string(&tab).expect("serialize");
        assert!(json.contains(r#""content":{"kind":"plan"}"#), "{json}");
        let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, tab);
        assert!(back.grid().is_none(), "a plan tab has no grid");
        assert!(back.grid_mut().is_none(), "a plan tab has no grid");
    }

    #[test]
    fn open_plan_tab_round_trips() {
        let open = ClientMessage::OpenPlanTab {
            id: "open-1".to_string(),
        };
        let json = serde_json::to_string(&open).expect("serialize");
        assert!(json.contains(r#""type":"open_plan_tab""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::OpenPlanTab { id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");

        let opened = DaemonMessage::PlanTabOpened {
            id: "open-1".to_string(),
            tab_id: "tab-p".to_string(),
        };
        let json = serde_json::to_string(&opened).expect("serialize");
        assert!(json.contains(r#""type":"plan_tab_opened""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::PlanTabOpened { id, tab_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");
        assert_eq!(tab_id, "tab-p");
    }

    #[test]
    fn an_unknown_tab_content_decodes_as_unknown() {
        let content: TabContent =
            serde_json::from_str(r#"{"kind":"later","n":1}"#).expect("an unknown tab kind decodes");
        assert_eq!(content, TabContent::Unknown);
    }

    #[test]
    fn a_tab_list_with_an_unknown_tab_kind_decodes() {
        let grid = serde_json::to_value(sample_tab()).expect("serialize");
        let list = serde_json::json!({
            "type": "tabs",
            "tabs": [
                {
                    "id": "t",
                    "name": "x",
                    "content": {"kind": "later", "n": 1},
                    "created_at": "2026-10-27T00:00:00Z",
                },
                grid,
            ],
        });
        let back: DaemonMessage =
            serde_json::from_value(list).expect("a tab list with an unknown kind decodes");
        let DaemonMessage::Tabs { tabs } = back else {
            panic!("decoded as another message");
        };
        let [later, grid] = tabs.as_slice() else {
            panic!("expected two tabs, got {tabs:?}");
        };
        assert_eq!(later.id, "t");
        assert_eq!(later.content, TabContent::Unknown);
        assert!(later.grid().is_none(), "an unknown tab has no grid");
        assert_eq!(grid, &sample_tab());
    }

    fn sample_tab() -> TabEntry {
        TabEntry {
            id: "tab-1".to_string(),
            name: "Main".to_string(),
            content: TabContent::Grid {
                grid: GridNode::Split {
                    direction: SplitDirection::Horizontal,
                    ratio: 0.6,
                    first: Box::new(GridNode::Pane {
                        pane_id: "p1".to_string(),
                        session_id: Some("s1".to_string()),
                        host: None,
                        follow: None,
                    }),
                    second: Box::new(GridNode::Split {
                        direction: SplitDirection::Vertical,
                        ratio: 0.5,
                        first: Box::new(GridNode::Pane {
                            pane_id: "p2".to_string(),
                            session_id: None,
                            host: None,
                            follow: None,
                        }),
                        second: Box::new(GridNode::Pane {
                            pane_id: "p3".to_string(),
                            session_id: Some("s3".to_string()),
                            host: None,
                            follow: None,
                        }),
                    }),
                },
            },
            created_at: DateTime::from_timestamp(1_700_000_000, 0).expect("valid timestamp"),
            picked_layout: None,
        }
    }

    #[test]
    fn tab_entry_picked_layout_round_trips() {
        for picked in [
            RearrangeLayout::Grid {
                cols: 3,
                aspect: None,
            },
            RearrangeLayout::Horizontal,
        ] {
            let original = TabEntry {
                picked_layout: Some(picked),
                ..sample_tab()
            };
            let json = serde_json::to_string(&original).expect("serialize");
            let decoded: TabEntry = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(decoded.picked_layout, Some(picked), "{json}");
            assert_eq!(decoded, original);
        }
    }

    #[test]
    fn tab_entry_without_picked_layout_decodes_as_none() {
        let json = r#"{"id":"t","name":"Tab","content":{"kind":"grid","grid":{"kind":"pane","pane_id":"p1","session_id":null}},"created_at":"2023-11-14T22:13:20Z"}"#;
        let decoded: TabEntry = serde_json::from_str(json).expect("a pre-flag tab still decodes");
        assert_eq!(decoded.picked_layout, None);
    }

    #[test]
    fn tab_entry_round_trip() {
        let original = sample_tab();
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: TabEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(original, decoded);
    }

    #[test]
    fn grid_node_pane_omits_session_id_default() {
        let json = r#"{"kind":"pane","pane_id":"p1"}"#;
        let node: GridNode = serde_json::from_str(json).expect("parse");
        assert_eq!(
            node,
            GridNode::Pane {
                pane_id: "p1".to_string(),
                session_id: None,
                host: None,
                follow: None,
            }
        );
    }

    #[test]
    fn client_message_tab_variants_tagged() {
        let msg = ClientMessage::SplitPane {
            tab_id: "t1".to_string(),
            pane_id: "p1".to_string(),
            direction: SplitDirection::Horizontal,
            place: SplitPlace::Second,
            touch: false,
            new_session_id: None,
            host: None,
            follow: None,
            request_id: None,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"split_pane""#));
        assert!(json.contains(r#""direction":"horizontal""#));
        assert!(json.contains(r#""place":"second""#));
    }

    #[test]
    fn daemon_message_tab_variants_tagged() {
        let msg = DaemonMessage::TabUpdated { tab: sample_tab() };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"tab_updated""#));
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        let DaemonMessage::TabUpdated { tab } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(tab, sample_tab());
    }

    #[test]
    fn pane_drop_edge_serialization() {
        let cases = [
            (PaneDropEdge::Left, "left"),
            (PaneDropEdge::Right, "right"),
            (PaneDropEdge::Top, "top"),
            (PaneDropEdge::Bottom, "bottom"),
            (PaneDropEdge::Replace, "replace"),
            (PaneDropEdge::OuterLeft, "outer_left"),
            (PaneDropEdge::OuterRight, "outer_right"),
            (PaneDropEdge::OuterTop, "outer_top"),
            (PaneDropEdge::OuterBottom, "outer_bottom"),
        ];
        for (variant, expected) in cases {
            let json = serde_json::to_string(&variant).expect("serialize");
            assert_eq!(json, format!("\"{expected}\""));
        }
    }

    fn sample_preset() -> PresetEntry {
        PresetEntry {
            id: "bug-triage".to_string(),
            name: "Bug triage".to_string(),
            description: Some("Free-form bug prompts".to_string()),
            source_repo_id: "repo-1".to_string(),
            prompt_sources: vec![
                PresetPromptSource::File,
                PresetPromptSource::Folder {
                    relative_path: "docs/plans/open-issues".to_string(),
                },
                PresetPromptSource::Inline,
            ],
            prompt_template: "{prompt}\n\nInvestigate.".to_string(),
            context_footer_lines: vec![FooterLine {
                label: "Client log".to_string(),
                variable: "client_log".to_string(),
            }],
            variables: vec![
                PresetVariable {
                    name: "client_log".to_string(),
                    label: "Client log".to_string(),
                    kind: PresetVariableKind::LiteralPath {
                        path: "${LOCALAPPDATA}/yaat/yaat-client.log".to_string(),
                    },
                    prompt_at_launch: false,
                    default: None,
                    optional: true,
                },
                PresetVariable {
                    name: "minutes".to_string(),
                    label: "Minutes".to_string(),
                    kind: PresetVariableKind::Text,
                    prompt_at_launch: true,
                    default: Some("60".to_string()),
                    optional: true,
                },
                PresetVariable {
                    name: "prod_log".to_string(),
                    label: "Production server log".to_string(),
                    kind: PresetVariableKind::Script {
                        cmd: "pwsh".to_string(),
                        args: vec![
                            "-NoProfile".to_string(),
                            "-File".to_string(),
                            "{repo_root}/tools/fetch-server-logs.ps1".to_string(),
                            "-Minutes".to_string(),
                            "{minutes}".to_string(),
                        ],
                        extract_pattern: Some(r"Saved \d+ lines to (.+?)\s*$".to_string()),
                        timeout_ms: 60_000,
                        skip_if_empty: Some("minutes".to_string()),
                    },
                    prompt_at_launch: false,
                    default: None,
                    optional: true,
                },
            ],
            branch_template: "bug/{date}/{index}".to_string(),
            session_label_template: Some("bug-{index}: {slug}".to_string()),
            default_use_worktree: Some(true),
            agent: Some(AgentSelection {
                agent: claude_id(),
                options: OptionValues::new(),
            }),
            tab_grouping: TabGroupingConfig::NewTab {
                layout: TabLayout::BalancedHorizontal,
                max_panes_per_tab: Some(6),
                tab_name_template: Some("bugs {date}".to_string()),
            },
            injector: InjectorTemplate {
                startup_delay_ms: 6000,
                pre_input: vec![
                    InjectorStep::Write {
                        data_b64: "G1ta".to_string(),
                    },
                    InjectorStep::Delay { ms: 200 },
                ],
                post_input: vec![InjectorStep::Text {
                    content: String::new(),
                    newline: true,
                }],
                verify_mode_marker: None,
            },
            stagger_ms: 3000,
        }
    }

    #[test]
    fn preset_entry_round_trip() {
        let original = sample_preset();
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: PresetEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(original, decoded);
    }

    #[test]
    fn script_variable_kind_tagged() {
        let kind = PresetVariableKind::Script {
            cmd: "pwsh".to_string(),
            args: vec!["-File".to_string(), "x.ps1".to_string()],
            extract_pattern: Some("(\\S+)".to_string()),
            timeout_ms: 30_000,
            skip_if_empty: Some("minutes".to_string()),
        };
        let json = serde_json::to_string(&kind).expect("serialize");
        assert!(json.contains(r#""kind":"script""#));
        let decoded: PresetVariableKind = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, kind);
    }

    #[test]
    fn toggle_variable_kind_tagged() {
        let kind = PresetVariableKind::Toggle {
            value: "${LOCALAPPDATA}/yaat/yaat-client.log".to_string(),
        };
        let json = serde_json::to_string(&kind).expect("serialize");
        assert!(json.contains(r#""kind":"toggle""#));
        let decoded: PresetVariableKind = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, kind);
    }

    #[test]
    fn script_variable_kind_defaults() {
        let json = r#"{"kind":"script","cmd":"echo","args":["hi"]}"#;
        let decoded: PresetVariableKind = serde_json::from_str(json).expect("parse");
        match decoded {
            PresetVariableKind::Script {
                cmd,
                args,
                extract_pattern,
                timeout_ms,
                skip_if_empty,
            } => {
                assert_eq!(cmd, "echo");
                assert_eq!(args, vec!["hi"]);
                assert_eq!(extract_pattern, None);
                assert_eq!(timeout_ms, 60_000);
                assert_eq!(skip_if_empty, None);
            }
            other => panic!("expected Script kind, got {other:?}"),
        }
    }

    #[test]
    fn resolve_preset_scripts_message_tagged() {
        let msg = ClientMessage::ResolvePresetScripts {
            id: "r1".to_string(),
            target: PresetTarget::Repo {
                repo_id: "repo-1".to_string(),
            },
            preset_id: "bug-triage".to_string(),
            variable_values: vec![("minutes".to_string(), "30".to_string())],
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"resolve_preset_scripts""#));
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        let ClientMessage::ResolvePresetScripts { id, preset_id, .. } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(id, "r1");
        assert_eq!(preset_id, "bug-triage");
    }

    #[test]
    fn preset_scripts_resolved_message_tagged() {
        let msg = DaemonMessage::PresetScriptsResolved {
            id: "r1".to_string(),
            values: vec![("prod_log".to_string(), "C:/logs/p.log".to_string())],
            executed_commands: vec![ScriptCommandPreview {
                variable_name: "prod_log".to_string(),
                cmd: "pwsh".to_string(),
                args: vec!["-Minutes".to_string(), "30".to_string()],
            }],
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"preset_scripts_resolved""#));
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        let DaemonMessage::PresetScriptsResolved {
            values,
            executed_commands,
            ..
        } = decoded
        else {
            panic!("wrong variant");
        };
        assert_eq!(values.len(), 1);
        assert_eq!(executed_commands.len(), 1);
        assert_eq!(executed_commands[0].variable_name, "prod_log");
    }

    #[test]
    fn launch_preset_message_carries_job_id() {
        let msg = ClientMessage::LaunchPreset {
            job_id: "preset-job-1".to_string(),
            target: PresetTarget::Repo {
                repo_id: "repo-1".to_string(),
            },
            preset_id: "bug-triage".to_string(),
            source: LaunchPresetSource::Inline {
                prompts: vec!["one".to_string()],
            },
            variable_values: Vec::new(),
            use_worktree_override: None,
            max_panes_per_tab_override: None,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""job_id":"preset-job-1""#));
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        let ClientMessage::LaunchPreset { job_id, .. } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(job_id, "preset-job-1");
    }

    #[test]
    fn github_issues_prompt_source_roundtrips() {
        let src = PresetPromptSource::GithubIssues;
        let json = serde_json::to_string(&src).expect("serialize");
        assert_eq!(json, r#"{"kind":"github_issues"}"#);
        let decoded: PresetPromptSource = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, src);
    }

    #[test]
    fn github_issues_launch_source_roundtrips() {
        let src = LaunchPresetSource::GithubIssues {
            spec: "123-127, 131".to_string(),
        };
        let json = serde_json::to_string(&src).expect("serialize");
        let decoded: LaunchPresetSource = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, src);
    }

    #[test]
    fn launch_preset_message_defaults_legacy_job_id() {
        let json = r#"{
            "type":"launch_preset",
            "target":{"kind":"repo","repo_id":"repo-1"},
            "preset_id":"bug-triage",
            "source":{"kind":"inline","prompts":["one"]},
            "variable_values":[],
            "use_worktree_override":null,
            "max_panes_per_tab_override":null
        }"#;
        let decoded: ClientMessage = serde_json::from_str(json).expect("deserialize");
        let ClientMessage::LaunchPreset { job_id, .. } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(job_id, "");
    }

    #[test]
    fn cancel_preset_launch_message_tagged() {
        let msg = ClientMessage::CancelPresetLaunch {
            job_id: "preset-job-1".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"cancel_preset_launch""#));
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        let ClientMessage::CancelPresetLaunch { job_id } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(job_id, "preset-job-1");
    }

    #[test]
    fn preset_launch_job_updated_message_tagged() {
        let msg = DaemonMessage::PresetLaunchJobUpdated {
            job: PresetLaunchJobSnapshot {
                job_id: "preset-job-1".to_string(),
                preset_id: "bug-triage".to_string(),
                target: PresetTarget::Repo {
                    repo_id: "repo-1".to_string(),
                },
                total: 2,
                launched: 1,
                created_session_ids: vec!["session-1".to_string()],
                created_tab_ids: vec!["tab-1".to_string()],
                status: PresetLaunchJobStatus::Spawning,
                error: None,
                current_tab_id: Some("tab-1".to_string()),
            },
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"preset_launch_job_updated""#));
        assert!(json.contains(r#""status":"spawning""#));
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        let DaemonMessage::PresetLaunchJobUpdated { job } = decoded else {
            panic!("wrong variant");
        };
        assert_eq!(job.job_id, "preset-job-1");
        assert_eq!(job.status, PresetLaunchJobStatus::Spawning);
        assert_eq!(job.created_session_ids, vec!["session-1".to_string()]);
    }

    #[test]
    fn preset_launch_running_scripts_status_tagged() {
        let status = PresetLaunchJobStatus::RunningScripts;
        let json = serde_json::to_string(&status).expect("serialize");
        assert_eq!(json, r#""running_scripts""#);
        let decoded: PresetLaunchJobStatus = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, PresetLaunchJobStatus::RunningScripts);
    }

    #[test]
    fn injector_step_variants_tagged() {
        let steps = vec![
            InjectorStep::Delay { ms: 200 },
            InjectorStep::Write {
                data_b64: "G1ta".to_string(),
            },
            InjectorStep::Text {
                content: "hello".to_string(),
                newline: true,
            },
        ];
        let json = serde_json::to_string(&steps).expect("serialize");
        assert!(json.contains(r#""kind":"delay""#));
        assert!(json.contains(r#""kind":"write""#));
        assert!(json.contains(r#""kind":"text""#));
        let decoded: Vec<InjectorStep> = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(steps, decoded);
    }

    #[test]
    fn preset_target_tagged() {
        let repo = PresetTarget::Repo {
            repo_id: "r1".to_string(),
        };
        let json = serde_json::to_string(&repo).expect("serialize");
        assert!(json.contains(r#""kind":"repo""#));
        assert!(json.contains(r#""repo_id":"r1""#));
    }

    #[test]
    fn preset_entry_omits_optional_fields_when_default() {
        let minimal = r#"{
            "id": "smoke",
            "name": "Smoke",
            "prompt_sources": [{"kind":"inline"}],
            "prompt_template": "{prompt}",
            "branch_template": "tmp/{index}",
            "tab_grouping": {"kind":"none"},
            "injector": {"startup_delay_ms": 0, "pre_input": [], "post_input": []}
        }"#;
        let preset: PresetEntry = serde_json::from_str(minimal).expect("parse minimal preset");
        assert_eq!(preset.id, "smoke");
        assert_eq!(preset.stagger_ms, 3000);
        assert_eq!(preset.variables, Vec::<PresetVariable>::new());
        assert_eq!(preset.context_footer_lines, Vec::<FooterLine>::new());
        assert_eq!(preset.default_use_worktree, None);
        assert_eq!(preset.agent, None);
    }

    #[test]
    fn spawn_request_round_trip_with_injector() {
        let req = SpawnRequest {
            label: Some("test".to_string()),
            target: SpawnTarget::Single {
                repo_id: "r1".to_string(),
                branch_name: "bug/1".to_string(),
                base_branch: None,
                use_worktree: true,
                checkout_strategy: None,
                worktree_reuse: WorktreeReusePolicy::Reuse,
                existing_worktree: None,
            },
            mode: SessionMode::Interactive,
            initial_prompt: None,
            dangerously_skip_permissions: true,
            agent: Some(deepseek_selection()),
            extra_env: vec![],
            extra_args: Vec::new(),
            prompt_injector: Some(PromptInjector {
                steps: vec![
                    InjectorStep::Delay { ms: 6000 },
                    InjectorStep::Write {
                        data_b64: "G1ta".to_string(),
                    },
                    InjectorStep::Text {
                        content: "investigate".to_string(),
                        newline: false,
                    },
                ],
                verify_mode_marker: None,
                startup: InjectorStartup::AgentTui,
            }),
            secret_env_keys: Vec::new(),
            request_id: None,
            resume_conversation: None,
        };
        let json = serde_json::to_string(&req).expect("serialize");
        let decoded: SpawnRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(req, decoded);
    }

    #[test]
    fn injector_startup_defaults_to_agent_tui_and_absorbs_unknown_rules() {
        let old: PromptInjector =
            serde_json::from_str(r#"{"steps":[{"kind":"delay","ms":6000}]}"#).expect("decode");
        assert_eq!(old.startup, InjectorStartup::AgentTui);
        let shell: PromptInjector =
            serde_json::from_str(r#"{"steps":[],"startup":"shell_prompt"}"#).expect("decode");
        assert_eq!(shell.startup, InjectorStartup::ShellPrompt);
        let newer: PromptInjector =
            serde_json::from_str(r#"{"steps":[],"startup":"from_the_future"}"#).expect("decode");
        assert_eq!(newer.startup, InjectorStartup::Unknown);
    }

    #[test]
    fn spawn_request_round_trip_standalone_shell() {
        let req = SpawnRequest {
            label: None,
            target: SpawnTarget::Standalone {
                cwd: Some("X:/scratch".to_string()),
                add_dirs: Vec::new(),
            },
            mode: SessionMode::PlainShell,
            initial_prompt: None,
            dangerously_skip_permissions: false,
            agent: None,
            extra_env: vec![],
            extra_args: Vec::new(),
            secret_env_keys: Vec::new(),
            prompt_injector: None,
            request_id: None,
            resume_conversation: None,
        };
        let json = serde_json::to_string(&req).expect("serialize");
        let decoded: SpawnRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(req, decoded);
        assert!(json.contains(r#""kind":"standalone""#));
        assert!(json.contains(r#""mode":"plain_shell""#));
    }

    /// An interactive Claude spawn request on `DeepSeek`.
    fn claude_spawn_request() -> SpawnRequest {
        SpawnRequest {
            label: None,
            target: SpawnTarget::Single {
                repo_id: "r1".to_string(),
                branch_name: "main".to_string(),
                base_branch: None,
                use_worktree: false,
                checkout_strategy: None,
                worktree_reuse: WorktreeReusePolicy::Reuse,
                existing_worktree: None,
            },
            mode: SessionMode::Interactive,
            initial_prompt: None,
            dangerously_skip_permissions: false,
            agent: Some(deepseek_selection()),
            extra_env: vec![],
            extra_args: Vec::new(),
            secret_env_keys: Vec::new(),
            prompt_injector: None,
            request_id: None,
            resume_conversation: None,
        }
    }

    #[test]
    fn clone_and_duplicate_keep_the_agent_selection() {
        let req = SpawnRequest {
            extra_args: vec!["--debug".to_string()],
            ..claude_spawn_request()
        };
        let config = SpawnConfig::from_request(&req);
        assert_eq!(config.agent, Some(deepseek_selection()));
        assert_eq!(config.extra_args, req.extra_args, "the capture keeps them");
        assert_eq!(config.to_clone_request().agent, Some(deepseek_selection()));
        assert_eq!(config.to_clone_request().extra_args, req.extra_args);
        assert_eq!(
            config
                .to_duplicate_request(Some("wt/brave-lynx".to_string()))
                .agent,
            Some(deepseek_selection())
        );
    }

    #[test]
    fn a_captured_config_drops_the_one_shot_answers() {
        let mut req = claude_spawn_request();
        let SpawnTarget::Single {
            checkout_strategy,
            worktree_reuse,
            ..
        } = &mut req.target
        else {
            panic!("expected a single target");
        };
        *checkout_strategy = Some(CheckoutStrategy::Carry);
        *worktree_reuse = WorktreeReusePolicy::RecreateFromBase;

        let config = SpawnConfig::from_request(&req);
        let SpawnTarget::Single {
            checkout_strategy,
            worktree_reuse,
            ..
        } = &config.target
        else {
            panic!("expected a single target");
        };
        assert_eq!(
            *checkout_strategy, None,
            "the confirmed checkout is one launch's answer"
        );
        assert_eq!(
            *worktree_reuse,
            WorktreeReusePolicy::Reuse,
            "and so is the collision policy"
        );
    }

    fn duplicate_source_config(target: SpawnTarget) -> SpawnConfig {
        SpawnConfig {
            target,
            mode: SessionMode::PlainShell,
            dangerously_skip_permissions: true,
            agent: Some(AgentSelection {
                agent: claude_id(),
                options: option_values(&[("model", text("sonnet-4"))]),
            }),
            extra_env: vec![("RT_TEST".to_string(), "1".to_string())],
            extra_args: vec!["--debug".to_string(), "a b".to_string()],
        }
    }

    fn single_target(branch: &str, use_worktree: bool) -> SpawnTarget {
        SpawnTarget::Single {
            repo_id: "r1".to_string(),
            branch_name: branch.to_string(),
            base_branch: Some("main".to_string()),
            use_worktree,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        }
    }

    /// A worktree single target bound to an existing directory — the shape a
    /// session launched into a worktree by path persists.
    fn pinned_single_target(branch: &str, pin: &str) -> SpawnTarget {
        SpawnTarget::Single {
            repo_id: "r1".to_string(),
            branch_name: branch.to_string(),
            base_branch: Some("main".to_string()),
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktree: Some(pin.to_string()),
        }
    }

    #[test]
    fn duplicate_request_renames_a_worktree_single() {
        let config = duplicate_source_config(single_target("wt/sleepy-otter", true));
        let req = config.to_duplicate_request(Some("wt/brave-lynx".to_string()));

        match req.target {
            SpawnTarget::Single {
                ref branch_name,
                worktree_reuse,
                use_worktree,
                ..
            } => {
                assert_eq!(branch_name, "wt/brave-lynx");
                assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
                assert!(use_worktree);
            }
            other => panic!("expected a single target, got {other:?}"),
        }
        // Everything that isn't the branch or the collision policy is the
        // verbatim clone.
        assert_eq!(req.mode, config.mode);
        assert_eq!(req.agent, config.agent);
        assert_eq!(req.extra_env, config.extra_env);
        assert_eq!(req.extra_args, config.extra_args);
        assert!(req.dangerously_skip_permissions);
        assert_eq!(req.label, None);
        assert_eq!(req.initial_prompt, None);
        assert_eq!(
            config.target.suggest_target(),
            Some(SuggestTarget::Repo {
                repo_id: "r1".to_string()
            })
        );
    }

    #[test]
    fn duplicate_request_renames_a_worktree_workspace() {
        let config = duplicate_source_config(SpawnTarget::Workspace {
            workspace_id: "ws1".to_string(),
            branch_name: "wt/sleepy-otter".to_string(),
            base_branch: None,
            use_worktree: true,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktrees: Vec::new(),
        });
        let req = config.to_duplicate_request(Some("wt/kind-gecko".to_string()));

        match req.target {
            SpawnTarget::Workspace {
                ref branch_name,
                worktree_reuse,
                ..
            } => {
                assert_eq!(branch_name, "wt/kind-gecko");
                assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
            }
            other => panic!("expected a workspace target, got {other:?}"),
        }
        assert_eq!(
            config.target.suggest_target(),
            Some(SuggestTarget::Workspace {
                workspace_id: "ws1".to_string()
            })
        );
    }

    #[test]
    fn duplicate_request_keeps_an_in_place_branch() {
        let config = duplicate_source_config(single_target("main", false));
        let req = config.to_duplicate_request(Some("wt/witty-hawk".to_string()));

        match req.target {
            SpawnTarget::Single {
                ref branch_name,
                worktree_reuse,
                use_worktree,
                ..
            } => {
                assert_eq!(
                    branch_name, "main",
                    "an in-place duplicate stays on its branch"
                );
                assert_eq!(worktree_reuse, WorktreeReusePolicy::Reuse);
                assert!(!use_worktree);
            }
            other => panic!("expected a single target, got {other:?}"),
        }
        assert_eq!(
            req.target, config.target,
            "an in-place duplicate clones its target verbatim"
        );
    }

    #[test]
    fn duplicate_request_leaves_a_standalone_shell_alone() {
        let config = duplicate_source_config(SpawnTarget::Standalone {
            cwd: Some("X:/scratch".to_string()),
            add_dirs: Vec::new(),
        });
        let req = config.to_duplicate_request(Some("wt/quick-fox".to_string()));

        assert_eq!(req.target, config.target);
        assert_eq!(req, config.to_clone_request());
        assert_eq!(config.target.suggest_target(), None);
    }

    #[test]
    fn duplicate_request_without_a_fresh_name_is_the_plain_clone() {
        let config = duplicate_source_config(pinned_single_target(
            "wt/sleepy-otter",
            "X:/worktrees/pinned-otter",
        ));
        let req = config.to_duplicate_request(None);

        match req.target {
            SpawnTarget::Single {
                ref branch_name,
                worktree_reuse,
                ref existing_worktree,
                ..
            } => {
                assert_eq!(branch_name, "wt/sleepy-otter");
                assert_eq!(worktree_reuse, WorktreeReusePolicy::Reuse);
                assert_eq!(
                    existing_worktree.as_deref(),
                    Some("X:/worktrees/pinned-otter"),
                    "no fresh name means no substitution: resume replays the pin"
                );
            }
            other => panic!("expected a single target, got {other:?}"),
        }
        assert_eq!(req, config.to_clone_request());
    }

    #[test]
    fn duplicate_request_drops_a_single_pin() {
        let config = duplicate_source_config(pinned_single_target(
            "wt/sleepy-otter",
            "X:/worktrees/pinned-otter",
        ));
        match &config.target {
            SpawnTarget::Single {
                existing_worktree, ..
            } => assert!(existing_worktree.is_some(), "the source is pinned"),
            other => panic!("expected a single target, got {other:?}"),
        }

        let req = config.to_duplicate_request(Some("wt/brave-lynx".to_string()));

        match req.target {
            SpawnTarget::Single {
                ref branch_name,
                worktree_reuse,
                ref existing_worktree,
                ..
            } => {
                assert_eq!(branch_name, "wt/brave-lynx");
                assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
                assert_eq!(
                    existing_worktree.as_deref(),
                    None,
                    "a duplicate never runs in the source's pinned directory"
                );
            }
            other => panic!("expected a single target, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_request_drops_workspace_pins() {
        let config = duplicate_source_config(SpawnTarget::Workspace {
            workspace_id: "ws1".to_string(),
            branch_name: "wt/sleepy-otter".to_string(),
            base_branch: None,
            use_worktree: true,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktrees: vec![
                PinnedMemberWorktree {
                    repo_id: "r1".to_string(),
                    path: "X:/worktrees/pinned-otter/r1".to_string(),
                },
                PinnedMemberWorktree {
                    repo_id: "r2".to_string(),
                    path: "X:/worktrees/pinned-otter/r2".to_string(),
                },
            ],
        });
        match &config.target {
            SpawnTarget::Workspace {
                existing_worktrees, ..
            } => assert_eq!(existing_worktrees.len(), 2, "the source is pinned"),
            other => panic!("expected a workspace target, got {other:?}"),
        }

        let req = config.to_duplicate_request(Some("wt/kind-gecko".to_string()));

        match req.target {
            SpawnTarget::Workspace {
                ref branch_name,
                worktree_reuse,
                ref existing_worktrees,
                ..
            } => {
                assert_eq!(branch_name, "wt/kind-gecko");
                assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
                assert_eq!(
                    existing_worktrees,
                    &Vec::new(),
                    "every member of a duplicate gets its own directory"
                );
            }
            other => panic!("expected a workspace target, got {other:?}"),
        }
    }

    #[test]
    fn a_duplicate_of_a_stored_carry_config_asks_about_the_checkout_again() {
        for stored in [CheckoutStrategy::Carry, CheckoutStrategy::Stash] {
            let mut config = duplicate_source_config(single_target("main", false));
            let SpawnTarget::Single {
                checkout_strategy, ..
            } = &mut config.target
            else {
                panic!("expected a single target");
            };
            *checkout_strategy = Some(stored);

            let req = config.to_duplicate_request(None);

            match req.target {
                SpawnTarget::Single {
                    checkout_strategy, ..
                } => assert_eq!(
                    checkout_strategy, None,
                    "a {stored:?} answer stored by an older build is for one launch"
                ),
                other => panic!("expected a single target, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_duplicate_of_a_stored_recreate_config_reuses() {
        let mut config = duplicate_source_config(single_target("wt/sleepy-otter", true));
        let SpawnTarget::Single { worktree_reuse, .. } = &mut config.target else {
            panic!("expected a single target");
        };
        *worktree_reuse = WorktreeReusePolicy::RecreateFromBase;
        match config.to_duplicate_request(None).target {
            SpawnTarget::Single { worktree_reuse, .. } => assert_eq!(
                worktree_reuse,
                WorktreeReusePolicy::Reuse,
                "a stored collision answer is not a duplicate's to replay"
            ),
            other => panic!("expected a single target, got {other:?}"),
        }

        let config = duplicate_source_config(SpawnTarget::Workspace {
            workspace_id: "ws1".to_string(),
            branch_name: "wt/sleepy-otter".to_string(),
            base_branch: None,
            use_worktree: true,
            worktree_reuse: WorktreeReusePolicy::RecreateFromBase,
            existing_worktrees: Vec::new(),
        });
        match config.to_duplicate_request(None).target {
            SpawnTarget::Workspace { worktree_reuse, .. } => {
                assert_eq!(worktree_reuse, WorktreeReusePolicy::Reuse);
            }
            other => panic!("expected a workspace target, got {other:?}"),
        }
        match &config.target {
            SpawnTarget::Workspace { worktree_reuse, .. } => assert_eq!(
                *worktree_reuse,
                WorktreeReusePolicy::RecreateFromBase,
                "the stored config itself still holds the answer it was saved with"
            ),
            other => panic!("expected a workspace target, got {other:?}"),
        }
    }

    /// A registered repo `id` whose folder is a git repository, or a plain
    /// folder when `is_git` is false.
    fn replay_repo(id: &str, is_git: bool) -> RepoEntry {
        RepoEntry {
            id: id.to_string(),
            name: id.to_string(),
            path: format!("X:/dev/{id}"),
            default_branch: None,
            default_use_worktree: true,
            is_git,
            appearance: AppearanceOverrides::default(),
            last_agent: None,
            last_spawn_config: None,
        }
    }

    #[test]
    fn a_worktree_replay_takes_the_fresh_branch() {
        let config = duplicate_source_config(single_target("wt/sleepy-otter", true));
        let req = config.to_replay_request(&[replay_repo("r1", true)], Some("b2".to_string()));
        assert_eq!(req.extra_args, config.extra_args, "a replay keeps them");
        match req.target {
            SpawnTarget::Single {
                branch_name,
                use_worktree,
                ..
            } => {
                assert_eq!(branch_name, "b2");
                assert!(use_worktree);
            }
            other => panic!("expected a single target, got {other:?}"),
        }
    }

    #[test]
    fn a_replay_of_a_plain_folder_runs_in_place() {
        let config = duplicate_source_config(pinned_single_target("wt/sleepy-otter", "wt/pin"));
        let req = config.to_replay_request(&[replay_repo("r1", false)], None);
        match req.target {
            SpawnTarget::Single {
                branch_name,
                base_branch,
                use_worktree,
                existing_worktree,
                ..
            } => {
                assert_eq!(branch_name, "");
                assert_eq!(base_branch, None);
                assert!(!use_worktree);
                assert_eq!(existing_worktree, None);
            }
            other => panic!("expected a single target, got {other:?}"),
        }
    }

    #[test]
    fn an_in_place_replay_asks_no_branch_name() {
        let config = duplicate_source_config(single_target("main", false));
        assert_eq!(
            config.replay_suggest_target(&[replay_repo("r1", true)]),
            None,
            "an in-place launch runs on the branch it was saved with"
        );
    }

    #[test]
    fn a_worktree_replay_of_a_workspace_asks_about_it() {
        let config = duplicate_source_config(SpawnTarget::Workspace {
            workspace_id: "ws1".to_string(),
            branch_name: "wt/sleepy-otter".to_string(),
            base_branch: None,
            use_worktree: true,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktrees: Vec::new(),
        });
        assert_eq!(
            config.replay_suggest_target(&[]),
            Some(SuggestTarget::Workspace {
                workspace_id: "ws1".to_string(),
            })
        );
    }

    #[test]
    fn a_worktree_replay_of_a_plain_folder_asks_no_branch_name() {
        let config = duplicate_source_config(single_target("wt/sleepy-otter", true));
        assert_eq!(
            config.replay_suggest_target(&[replay_repo("r1", false)]),
            None,
            "a plain folder runs in place whatever the stored config says"
        );
    }

    #[test]
    fn repo_entry_decodes_without_last_agent() {
        // Existing state.json files lack `last_agent`; serde default must
        // produce `None` so the daemon can load them after the version bump.
        let legacy = r#"{
            "id": "r1",
            "name": "yaat",
            "path": "X:/dev/yaat",
            "default_branch": "main"
        }"#;
        let repo: RepoEntry = serde_json::from_str(legacy).expect("parse legacy repo");
        assert_eq!(repo.last_agent, None);
        assert!(repo.default_use_worktree, "default_use_worktree default");
        assert!(repo.is_git, "an entry without is_git reads as a git repo");
        assert!(repo.last_spawn_config.is_none());
    }

    #[test]
    fn workspace_entry_decodes_without_last_spawn_config() {
        // Existing state.json workspace entries lack `last_spawn_config`;
        // serde default must produce `None` so legacy state files still load.
        let legacy = r#"{
            "id": "ws1",
            "name": "fullstack",
            "member_repo_ids": ["r1","r2"]
        }"#;
        let ws: WorkspaceEntry = serde_json::from_str(legacy).expect("parse legacy workspace");
        assert!(ws.last_spawn_config.is_none());
        assert!(ws.linked_vscode_workspace.is_none());
        assert!(ws.default_use_worktree);
    }

    #[test]
    fn tab_entry_legacy_grid_field_migrates_to_content_grid() {
        // Old state.json files (pre-PROTOCOL_VERSION 8) wrote `grid` at the
        // top level. The custom Deserialize impl must keep loading those.
        let legacy = r#"{
            "id": "tab-1",
            "name": "Main",
            "grid": {"kind":"pane","pane_id":"p1","session_id":"s1"},
            "created_at": "2024-01-01T00:00:00Z"
        }"#;
        let tab: TabEntry = serde_json::from_str(legacy).expect("parse legacy");
        let TabContent::Grid { grid } = &tab.content else {
            panic!("expected grid variant");
        };
        match grid {
            GridNode::Pane {
                pane_id,
                session_id,
                ..
            } => {
                assert_eq!(pane_id, "p1");
                assert_eq!(session_id.as_deref(), Some("s1"));
            }
            GridNode::Split { .. } => panic!("expected pane"),
        }
    }

    #[test]
    fn tab_entry_modern_content_field_loads_directly() {
        let modern = r#"{
            "id": "tab-2",
            "name": "Modern",
            "content": {"kind":"grid","grid":{"kind":"pane","pane_id":"px","session_id":null}},
            "created_at": "2024-01-01T00:00:00Z"
        }"#;
        let tab: TabEntry = serde_json::from_str(modern).expect("parse modern");
        let TabContent::Grid { grid } = &tab.content else {
            panic!("expected grid variant");
        };
        assert!(matches!(grid, GridNode::Pane { pane_id, .. } if pane_id == "px"));
    }

    #[test]
    fn a_viewer_tab_round_trips() {
        let tab = TabEntry {
            id: "tab-v".to_string(),
            name: "a.md".to_string(),
            content: TabContent::Viewer {
                path: "C:\\notes\\a.md".to_string(),
            },
            created_at: Utc::now(),
            picked_layout: None,
        };
        let json = serde_json::to_string(&tab).expect("serialize");
        assert!(json.contains(r#""kind":"viewer""#), "{json}");
        let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, tab);
        assert!(back.grid().is_none(), "a viewer tab has no grid");
        assert!(back.grid_mut().is_none(), "a viewer tab has no grid");

        let open = ClientMessage::OpenViewerTab {
            id: "open-1".to_string(),
            path: "C:\\notes\\a.md".to_string(),
        };
        let json = serde_json::to_string(&open).expect("serialize");
        assert!(json.contains(r#""type":"open_viewer_tab""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::OpenViewerTab { id, path } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");
        assert_eq!(path, "C:\\notes\\a.md");

        let opened = DaemonMessage::ViewerTabOpened {
            id: "open-1".to_string(),
            tab_id: "tab-v".to_string(),
        };
        let json = serde_json::to_string(&opened).expect("serialize");
        assert!(json.contains(r#""type":"viewer_tab_opened""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::ViewerTabOpened { id, tab_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-1");
        assert_eq!(tab_id, "tab-v");
    }

    fn file_source() -> FollowSource {
        FollowSource::File {
            session_id: "s1".to_string(),
            path: "logs/build.log".to_string(),
        }
    }

    #[test]
    fn a_follow_tab_round_trips_with_and_without_a_host() {
        for host in [None, Some("ssh:devbox".to_string())] {
            let tab = TabEntry {
                id: "tab-f".to_string(),
                name: "build.log".to_string(),
                content: TabContent::Follow {
                    source: file_source(),
                    host: host.clone(),
                },
                created_at: Utc::now(),
                picked_layout: None,
            };
            let json = serde_json::to_string(&tab).expect("serialize");
            assert!(json.contains(r#""kind":"follow""#), "{json}");
            assert!(json.contains(r#""source":{"kind":"file""#), "{json}");
            assert_eq!(json.contains(r#""host""#), host.is_some(), "{json}");
            let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
            assert_eq!(back, tab);
            assert!(back.grid().is_none(), "a follow tab has no grid");
            assert!(back.grid_mut().is_none(), "a follow tab has no grid");
        }
    }

    #[test]
    fn a_follow_source_this_build_does_not_know_decodes_as_unknown() {
        let json = r#"{"type":"tab_updated","tab":{"id":"tab-f","name":"gate","content":{"kind":"follow","source":{"kind":"gate_run","run_id":"r1"},"host":"ssh:devbox"},"created_at":"2026-01-01T00:00:00Z"}}"#;
        let msg: DaemonMessage = serde_json::from_str(json).expect("the message still decodes");
        let DaemonMessage::TabUpdated { tab } = msg else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(
            tab.content,
            TabContent::Follow {
                source: FollowSource::Unknown,
                host: Some("ssh:devbox".to_string()),
            }
        );
    }

    #[test]
    fn open_follow_tab_and_follow_tab_opened_round_trip() {
        let open = ClientMessage::OpenFollowTab {
            id: "open-f".to_string(),
            source: file_source(),
            host: Some("ssh:devbox".to_string()),
        };
        let json = serde_json::to_string(&open).expect("serialize");
        assert!(json.contains(r#""type":"open_follow_tab""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::OpenFollowTab { id, source, host } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-f");
        assert_eq!(source, file_source());
        assert_eq!(host.as_deref(), Some("ssh:devbox"));

        let opened = DaemonMessage::FollowTabOpened {
            id: "open-f".to_string(),
            tab_id: "tab-f".to_string(),
        };
        let json = serde_json::to_string(&opened).expect("serialize");
        assert!(json.contains(r#""type":"follow_tab_opened""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::FollowTabOpened { id, tab_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(id, "open-f");
        assert_eq!(tab_id, "tab-f");
    }

    #[test]
    fn tab_entry_missing_both_fields_errors() {
        let bad = r#"{"id":"x","name":"x","created_at":"2024-01-01T00:00:00Z"}"#;
        let res: Result<TabEntry, _> = serde_json::from_str(bad);
        assert!(res.is_err());
    }

    #[test]
    fn hello_decodes_with_scalar_only() {
        // A v15-era client predates `protocol_versions`. Its Hello carries
        // only the scalar; `#[serde(default)]` on the new vec keeps the
        // message decodable by post-Phase-A daemons.
        let legacy = r#"{
            "type": "hello",
            "protocol_version": 15,
            "auth_token": "abc"
        }"#;
        let parsed: ClientMessage = serde_json::from_str(legacy).expect("parse legacy hello");
        match parsed {
            ClientMessage::Hello {
                protocol_version,
                protocol_versions,
                auth_token,
                ..
            } => {
                assert_eq!(protocol_version, 15);
                assert_eq!(protocol_versions, Vec::<u32>::new());
                assert_eq!(auth_token, "abc");
            }
            _ => panic!("expected Hello"),
        }
    }

    #[test]
    fn hello_decodes_with_range_field() {
        let new_shape = r#"{
            "type": "hello",
            "protocol_version": 16,
            "protocol_versions": [16, 15],
            "auth_token": "abc"
        }"#;
        let parsed: ClientMessage = serde_json::from_str(new_shape).expect("parse new hello");
        match parsed {
            ClientMessage::Hello {
                protocol_version,
                protocol_versions,
                ..
            } => {
                assert_eq!(protocol_version, 16);
                assert_eq!(protocol_versions, vec![16, 15]);
            }
            _ => panic!("expected Hello"),
        }
    }

    #[test]
    fn welcome_decodes_with_scalar_only() {
        // A v15-era daemon sends Welcome without `supported_versions`. The
        // new client still decodes it via `#[serde(default)]`.
        let legacy = r#"{"type":"welcome","protocol_version":15}"#;
        let parsed: DaemonMessage = serde_json::from_str(legacy).expect("parse legacy welcome");
        match parsed {
            DaemonMessage::Welcome {
                protocol_version,
                supported_versions,
                ..
            } => {
                assert_eq!(protocol_version, 15);
                assert_eq!(supported_versions, Vec::<u32>::new());
            }
            _ => panic!("expected Welcome"),
        }
    }

    #[test]
    fn inbound_client_message_known_passes_through() {
        let json = r#"{"type":"list_repos"}"#;
        let parsed = InboundClientMessage::from_json_str(json).expect("parse");
        let InboundClientMessage::Known(ClientMessage::ListRepos) = parsed else {
            panic!("expected Known(ListRepos), got {parsed:?}");
        };
    }

    #[test]
    fn inbound_client_message_unknown_tag_captures_payload() {
        // A future v(N+1) message type that the current daemon has never
        // seen. The wrapper preserves the type_tag and the raw JSON so
        // diagnostics can log what got ignored.
        let json = r#"{"type":"future_only_message","new_field":42}"#;
        let parsed = InboundClientMessage::from_json_str(json).expect("parse");
        let InboundClientMessage::Unknown { type_tag, raw } = parsed else {
            panic!("expected Unknown, got {parsed:?}");
        };
        assert_eq!(type_tag, "future_only_message");
        assert_eq!(
            raw.get("new_field").and_then(serde_json::Value::as_i64),
            Some(42)
        );
    }

    #[test]
    fn inbound_client_message_missing_type_field_captures_marker() {
        let json = r#"{"some_field":"value"}"#;
        let parsed = InboundClientMessage::from_json_str(json).expect("parse");
        let InboundClientMessage::Unknown { type_tag, .. } = parsed else {
            panic!("expected Unknown");
        };
        assert_eq!(type_tag, "<missing-type>");
    }

    #[test]
    fn inbound_client_message_invalid_json_errors() {
        let res = InboundClientMessage::from_json_str("not json");
        assert!(res.is_err());
    }

    #[test]
    fn inbound_daemon_message_unknown_tag_captures_payload() {
        let json = r#"{"type":"future_only_broadcast","detail":"hi"}"#;
        let parsed = InboundDaemonMessage::from_json_str(json).expect("parse");
        let InboundDaemonMessage::Unknown { type_tag, .. } = parsed else {
            panic!("expected Unknown");
        };
        assert_eq!(type_tag, "future_only_broadcast");
    }

    fn gate_time(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .expect("an RFC 3339 time")
            .with_timezone(&Utc)
    }

    fn gate_claim(pid: u32) -> GateClaim {
        GateClaim {
            pid: Some(pid),
            started: Some(gate_time("2026-11-05T09:58:00Z")),
            cwd: Some(r"X:\dev\repo".to_owned()),
            command: Some("cargo nextest run".to_owned()),
            log: Some(r"X:\dev\repo\.tmp\test.log".to_owned()),
            timeout_seconds: Some(600.0),
            command_key: Some("cargo nextest run".to_owned()),
            repo: Some("repo".to_owned()),
        }
    }

    fn gate_slot(index: u32, state: GateSlotState) -> GateSlot {
        GateSlot {
            index,
            name: format!("gate-slot-{index}"),
            state,
            claim: None,
            stale: None,
            processes: 0,
            last_line: None,
            critical: false,
            extra: Some(false),
        }
    }

    fn gate_waiting(pid: u32) -> GateWaiting {
        GateWaiting {
            pid,
            since: Some(gate_time("2026-11-05T09:59:30Z")),
            cwd: Some(r"X:\dev\other".to_owned()),
            command_line: "gate.exe run -- cargo build".to_owned(),
            command_key: Some("cargo build".to_owned()),
            repo: Some("other".to_owned()),
        }
    }

    /// A state with every part filled: both pools, a busy slot with a claim,
    /// a held slot, a free slot with a stale claim, an extra slot, a queue
    /// ticket, a waiting gate, a critical holder, a remote pool, a builder
    /// pool and a covered run.
    fn gate_full_state() -> GateState {
        let busy = GateSlot {
            claim: Some(gate_claim(4100)),
            processes: 3,
            last_line: Some("Compiling protocol".to_owned()),
            ..gate_slot(0, GateSlotState::Busy)
        };
        let held = GateSlot {
            critical: true,
            ..gate_slot(1, GateSlotState::Held)
        };
        let free_with_stale = GateSlot {
            stale: Some(gate_claim(4000)),
            ..gate_slot(2, GateSlotState::Free)
        };
        let extra = GateSlot {
            claim: Some(gate_claim(4200)),
            extra: Some(true),
            ..gate_slot(3, GateSlotState::Busy)
        };
        GateState {
            now: Some(gate_time("2026-11-05T10:00:00Z")),
            machine: "BOX".to_owned(),
            processors: 16,
            critical: Some(GateCriticalState {
                holder: Some(GateSlot {
                    claim: Some(gate_claim(4500)),
                    extra: None,
                    ..gate_slot(0, GateSlotState::Busy)
                }),
                waiting: vec![gate_waiting(4600)],
            }),
            queue: vec![GateQueueTicket {
                kind: "heavy".to_owned(),
                holds: false,
                remote: true,
                pool: Some("1a2b3c4d".to_owned()),
                pinned: true,
                pid: 4300,
                arrived: Some(gate_time("2026-11-05T09:59:30Z")),
                age_seconds: 30.0,
                cwd: Some(r"X:\dev\other".to_owned()),
                command_line: Some("gate.exe run -- cargo build".to_owned()),
                reason: Some("release build".to_owned()),
                expected: Some(GateExpected {
                    p50: Some(42.0),
                    p90: Some(90.5),
                    n: Some(12),
                    key: Some("cargo build".to_owned()),
                }),
                command_key: Some("cargo build".to_owned()),
                repo: Some("other".to_owned()),
            }],
            pools: vec![
                GatePool {
                    kind: GateSlotKind::Heavy,
                    count: 3,
                    default: 4,
                    set: Some(3),
                    problem: None,
                    slots: vec![busy, held, free_with_stale, extra],
                    waiting: vec![gate_waiting(4300)],
                },
                GatePool {
                    kind: GateSlotKind::Light,
                    count: 1,
                    default: 8,
                    set: None,
                    problem: Some("slot-counts.json: light is not a number".to_owned()),
                    slots: vec![gate_slot(0, GateSlotState::Free)],
                    waiting: Vec::new(),
                },
            ],
            remote: Some(GateRemotePool {
                count: 1,
                problem: None,
                slots: vec![gate_slot(0, GateSlotState::Free)],
            }),
            builders: vec![GateBuilderPool {
                id: "1a2b3c4d".to_owned(),
                name: Some("builder@mac-mini".to_owned()),
                host: Some("builder@mac-mini".to_owned()),
                os: Some("macos".to_owned()),
                count: 2,
                problem: None,
                routed: true,
                slots: vec![gate_slot(0, GateSlotState::Free)],
            }],
            covered: vec![GateCoveredRun {
                pid: 4700,
                start: Some(gate_time("2026-11-05T09:59:50Z")),
                parent_pid: 4100,
                command: "cargo fmt --all --check".to_owned(),
                cwd: r"X:\dev\repo".to_owned(),
                since: Some(gate_time("2026-11-05T09:59:51Z")),
            }],
        }
    }

    #[test]
    fn gate_state_round_trips() {
        let msg = DaemonMessage::GateState {
            state: Some(Box::new(gate_full_state())),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.starts_with(r#"{"type":"gate_state""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(&back, DaemonMessage::GateState { state: Some(s) } if **s == gate_full_state()),
            "{back:?}"
        );
    }

    #[test]
    fn gate_state_none_round_trips() {
        let msg = DaemonMessage::GateState { state: None };
        let json = serde_json::to_string(&msg).expect("serializes");
        for json in [json.as_str(), r#"{"type":"gate_state"}"#] {
            let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(&back, DaemonMessage::GateState { state: None }),
                "{json}: {back:?}"
            );
        }
    }

    fn dispatch_run_full() -> DispatchRunSnapshot {
        DispatchRunSnapshot {
            run_id: "9f2c1e".to_owned(),
            title: "Add the dispatch-run types".to_owned(),
            backend: "native".to_owned(),
            tier: Some(2),
            worktree: "X:/dev/repo".to_owned(),
            main_checkout: Some("X:/dev/repo-main".to_owned()),
            run_dir: "X:/dev/repo/.tmp/dispatch/9f2c1e".to_owned(),
            started_at: gate_time("2026-11-11T09:00:00Z"),
            status: DispatchRunStatus::Working,
            metrics: SessionMetrics {
                input_tokens: 1200,
                output_tokens: 340,
                cost_usd: 0.42,
                last_activity_at: Some(gate_time("2026-11-11T09:10:00Z")),
            },
            recent_actions: vec!["read crates/protocol/src/lib.rs".to_owned()],
            agent_session_id: Some("conv-a".to_owned()),
            session_id: Some("sess-b".to_owned()),
            resumed_from: Some("conv-c".to_owned()),
            auto_resume: true,
            subagents: Vec::new(),
        }
    }

    #[test]
    fn dispatch_run_messages_round_trip() {
        let runs = DaemonMessage::DispatchRuns {
            runs: vec![dispatch_run_full()],
        };
        let json = serde_json::to_string(&runs).expect("serializes");
        assert!(json.starts_with(r#"{"type":"dispatch_runs""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(&back, DaemonMessage::DispatchRuns { runs } if runs == &vec![dispatch_run_full()]),
            "{back:?}"
        );

        let updated = DaemonMessage::DispatchRunUpdated {
            run: dispatch_run_full(),
        };
        let json = serde_json::to_string(&updated).expect("serializes");
        assert!(
            json.starts_with(r#"{"type":"dispatch_run_updated""#),
            "{json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(&back, DaemonMessage::DispatchRunUpdated { run } if run == &dispatch_run_full()),
            "{back:?}"
        );

        let removed = DaemonMessage::DispatchRunRemoved {
            run_id: "9f2c1e".to_owned(),
        };
        let json = serde_json::to_string(&removed).expect("serializes");
        assert!(
            json.starts_with(r#"{"type":"dispatch_run_removed""#),
            "{json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(&back, DaemonMessage::DispatchRunRemoved { run_id } if run_id == "9f2c1e"),
            "{back:?}"
        );
    }

    #[test]
    fn dispatch_run_status_unknown_decodes_as_unknown() {
        let status: DispatchRunStatus = serde_json::from_str(r#""paused""#).expect("decodes");
        assert_eq!(status, DispatchRunStatus::Unknown);
    }

    #[test]
    fn dispatch_run_snapshot_decodes_without_defaulted_fields() {
        let json = r#"{"run_id":"9f2c1e","title":"T","backend":"native",
            "worktree":"X:/dev/repo","run_dir":"X:/dev/repo/.tmp/dispatch/9f2c1e",
            "started_at":"2026-11-11T09:00:00Z","status":"working"}"#;
        let run: DispatchRunSnapshot = serde_json::from_str(json).expect("decodes");
        assert_eq!(run.tier, None);
        assert_eq!(run.main_checkout, None);
        assert_eq!(run.metrics, SessionMetrics::default());
        assert_eq!(run.recent_actions, Vec::<String>::new());
        assert_eq!(run.agent_session_id, None);
        assert_eq!(run.session_id, None);
        assert_eq!(run.resumed_from, None);
        assert!(!run.auto_resume);
        assert_eq!(run.subagents, Vec::<SubagentSnapshot>::new());
        assert_eq!(run.status, DispatchRunStatus::Working);
        assert_eq!(run.started_at, gate_time("2026-11-11T09:00:00Z"));
    }

    #[test]
    fn dispatch_run_snapshot_carries_its_subagents() {
        let run = DispatchRunSnapshot {
            run_id: "9f2c1e".to_owned(),
            title: "T".to_owned(),
            backend: "native".to_owned(),
            tier: None,
            worktree: "X:/dev/repo".to_owned(),
            main_checkout: None,
            run_dir: "X:/dev/repo/.tmp/dispatch/9f2c1e".to_owned(),
            started_at: gate_time("2026-11-11T09:00:00Z"),
            status: DispatchRunStatus::Working,
            metrics: SessionMetrics::default(),
            recent_actions: Vec::new(),
            agent_session_id: None,
            session_id: None,
            resumed_from: None,
            auto_resume: false,
            subagents: vec![SubagentSnapshot {
                agent_id: "a1".to_owned(),
                depth: 1,
                state: AgentState::Running,
                ..SubagentSnapshot::default()
            }],
        };
        let json = serde_json::to_string(&run).expect("serializes");
        let back: DispatchRunSnapshot = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, run);

        let bare = DispatchRunSnapshot {
            subagents: Vec::new(),
            ..run
        };
        let json = serde_json::to_string(&bare).expect("serializes");
        assert!(
            !json.contains("subagents"),
            "an empty list is omitted: {json}"
        );
    }

    #[test]
    fn stop_dispatch_run_round_trips() {
        let stop = ClientMessage::StopDispatchRun {
            run_id: "9f2c1e".to_owned(),
            request_id: Some("req-7".to_owned()),
        };
        let json = serde_json::to_string(&stop).expect("serializes");
        assert!(json.starts_with(r#"{"type":"stop_dispatch_run""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(
                &back,
                ClientMessage::StopDispatchRun { run_id, request_id: Some(id) }
                    if run_id == "9f2c1e" && id == "req-7"
            ),
            "{back:?}"
        );

        let bare: ClientMessage =
            serde_json::from_str(r#"{"type":"stop_dispatch_run","run_id":"9f2c1e"}"#)
                .expect("decodes without a request id");
        assert!(
            matches!(
                &bare,
                ClientMessage::StopDispatchRun { run_id, request_id: None } if run_id == "9f2c1e"
            ),
            "{bare:?}"
        );
    }

    #[test]
    fn gate_unknown_enum_values_decode_in_place() {
        let json = r#"{"type":"gate_state","state":{"machine":"BOX","processors":8,
            "pools":[{"kind":"medium","count":2,"slots":[{"index":0,"state":"parked","name":"gate-slot-0"}]}]}}"#;
        let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
        let DaemonMessage::GateState { state: Some(state) } = back else {
            panic!("expected a gate state: {back:?}");
        };
        assert_eq!(state.machine, "BOX");
        assert_eq!(state.processors, 8);
        let pool = state.pools.first().expect("a pool");
        assert_eq!(pool.kind, GateSlotKind::Unknown);
        assert_eq!(pool.count, 2);
        let slot = pool.slots.first().expect("a slot");
        assert_eq!(slot.state, GateSlotState::Unknown);
        assert_eq!(slot.name, "gate-slot-0");

        let run: GateHistoryRun =
            serde_json::from_str(r#"{"kind":"heavy","pid":7,"state":"paused"}"#).expect("decodes");
        assert_eq!(run.state, GateRunState::Unknown);
        assert_eq!(run.pid, 7);
    }

    #[test]
    fn gate_missing_optional_fields_default() {
        let slot: GateSlot =
            serde_json::from_str(r#"{"index":2,"state":"free"}"#).expect("decodes");
        assert_eq!(
            slot,
            GateSlot {
                index: 2,
                name: String::new(),
                state: GateSlotState::Free,
                claim: None,
                stale: None,
                processes: 0,
                last_line: None,
                critical: false,
                extra: None,
            }
        );
        let claim: GateClaim = serde_json::from_str("{}").expect("decodes");
        assert_eq!(
            claim,
            GateClaim {
                pid: None,
                started: None,
                cwd: None,
                command: None,
                log: None,
                timeout_seconds: None,
                command_key: None,
                repo: None,
            }
        );
        let claim: GateClaim = serde_json::from_str(r#"{"pid":5,"surprise":true}"#)
            .expect("an unknown field is ignored");
        assert_eq!(claim.pid, Some(5));
        let state: GateState = serde_json::from_str("{}").expect("decodes");
        assert_eq!(state.now, None);
        assert_eq!(state.critical, None);
        assert!(
            state.pools.is_empty() && state.queue.is_empty(),
            "{state:?}"
        );
    }

    /// A live entry's command key and repo survive a round trip, and an
    /// entry an older daemon wrote without them decodes with both `None`.
    #[test]
    fn gate_live_entries_carry_a_command_key_and_repo_or_none() {
        let claim = gate_claim(4100);
        let back: GateClaim =
            serde_json::from_str(&serde_json::to_string(&claim).expect("serializes"))
                .expect("decodes");
        assert_eq!(back.command_key.as_deref(), Some("cargo nextest run"));
        assert_eq!(back.repo.as_deref(), Some("repo"));
        let waiting = gate_waiting(4300);
        let back: GateWaiting =
            serde_json::from_str(&serde_json::to_string(&waiting).expect("serializes"))
                .expect("decodes");
        assert_eq!(back, waiting);
        let ticket = gate_full_state().queue.remove(0);
        let back: GateQueueTicket =
            serde_json::from_str(&serde_json::to_string(&ticket).expect("serializes"))
                .expect("decodes");
        assert_eq!(back.command_key.as_deref(), Some("cargo build"));
        assert_eq!(back.repo.as_deref(), Some("other"));

        let claim: GateClaim =
            serde_json::from_str(r#"{"pid":5,"command":"cargo test"}"#).expect("decodes");
        assert_eq!((claim.command_key, claim.repo), (None, None));
        let waiting: GateWaiting =
            serde_json::from_str(r#"{"pid":6,"command_line":"cargo test"}"#).expect("decodes");
        assert_eq!((waiting.command_key, waiting.repo), (None, None));
        let ticket: GateQueueTicket =
            serde_json::from_str(r#"{"kind":"heavy","pid":7,"command_line":"cargo test"}"#)
                .expect("decodes");
        assert_eq!((ticket.command_key, ticket.repo), (None, None));
    }

    #[test]
    fn gate_unknown_top_level_type_is_absorbed() {
        let parsed =
            InboundDaemonMessage::from_json_str(r#"{"type":"gate_something_new"}"#).expect("parse");
        let InboundDaemonMessage::Unknown { type_tag, .. } = parsed else {
            panic!("expected Unknown");
        };
        assert_eq!(type_tag, "gate_something_new");
    }

    #[test]
    fn gate_set_slot_count_round_trips() {
        let cases = [
            (
                GateSlotKind::Heavy,
                Some(4),
                Some("r1"),
                r#"{"type":"set_gate_slot_count","kind":"heavy","count":4,"request_id":"r1"}"#,
            ),
            (
                GateSlotKind::Light,
                None,
                None,
                r#"{"type":"set_gate_slot_count","kind":"light","count":null}"#,
            ),
        ];
        for (kind, count, request_id, json) in cases {
            let msg = ClientMessage::SetGateSlotCount {
                kind,
                count,
                request_id: request_id.map(str::to_owned),
            };
            let sent = serde_json::to_string(&msg).expect("serializes");
            assert_eq!(sent, json, "an absent request_id is omitted");
            let back: ClientMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(
                    &back,
                    ClientMessage::SetGateSlotCount { kind: k, count: c, request_id: id }
                        if *k == kind && *c == count && id.as_deref() == request_id
                ),
                "{back:?}"
            );
        }
        let back: ClientMessage =
            serde_json::from_str(r#"{"type":"set_gate_slot_count","kind":"light"}"#)
                .expect("decodes");
        assert!(
            matches!(
                &back,
                ClientMessage::SetGateSlotCount {
                    kind: GateSlotKind::Light,
                    count: None,
                    request_id: None
                }
            ),
            "{back:?}"
        );
    }

    #[test]
    fn gate_slot_count_set_round_trips() {
        let cases = [
            (
                GateSlotKind::Light,
                Some(64),
                Some("r1"),
                r#"{"type":"gate_slot_count_set","kind":"light","count":64,"request_id":"r1"}"#,
            ),
            (
                GateSlotKind::Heavy,
                None,
                None,
                r#"{"type":"gate_slot_count_set","kind":"heavy","count":null}"#,
            ),
        ];
        for (kind, count, request_id, json) in cases {
            let msg = DaemonMessage::GateSlotCountSet {
                kind,
                count,
                request_id: request_id.map(str::to_owned),
            };
            let sent = serde_json::to_string(&msg).expect("serializes");
            assert_eq!(sent, json, "an absent request_id is omitted");
            let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(
                    &back,
                    DaemonMessage::GateSlotCountSet { kind: k, count: c, request_id: id }
                        if *k == kind && *c == count && id.as_deref() == request_id
                ),
                "{back:?}"
            );
        }
    }

    fn gate_history_run(state: GateRunState, pid: u32) -> GateHistoryRun {
        GateHistoryRun {
            command: "cargo nextest run".to_owned(),
            cwd: Some(r"X:\dev\repo.wt\rt-1".to_owned()),
            repo: Some("repo".to_owned()),
            kind: "heavy".to_owned(),
            slot: Some(0),
            remote: false,
            host: None,
            fallback: Some("full".to_owned()),
            reason: Some("proving".to_owned()),
            pid,
            process_start: Some(gate_time("2026-11-05T09:00:00Z")),
            parent_pid: Some(4000),
            state,
            running: false,
            queued: Some(gate_time("2026-11-05T09:00:01Z")),
            started: Some(gate_time("2026-11-05T09:00:05Z")),
            waited_seconds: Some(4.0),
            held_seconds: Some(120.5),
            status: Some(0),
            verdict: Some("passed".to_owned()),
            wall_seconds: Some(119.0),
            adjusted_seconds: Some(100.25),
            abandoned: vec![r"Local\gate-slot-1".to_owned()],
            remote_take: Some(GateRemoteTake {
                started: Some(gate_time("2026-11-05T08:59:00Z")),
                waited_seconds: Some(1.5),
                fell_back_at: Some(gate_time("2026-11-05T08:59:59Z")),
            }),
            cold: Some(true),
            critical_pid: Some(4900),
        }
    }

    #[test]
    fn gate_history_round_trips() {
        for (request_id, json) in [
            (Some("h1"), r#"{"type":"gate_history","request_id":"h1"}"#),
            (None, r#"{"type":"gate_history"}"#),
        ] {
            let msg = ClientMessage::GateHistory {
                request_id: request_id.map(str::to_owned),
            };
            let sent = serde_json::to_string(&msg).expect("serializes");
            assert_eq!(sent, json, "an absent request_id is omitted");
            let back: ClientMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(&back, ClientMessage::GateHistory { request_id: id } if id.as_deref() == request_id),
                "{back:?}"
            );
        }

        let states = [
            (GateRunState::Ok, "ok"),
            (GateRunState::Failed, "failed"),
            (GateRunState::Abandoned, "abandoned"),
            (GateRunState::Running, "running"),
            (GateRunState::Unrecorded, "unrecorded"),
            (GateRunState::Parent, "parent"),
            (GateRunState::Covered, "covered"),
        ];
        let runs: Vec<GateHistoryRun> = (1..)
            .zip(states)
            .map(|(pid, (state, _))| gate_history_run(state, pid))
            .collect();
        let open = vec![gate_history_run(GateRunState::Running, 4)];
        let summary = vec![GateCommandSummary {
            command: "cargo nextest run".to_owned(),
            repo: Some("repo".to_owned()),
            remote: true,
            count: 9,
            p50_seconds: 60.0,
            p90_seconds: 120.0,
            max_seconds: 180.5,
        }];
        let msg = DaemonMessage::GateHistory {
            request_id: Some("h1".to_owned()),
            runs: runs.clone(),
            open: open.clone(),
            summary: summary.clone(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        for (_, wire) in states {
            assert!(
                json.contains(&format!(r#""state":"{wire}""#)),
                "{wire}: {json}"
            );
        }
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(
                &back,
                DaemonMessage::GateHistory { request_id: Some(id), runs: r, open: o, summary: s }
                    if id == "h1" && *r == runs && *o == open && *s == summary
            ),
            "{back:?}"
        );
        let back: DaemonMessage =
            serde_json::from_str(r#"{"type":"gate_history"}"#).expect("decodes");
        assert!(
            matches!(
                &back,
                DaemonMessage::GateHistory { request_id: None, runs, open, summary }
                    if runs.is_empty() && open.is_empty() && summary.is_empty()
            ),
            "{back:?}"
        );
    }

    /// A costs report with one row in every list and a counting start.
    fn costs_report() -> CostsReport {
        let figures = |share_usd: f64| CostsFigures {
            share_usd,
            api_usd: share_usd * 2.0,
            dispatch_usd: share_usd / 2.0,
        };
        let tile = |share_usd: f64, subscriptions_usd: Option<f64>| CostsTile {
            share_usd,
            api_usd: share_usd * 2.0,
            dispatch_usd: share_usd / 2.0,
            subscriptions_usd,
            partly_counted: subscriptions_usd.is_none(),
        };
        let day = NaiveDate::from_ymd_opt(2026, 11, 30).expect("a valid day");
        let session = CostsSessionRow {
            label: "Live work".to_owned(),
            repo: Some("repo".to_owned()),
            share_usd: 1.5,
            api_usd: 3.0,
        };
        CostsReport {
            tiles: CostsTiles {
                today: tile(1.5, Some(6.0)),
                week: tile(4.0, Some(42.0)),
                month: tile(9.25, Some(180.0)),
                all: tile(12.0, None),
            },
            subscriptions_per_day_usd: 6.0,
            bars: vec![CostsBar {
                day,
                share_usd: 1.5,
                api_usd: 3.0,
                dispatch_usd: 0.75,
            }],
            by_repository: vec![CostsRepoRow {
                label: "repo".to_owned(),
                matched: true,
                today: figures(1.5),
                week: figures(4.0),
                month: figures(9.25),
            }],
            by_day: vec![CostsDayRow {
                day,
                share_usd: 1.5,
                api_usd: 3.0,
                dispatch_usd: 0.75,
                sessions: 2,
            }],
            by_session: CostsSessionLists {
                today: vec![session.clone()],
                week: vec![session.clone()],
                month: vec![session],
            },
            accounts: vec![CostsAccount {
                key: "account-1".to_owned(),
                price_usd: 180.0,
                identity: "id-1".to_owned(),
            }],
            counted: vec![CostsCounted {
                identity: "id-1".to_owned(),
                subscription: true,
                spans: vec![CostsHourSpan {
                    first: "2026-11-30T10:00:00Z".to_owned(),
                    last: "2026-11-30T12:00:00Z".to_owned(),
                }],
            }],
            since: Some("2026-11-01T00:00:00Z".parse().expect("a timestamp")),
            dispatch_label: Some("Provider".to_owned()),
        }
    }

    #[test]
    fn get_costs_round_trips() {
        for (request_id, json) in [
            (Some("c1"), r#"{"type":"get_costs","request_id":"c1"}"#),
            (None, r#"{"type":"get_costs"}"#),
        ] {
            let msg = ClientMessage::GetCosts {
                request_id: request_id.map(str::to_owned),
                skip: Vec::new(),
            };
            let sent = serde_json::to_string(&msg).expect("serializes");
            assert_eq!(sent, json, "an absent request_id is omitted");
            let back: ClientMessage = serde_json::from_str(json).expect("decodes");
            assert!(
                matches!(&back, ClientMessage::GetCosts { request_id: id, .. } if id.as_deref() == request_id),
                "{back:?}"
            );
        }
    }

    #[test]
    fn a_get_costs_without_skip_parses() {
        let back: ClientMessage = serde_json::from_str(r#"{"type":"get_costs"}"#).expect("decodes");

        assert!(
            matches!(&back, ClientMessage::GetCosts { skip, .. } if skip.is_empty()),
            "{back:?}"
        );
    }

    #[test]
    fn get_costs_with_skip_round_trips() {
        let skip = vec![
            CostsCounted {
                identity: "id-1".to_owned(),
                subscription: false,
                spans: vec![CostsHourSpan {
                    first: "2026-11-30T10:00:00Z".to_owned(),
                    last: "2026-11-30T10:00:00Z".to_owned(),
                }],
            },
            CostsCounted {
                identity: "id-2".to_owned(),
                subscription: true,
                spans: Vec::new(),
            },
        ];
        let msg = ClientMessage::GetCosts {
            request_id: Some("c1".to_owned()),
            skip: skip.clone(),
        };

        let json = serde_json::to_string(&msg).expect("serializes");
        let back: ClientMessage = serde_json::from_str(&json).expect("decodes");

        assert!(json.contains(r#""skip":[{"identity":"id-1""#), "{json}");
        assert!(
            matches!(&back, ClientMessage::GetCosts { request_id: Some(id), skip: back } if id == "c1" && *back == skip),
            "{back:?}"
        );
    }

    #[test]
    fn a_get_costs_without_skip_serializes_no_skip_key() {
        let msg = ClientMessage::GetCosts {
            request_id: None,
            skip: Vec::new(),
        };

        let json = serde_json::to_string(&msg).expect("serializes");

        assert!(!json.contains("skip"), "{json}");
    }

    #[test]
    fn a_costs_report_without_counted_parses() {
        let json = r#"{
            "tiles": {
                "today": {"share_usd": 1.5, "api_usd": 3.0, "subscriptions_usd": 6.0, "partly_counted": false},
                "week": {"share_usd": 4.0, "api_usd": 8.0, "subscriptions_usd": 42.0, "partly_counted": false},
                "month": {"share_usd": 9.25, "api_usd": 18.5, "subscriptions_usd": 180.0, "partly_counted": false},
                "all": {"share_usd": 12.0, "api_usd": 24.0, "partly_counted": true}
            },
            "subscriptions_per_day_usd": 6.0,
            "by_session": {"today": [], "week": [], "month": []},
            "accounts": [{"key": "1", "price_usd": 200.0}]
        }"#;

        let report: CostsReport = serde_json::from_str(json).expect("an older report decodes");

        assert!(report.counted.is_empty(), "{:?}", report.counted);
        assert_eq!(report.accounts.len(), 1);
        assert_eq!(report.accounts[0].identity, "");
    }

    #[test]
    fn a_costs_counted_without_flags_parses() {
        let counted: CostsCounted = serde_json::from_str(r#"{"identity":"a"}"#).expect("decodes");

        assert_eq!(counted.identity, "a");
        assert!(!counted.subscription);
        assert!(counted.spans.is_empty(), "{:?}", counted.spans);
    }

    #[test]
    fn a_costs_reply_round_trips() {
        let report = costs_report();
        let msg = DaemonMessage::Costs {
            request_id: Some("c1".to_owned()),
            report: Some(report.clone()),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""type":"costs""#), "{json}");
        assert!(
            json.contains(r#""day":"2026-11-30""#),
            "a day is an ISO date: {json}"
        );
        assert!(
            !json.contains(r#""subscriptions_usd":null"#),
            "an absent subscriptions figure is omitted: {json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(
                &back,
                DaemonMessage::Costs { request_id: Some(id), report: Some(r) } if id == "c1" && *r == report
            ),
            "{back:?}"
        );
    }

    #[test]
    fn a_costs_report_without_dispatch_fields_parses() {
        let json = r#"{
            "tiles": {
                "today": {"share_usd": 1.5, "api_usd": 3.0, "subscriptions_usd": 6.0, "partly_counted": false},
                "week": {"share_usd": 4.0, "api_usd": 8.0, "subscriptions_usd": 42.0, "partly_counted": false},
                "month": {"share_usd": 9.25, "api_usd": 18.5, "subscriptions_usd": 180.0, "partly_counted": false},
                "all": {"share_usd": 12.0, "api_usd": 24.0, "partly_counted": true}
            },
            "subscriptions_per_day_usd": 6.0,
            "bars": [{"day": "2026-11-30", "share_usd": 1.5, "api_usd": 3.0}],
            "by_repository": [{
                "label": "repo",
                "matched": true,
                "today": {"share_usd": 1.5, "api_usd": 3.0},
                "week": {"share_usd": 4.0, "api_usd": 8.0},
                "month": {"share_usd": 9.25, "api_usd": 18.5}
            }],
            "by_day": [{"day": "2026-11-30", "share_usd": 1.5, "api_usd": 3.0, "sessions": 2}],
            "by_session": {"today": [], "week": [], "month": []}
        }"#;
        let report: CostsReport = serde_json::from_str(json).expect("an older report decodes");
        assert_eq!(report.dispatch_label, None);
        assert_eq!(report.tiles.today.dispatch_usd, 0.0);
        assert_eq!(report.tiles.all.dispatch_usd, 0.0);
        assert_eq!(report.bars[0].dispatch_usd, 0.0);
        assert_eq!(report.by_repository[0].month.dispatch_usd, 0.0);
        assert_eq!(report.by_day[0].dispatch_usd, 0.0);

        let mut unlabelled = costs_report();
        unlabelled.dispatch_label = None;
        let sent = serde_json::to_string(&unlabelled).expect("serializes");
        assert!(
            !sent.contains("dispatch_label"),
            "an absent label is omitted: {sent}"
        );
    }

    #[test]
    fn a_costs_reply_without_a_report_parses() {
        let msg = DaemonMessage::Costs {
            request_id: None,
            report: None,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(json, r#"{"type":"costs"}"#, "absent fields are omitted");
        let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
        assert!(
            matches!(
                &back,
                DaemonMessage::Costs {
                    request_id: None,
                    report: None
                }
            ),
            "{back:?}"
        );
    }

    /// Every [`RemoteState`] arm the daemon sends.
    fn every_remote_state() -> Vec<RemoteState> {
        vec![
            RemoteState::Off,
            RemoteState::Starting,
            RemoteState::NotInstalled,
            RemoteState::NotRunning,
            RemoteState::OtherWindowsUser,
            RemoteState::NotConnected,
            RemoteState::TailscaleError {
                reason: "the tailscale CLI did not finish in time".to_owned(),
            },
            RemoteState::HttpsDisabled,
            RemoteState::HostTagged,
            RemoteState::CertFailed {
                reason: "no certificate".to_owned(),
            },
            RemoteState::PortInUse,
            RemoteState::BindFailed {
                reason: "100.64.0.1:8787: access denied".to_owned(),
            },
            RemoteState::Serving {
                name: "desktop.tail1234.ts.net".to_owned(),
                port: 8787,
                cert_expires_at: Some(1_790_000_000),
                cli_slow: false,
            },
            RemoteState::Serving {
                name: "desktop.tail1234.ts.net".to_owned(),
                port: 9000,
                cert_expires_at: None,
                cli_slow: true,
            },
        ]
    }

    #[test]
    fn remote_status_round_trips_every_state() {
        for state in every_remote_state() {
            let msg = DaemonMessage::RemoteStatus {
                enabled: true,
                port: 8787,
                state: state.clone(),
            };
            let json = serde_json::to_string(&msg).expect("serializes");
            let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
            let DaemonMessage::RemoteStatus {
                enabled,
                port,
                state: back_state,
            } = back
            else {
                panic!("expected RemoteStatus from {json}");
            };
            assert!(enabled);
            assert_eq!(port, 8787);
            assert_eq!(back_state, state, "{json}");
        }
    }

    #[test]
    fn resize_claim_round_trips_and_defaults_to_false() {
        for claim in [false, true] {
            let msg = ClientMessage::Resize {
                session_id: "s1".to_owned(),
                cols: 120,
                rows: 40,
                claim,
            };
            let json = serde_json::to_value(&msg).expect("encodes");
            assert_eq!(
                json.get("claim"),
                Some(&serde_json::Value::Bool(claim)),
                "the field is always sent: {json}"
            );
            let back: ClientMessage = serde_json::from_value(json.clone()).expect("round-trips");
            assert!(
                matches!(
                    back,
                    ClientMessage::Resize { cols: 120, rows: 40, claim: c, .. } if c == claim
                ),
                "{json}"
            );
        }

        let absent: ClientMessage =
            serde_json::from_str(r#"{"type":"resize","session_id":"s1","cols":80,"rows":24}"#)
                .expect("a resize without the field decodes");
        assert!(
            matches!(absent, ClientMessage::Resize { claim: false, .. }),
            "an absent claim is no claim"
        );
    }

    #[test]
    fn serving_without_cli_slow_decodes_as_not_slow() {
        let old: DaemonMessage = serde_json::from_str(
            r#"{"type":"remote_status","enabled":true,"port":8787,"state":{"kind":"serving","name":"x","port":8787,"cert_expires_at":null}}"#,
        )
        .expect("a serving state without the field decodes");
        assert!(
            matches!(
                old,
                DaemonMessage::RemoteStatus {
                    state: RemoteState::Serving {
                        cli_slow: false,
                        ..
                    },
                    ..
                }
            ),
            "an absent cli_slow is not slow: {old:?}"
        );
    }

    #[test]
    fn send_input_omits_automatic_when_false_and_defaults_it_when_absent() {
        let owner = ClientMessage::SendInput {
            session_id: "s1".to_owned(),
            data_b64: "eQ==".to_owned(),
            automatic: false,
        };
        let json = serde_json::to_value(&owner).expect("encodes");
        assert!(json.get("automatic").is_none(), "{json}");

        let absent: ClientMessage =
            serde_json::from_str(r#"{"type":"send_input","session_id":"s1","data_b64":"eQ=="}"#)
                .expect("a message without the flag decodes");
        assert!(
            matches!(
                absent,
                ClientMessage::SendInput {
                    automatic: false,
                    ..
                }
            ),
            "an absent flag is owner input"
        );

        let automatic = ClientMessage::SendInput {
            session_id: "s1".to_owned(),
            data_b64: "eQ==".to_owned(),
            automatic: true,
        };
        let json = serde_json::to_string(&automatic).expect("encodes");
        assert!(json.contains(r#""automatic":true"#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(
                back,
                ClientMessage::SendInput {
                    automatic: true,
                    ..
                }
            ),
            "{json}"
        );
    }

    #[test]
    fn remote_status_wire_shape_is_snake_case_tagged() {
        let msg = DaemonMessage::RemoteStatus {
            enabled: false,
            port: 8787,
            state: RemoteState::OtherWindowsUser,
        };
        let value = serde_json::to_value(&msg).expect("serializes");
        assert_eq!(
            value,
            serde_json::json!({
                "type": "remote_status",
                "enabled": false,
                "port": 8787,
                "state": {"kind": "other_windows_user"}
            })
        );
    }

    #[test]
    fn resume_report_round_trips() {
        let wire = r#"{"type":"resume_report","resumed":2,"left_in_recover":1}"#;
        let parsed: DaemonMessage = serde_json::from_str(wire).expect("the message decodes");
        assert_eq!(
            serde_json::to_value(&parsed).expect("it serializes"),
            serde_json::json!({"type": "resume_report", "resumed": 2, "left_in_recover": 1}),
            "the wire shape is the snake_case tag and the two counts"
        );
        assert!(
            matches!(
                parsed,
                DaemonMessage::ResumeReport {
                    resumed: 2,
                    left_in_recover: 1
                }
            ),
            "the counts arrive as sent"
        );
    }

    #[test]
    fn agent_exited_round_trips() {
        let wire = r#"{"type":"agent_exited","session_id":"s1"}"#;
        let parsed: DaemonMessage = serde_json::from_str(wire).expect("the message decodes");
        assert_eq!(
            serde_json::to_value(&parsed).expect("it serializes"),
            serde_json::json!({"type": "agent_exited", "session_id": "s1"}),
            "the wire shape is the snake_case tag and the session id"
        );
        assert!(
            matches!(&parsed, DaemonMessage::AgentExited { session_id } if session_id == "s1"),
            "the session id arrives as sent"
        );
    }

    #[test]
    fn session_notice_round_trips_each_kind() {
        let cases = [
            (
                SessionNoticeKind::WaitingInMain,
                serde_json::json!({"kind": "waiting_in_main"}),
            ),
            (
                SessionNoticeKind::DraftReturnedToMain {
                    agent: "Sleeper A".to_owned(),
                },
                serde_json::json!({"kind": "draft_returned_to_main", "agent": "Sleeper A"}),
            ),
        ];
        for (notice, wire) in cases {
            let msg = DaemonMessage::SessionNotice {
                session_id: "s1".to_owned(),
                notice: notice.clone(),
            };
            let value = serde_json::to_value(&msg).expect("it serializes");
            assert_eq!(
                value,
                serde_json::json!({"type": "session_notice", "session_id": "s1", "notice": wire}),
                "the wire shape of {notice:?}"
            );
            let parsed: DaemonMessage = serde_json::from_value(value).expect("it decodes");
            assert!(
                matches!(&parsed, DaemonMessage::SessionNotice { session_id, notice: got }
                    if session_id == "s1" && *got == notice),
                "{notice:?} arrives as sent: {parsed:?}"
            );
        }
    }

    #[test]
    fn session_notice_with_an_unknown_kind_decodes_as_unknown() {
        let wire = r#"{"type":"session_notice","session_id":"s1",
            "notice":{"kind":"future_notice","detail":"x"}}"#;
        let parsed: DaemonMessage = serde_json::from_str(wire).expect("the message still decodes");
        assert!(
            matches!(&parsed, DaemonMessage::SessionNotice { session_id, notice: SessionNoticeKind::Unknown }
                if session_id == "s1"),
            "an unknown kind decodes in place: {parsed:?}"
        );
    }

    #[test]
    fn remote_status_with_an_unknown_state_decodes_as_unknown() {
        let json = r#"{"type":"remote_status","enabled":true,"port":8787,
            "state":{"kind":"future_state","detail":"x"}}"#;
        let parsed: DaemonMessage = serde_json::from_str(json).expect("the message still decodes");
        let DaemonMessage::RemoteStatus { state, .. } = parsed else {
            panic!("expected RemoteStatus");
        };
        assert_eq!(state, RemoteState::Unknown);
    }

    #[test]
    fn configure_remote_round_trips_with_and_without_a_port() {
        for port in [None, Some(9000)] {
            let msg = ClientMessage::ConfigureRemote {
                enabled: true,
                port,
            };
            let json = serde_json::to_string(&msg).expect("serializes");
            let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
            let ClientMessage::ConfigureRemote {
                enabled,
                port: back_port,
            } = back
            else {
                panic!("expected ConfigureRemote from {json}");
            };
            assert!(enabled);
            assert_eq!(back_port, port, "{json}");
        }
        let omitted: ClientMessage =
            serde_json::from_str(r#"{"type":"configure_remote","enabled":false}"#)
                .expect("an omitted port decodes");
        assert!(matches!(
            omitted,
            ClientMessage::ConfigureRemote {
                enabled: false,
                port: None
            }
        ));
    }

    #[test]
    fn welcome_decodes_with_range_field() {
        let new_shape = r#"{"type":"welcome","protocol_version":15,"supported_versions":[16,15]}"#;
        let parsed: DaemonMessage = serde_json::from_str(new_shape).expect("parse new welcome");
        match parsed {
            DaemonMessage::Welcome {
                protocol_version,
                supported_versions,
                ..
            } => {
                assert_eq!(protocol_version, 15);
                assert_eq!(supported_versions, vec![16, 15]);
            }
            _ => panic!("expected Welcome"),
        }
    }

    #[test]
    fn welcome_features_round_trip() {
        let welcome = DaemonMessage::Welcome {
            protocol_version: 23,
            supported_versions: vec![23, 22],
            features: vec![FEATURE_AGENT_COMMANDS.to_owned(), "later".to_owned()],
            daemon_id: None,
            origin: None,
            build_version: None,
        };
        let json = serde_json::to_value(&welcome).expect("encode welcome");
        assert_eq!(
            json["features"],
            serde_json::json!(["agent_commands", "later"])
        );
        let back: DaemonMessage = serde_json::from_value(json).expect("decode welcome");
        assert!(
            matches!(
                &back,
                DaemonMessage::Welcome { protocol_version: 23, features, .. }
                    if features == &["agent_commands", "later"]
            ),
            "{back:?}"
        );

        let bare = DaemonMessage::Welcome {
            protocol_version: 23,
            supported_versions: vec![23],
            features: Vec::new(),
            daemon_id: None,
            origin: None,
            build_version: None,
        };
        let json = serde_json::to_value(&bare).expect("encode bare welcome");
        assert!(
            json.get("features").is_none(),
            "an empty list stays off the wire: {json}"
        );
    }

    #[test]
    fn rearrange_layout_unknown_variant_decodes() {
        // A v(N+1) daemon sends a kind this client doesn't know. Older
        // clients route it to Unknown instead of failing the whole
        // containing message.
        let future = r#"{"kind":"future_only_layout"}"#;
        let parsed: RearrangeLayout = serde_json::from_str(future).expect("decode");
        assert!(matches!(parsed, RearrangeLayout::Unknown));
    }

    #[test]
    fn legacy_grid_layout_decodes_without_an_aspect() {
        // A `Grid` written before the aspect field still decodes; with no
        // aspect the daemon picks `ceil(sqrt(N))`.
        let legacy = r#"{"kind":"grid","cols":2}"#;
        let parsed: RearrangeLayout = serde_json::from_str(legacy).expect("decode");
        assert_eq!(
            parsed,
            RearrangeLayout::Grid {
                cols: 2,
                aspect: None
            }
        );
    }

    #[test]
    fn grid_layout_round_trips_its_aspect() {
        let auto = RearrangeLayout::Grid {
            cols: 0,
            aspect: Some(1.6),
        };
        let json = serde_json::to_string(&auto).expect("serialize");
        let decoded: RearrangeLayout = serde_json::from_str(&json).expect("decode");
        assert_eq!(decoded, auto, "{json}");

        // A daemon or client one version ahead may add fields beside it.
        let extra = r#"{"kind":"grid","cols":0,"aspect":1.6,"future_field":3}"#;
        let decoded: RearrangeLayout = serde_json::from_str(extra).expect("decode");
        assert_eq!(decoded, auto, "an unknown field does not fail the layout");
    }

    #[test]
    fn tab_layout_unknown_variant_decodes() {
        let future = r#""future_only_layout""#;
        let parsed: TabLayout = serde_json::from_str(future).expect("decode");
        assert!(matches!(parsed, TabLayout::Unknown));
    }

    #[test]
    fn injector_step_unknown_variant_decodes() {
        let future = r#"{"kind":"future_step"}"#;
        let parsed: InjectorStep = serde_json::from_str(future).expect("decode");
        assert!(matches!(parsed, InjectorStep::Unknown));
    }

    #[test]
    fn preset_variable_kind_unknown_variant_decodes() {
        let future = r#"{"kind":"future_var"}"#;
        let parsed: PresetVariableKind = serde_json::from_str(future).expect("decode");
        assert!(matches!(parsed, PresetVariableKind::Unknown));
    }

    #[test]
    fn known_rearrange_variant_still_decodes() {
        // Regression: make sure adding Unknown didn't break the existing
        // happy path.
        let json = r#"{"kind":"grid","cols":3}"#;
        let parsed: RearrangeLayout = serde_json::from_str(json).expect("decode");
        assert!(matches!(
            parsed,
            RearrangeLayout::Grid {
                cols: 3,
                aspect: None
            }
        ));
    }

    #[test]
    fn cleanup_action_without_branch_defaults_to_auto() {
        // Every shipped client predates the field; their discards must keep
        // meaning "reap the branch if it looks merged".
        let json = r#"{"repo_id":"r1","remove_worktree":true}"#;
        let action: CleanupAction = serde_json::from_str(json).expect("parse");
        assert_eq!(
            action,
            CleanupAction {
                repo_id: "r1".to_string(),
                remove_worktree: true,
                branch: BranchCleanup::Auto,
            }
        );
    }

    #[test]
    fn cleanup_action_unknown_branch_mode_decodes_to_unknown() {
        let json = r#"{"repo_id":"r1","remove_worktree":true,"branch":"nope"}"#;
        let action: CleanupAction = serde_json::from_str(json).expect("parse");
        assert_eq!(action.branch, BranchCleanup::Unknown);
    }

    #[test]
    fn branch_fate_round_trips_and_absorbs_unknown_kinds() {
        let cases = vec![
            BranchFate::WillDelete {
                into: "origin/main".to_string(),
                via: MergeEvidence::PatchEquivalent,
            },
            BranchFate::KeptByDefault {
                unique_commits: Some(3),
                checked_against: vec!["origin/main".to_string(), "main".to_string()],
            },
            BranchFate::KeptByDefault {
                unique_commits: None,
                checked_against: Vec::new(),
            },
            BranchFate::Untouched {
                reason: UntouchedReason::CheckedOutElsewhere,
            },
        ];
        for original in cases {
            let json = serde_json::to_string(&original).expect("serialize");
            let decoded: BranchFate = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(original, decoded);
        }

        // A kind from a newer daemon must not break the containing message.
        let decoded: BranchFate =
            serde_json::from_str(r#"{"kind":"something_new"}"#).expect("parse unknown kind");
        assert_eq!(decoded, BranchFate::Unknown);
        let reason: UntouchedReason =
            serde_json::from_str(r#""moon_phase""#).expect("parse unknown reason");
        assert_eq!(reason, UntouchedReason::Unknown);
        let evidence: MergeEvidence =
            serde_json::from_str(r#""vibes""#).expect("parse unknown evidence");
        assert_eq!(evidence, MergeEvidence::Unknown);
    }

    #[test]
    fn agent_command_messages_round_trip() {
        let set = ClientMessage::SetAgentCommand {
            agent: claude_id(),
            program: "claude-wrapper".to_owned(),
            args: "--debug \"a b\"".to_owned(),
            request_id: None,
        };
        let json = serde_json::to_value(&set).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "set_agent_command",
                "agent": "claude",
                "program": "claude-wrapper",
                "args": "--debug \"a b\"",
            })
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::SetAgentCommand { agent, program, args, request_id: None }
                    if agent == &claude_id()
                        && program == "claude-wrapper"
                        && args == "--debug \"a b\""
            ),
            "a message without a request id decodes to None: {back:?}"
        );

        let back: ClientMessage = assert_round_trip(
            r#"{"type":"set_agent_command","agent":"claude","program":"","args":"","request_id":"r1"}"#,
        );
        assert!(
            matches!(
                &back,
                ClientMessage::SetAgentCommand { request_id: Some(id), .. } if id == "r1"
            ),
            "the request id round-trips: {back:?}"
        );

        let commands = DaemonMessage::AgentCommands {
            commands: vec![
                AgentCommandEntry {
                    agent: claude_id(),
                    program: "cl".to_owned(),
                    args: "--debug".to_owned(),
                    program_env: Some("RUSTLING_TULIP_CLAUDE".to_owned()),
                },
                AgentCommandEntry {
                    agent: claude_id(),
                    program: String::new(),
                    args: String::new(),
                    program_env: None,
                },
            ],
        };
        let json = serde_json::to_value(&commands).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "agent_commands",
                "commands": [
                    {"agent": "claude", "program": "cl", "args": "--debug", "program_env": "RUSTLING_TULIP_CLAUDE"},
                    {"agent": "claude", "program": "", "args": ""},
                ],
            })
        );
        let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
        let DaemonMessage::AgentCommands { commands: back } = back else {
            panic!("expected AgentCommands, got {back:?}");
        };
        assert_eq!(back.len(), 2);
        assert_eq!(
            back[0].program_env.as_deref(),
            Some("RUSTLING_TULIP_CLAUDE")
        );
        assert_eq!(back[1].program_env, None);
        assert_eq!(FEATURE_AGENT_COMMANDS, "agent_commands");
    }

    #[test]
    fn default_shell_messages_round_trip() {
        let set = ClientMessage::SetDefaultShell {
            id: "pwsh".to_owned(),
            command: None,
            request_id: None,
        };
        let json = serde_json::to_value(&set).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({"type": "set_default_shell", "id": "pwsh"}),
            "command and request_id are omitted when None"
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::SetDefaultShell { id, command: None, request_id: None } if id == "pwsh"
            ),
            "a message without a command or request id decodes to None: {back:?}"
        );

        let set = ClientMessage::SetDefaultShell {
            id: "custom".to_owned(),
            command: Some("bash -l".to_owned()),
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_value(&set).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "set_default_shell",
                "id": "custom",
                "command": "bash -l",
                "request_id": "r1",
            })
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::SetDefaultShell { id, command: Some(command), request_id: Some(r) }
                    if id == "custom" && command == "bash -l" && r == "r1"
            ),
            "the command and request id round-trip: {back:?}"
        );

        let list = serde_json::to_value(&ClientMessage::ListShellChoices).expect("serialize");
        assert_eq!(list, serde_json::json!({"type": "list_shell_choices"}));
        let back: ClientMessage = serde_json::from_value(list).expect("deserialize");
        assert!(matches!(back, ClientMessage::ListShellChoices), "{back:?}");

        for (echo, expected) in [
            (
                DaemonMessage::DefaultShell {
                    id: "auto".to_owned(),
                    command: None,
                },
                serde_json::json!({"type": "default_shell", "id": "auto"}),
            ),
            (
                DaemonMessage::DefaultShell {
                    id: "custom".to_owned(),
                    command: Some("nu --login".to_owned()),
                },
                serde_json::json!({"type": "default_shell", "id": "custom", "command": "nu --login"}),
            ),
        ] {
            let json = serde_json::to_value(&echo).expect("serialize");
            assert_eq!(json, expected);
            let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
            let (
                DaemonMessage::DefaultShell { id, command },
                DaemonMessage::DefaultShell {
                    id: want_id,
                    command: want_command,
                },
            ) = (&back, &echo)
            else {
                panic!("expected DefaultShell, got {back:?}");
            };
            assert_eq!((id, command), (want_id, want_command));
        }

        assert_shell_choices_round_trip();
        assert_eq!(FEATURE_DEFAULT_SHELL, "default_shell");
    }

    #[test]
    fn set_subagent_listing_round_trips() {
        let set = ClientMessage::SetSubagentListing {
            listing: SubagentListing {
                finished_cap: 5,
                keep_minutes: None,
            },
            request_id: None,
        };
        let json = serde_json::to_value(&set).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({"type": "set_subagent_listing", "listing": {"finished_cap": 5}}),
            "keep_minutes and request_id are omitted when None"
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::SetSubagentListing {
                    listing: SubagentListing {
                        finished_cap: 5,
                        keep_minutes: None,
                    },
                    request_id: None,
                }
            ),
            "{back:?}"
        );

        let set = ClientMessage::SetSubagentListing {
            listing: SubagentListing {
                finished_cap: 12,
                keep_minutes: Some(30),
            },
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_value(&set).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "set_subagent_listing",
                "listing": {"finished_cap": 12, "keep_minutes": 30},
                "request_id": "r1",
            })
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::SetSubagentListing {
                    listing: SubagentListing {
                        finished_cap: 12,
                        keep_minutes: Some(30),
                    },
                    request_id: Some(r),
                } if r == "r1"
            ),
            "{back:?}"
        );

        let echo = DaemonMessage::SubagentListing {
            listing: SubagentListing {
                finished_cap: 2,
                keep_minutes: Some(90),
            },
        };
        let json = serde_json::to_value(&echo).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "subagent_listing",
                "listing": {"finished_cap": 2, "keep_minutes": 90},
            })
        );
        let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                back,
                DaemonMessage::SubagentListing {
                    listing: SubagentListing {
                        finished_cap: 2,
                        keep_minutes: Some(90),
                    },
                }
            ),
            "{back:?}"
        );
        assert_eq!(FEATURE_SUBAGENT_LISTING, "subagent_listing");
    }

    #[test]
    fn subagent_listing_without_keep_minutes_decodes() {
        let listing: SubagentListing =
            serde_json::from_str(r#"{"finished_cap": 3}"#).expect("decode a listing");
        assert_eq!(listing.finished_cap, 3);
        assert_eq!(
            listing.keep_minutes, None,
            "no window keeps the typed-prompt rule"
        );
        assert_eq!(
            SubagentListing::default(),
            SubagentListing {
                finished_cap: 5,
                keep_minutes: None,
            },
            "a host with nothing stored keeps five and no window"
        );
    }

    #[test]
    fn get_and_set_agent_user_hooks_round_trip() {
        let get = ClientMessage::GetAgentUserHooks {
            agent: AgentId("agent-a".to_owned()),
            request_id: None,
        };
        let json = serde_json::to_value(&get).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({"type": "get_agent_user_hooks", "agent": "agent-a"}),
            "request_id is omitted when None"
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::GetAgentUserHooks { agent, request_id: None } if agent.0 == "agent-a"
            ),
            "{back:?}"
        );

        let set = ClientMessage::SetAgentUserHooks {
            agent: AgentId("agent-a".to_owned()),
            enabled: true,
            request_id: Some("r7".to_owned()),
        };
        let json = serde_json::to_value(&set).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "set_agent_user_hooks",
                "agent": "agent-a",
                "enabled": true,
                "request_id": "r7",
            })
        );
        let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
        assert!(
            matches!(
                &back,
                ClientMessage::SetAgentUserHooks { agent, enabled: true, request_id: Some(r) }
                    if agent.0 == "agent-a" && r == "r7"
            ),
            "{back:?}"
        );
        assert_eq!(FEATURE_AGENT_USER_HOOKS, "agent_user_hooks");
    }

    #[test]
    fn agent_user_hooks_round_trips_and_an_unknown_state_reads_unknown() {
        for (state, wire) in [
            (UserHooksWire::Off, "off"),
            (UserHooksWire::On, "on"),
            (UserHooksWire::Partial, "partial"),
            (UserHooksWire::Stale, "stale"),
            (UserHooksWire::Unsupported, "unsupported"),
        ] {
            let reply = DaemonMessage::AgentUserHooks {
                agent: AgentId("agent-a".to_owned()),
                state,
                path: Some("/home/u/settings.json".to_owned()),
                error: Some("nope".to_owned()),
                request_id: Some("r1".to_owned()),
            };
            let json = serde_json::to_value(&reply).expect("serialize");
            assert_eq!(
                json,
                serde_json::json!({
                    "type": "agent_user_hooks",
                    "agent": "agent-a",
                    "state": wire,
                    "path": "/home/u/settings.json",
                    "error": "nope",
                    "request_id": "r1",
                })
            );
            let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
            let DaemonMessage::AgentUserHooks {
                agent,
                state: back_state,
                path,
                error,
                request_id,
            } = back
            else {
                panic!("expected AgentUserHooks, got {back:?}");
            };
            assert_eq!(agent.0, "agent-a");
            assert_eq!(back_state, state);
            assert_eq!(path.as_deref(), Some("/home/u/settings.json"));
            assert_eq!(error.as_deref(), Some("nope"));
            assert_eq!(request_id.as_deref(), Some("r1"));
        }

        let later: DaemonMessage = serde_json::from_value(serde_json::json!({
            "type": "agent_user_hooks",
            "agent": "agent-a",
            "state": "some_later_state",
        }))
        .expect("an unknown state still decodes");
        assert!(
            matches!(
                later,
                DaemonMessage::AgentUserHooks {
                    state: UserHooksWire::Unknown,
                    ..
                }
            ),
            "{later:?}"
        );
    }

    #[test]
    fn agent_user_hooks_without_new_fields_decodes() {
        let bare: DaemonMessage = serde_json::from_value(serde_json::json!({
            "type": "agent_user_hooks",
            "agent": "agent-a",
        }))
        .expect("a reply with only type and agent decodes");
        let DaemonMessage::AgentUserHooks {
            agent,
            state,
            path,
            error,
            request_id,
        } = bare
        else {
            panic!("expected AgentUserHooks, got {bare:?}");
        };
        assert_eq!(agent.0, "agent-a");
        assert_eq!(state, UserHooksWire::Unsupported);
        assert_eq!((path, error, request_id), (None, None, None));
        let json = serde_json::to_value(DaemonMessage::AgentUserHooks {
            agent: AgentId("agent-a".to_owned()),
            state: UserHooksWire::Off,
            path: None,
            error: None,
            request_id: None,
        })
        .expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({"type": "agent_user_hooks", "agent": "agent-a", "state": "off"}),
            "path, error and request_id are omitted when None"
        );
    }

    /// `ShellChoices` pins its JSON, omits a `None` path, decodes back, and
    /// every `ShellChoice` field defaults.
    fn assert_shell_choices_round_trip() {
        let choices = DaemonMessage::ShellChoices {
            choices: vec![
                ShellChoice {
                    id: "auto".to_owned(),
                    label: "Automatic".to_owned(),
                    available: true,
                    path: Some("pwsh.exe".to_owned()),
                    hosts_agents: true,
                },
                ShellChoice {
                    id: "custom".to_owned(),
                    label: "Custom".to_owned(),
                    available: true,
                    path: None,
                    hosts_agents: false,
                },
            ],
        };
        let json = serde_json::to_value(&choices).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "shell_choices",
                "choices": [
                    {"id": "auto", "label": "Automatic", "available": true, "path": "pwsh.exe", "hosts_agents": true},
                    {"id": "custom", "label": "Custom", "available": true, "hosts_agents": false},
                ],
            })
        );
        let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
        let DaemonMessage::ShellChoices { choices: back } = back else {
            panic!("expected ShellChoices, got {back:?}");
        };
        let DaemonMessage::ShellChoices { choices: sent } = choices else {
            panic!("expected ShellChoices");
        };
        assert_eq!(back, sent);

        let sparse: ShellChoice = serde_json::from_str(r#"{"id":"nu"}"#).expect("deserialize");
        assert_eq!(
            sparse,
            ShellChoice {
                id: "nu".to_owned(),
                label: String::new(),
                available: false,
                path: None,
                hosts_agents: false,
            },
            "every field defaults"
        );
    }

    #[test]
    fn detailed_logging_messages_round_trip() {
        let json = serde_json::to_string(&ClientMessage::SetDetailedLogging { enabled: true })
            .expect("serialize");
        assert!(
            json.contains(r#""type":"set_detailed_logging""#),
            "{json} carries the request's wire tag"
        );
        for enabled in [true, false] {
            let json = serde_json::to_string(&ClientMessage::SetDetailedLogging { enabled })
                .expect("serialize");
            let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
            assert!(
                matches!(decoded, ClientMessage::SetDetailedLogging { enabled: back } if back == enabled),
                "{json} must decode to the switch position it carried"
            );

            let json = serde_json::to_string(&DaemonMessage::DetailedLogging { enabled })
                .expect("serialize");
            let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
            assert!(
                matches!(decoded, DaemonMessage::DetailedLogging { enabled: back } if back == enabled),
                "{json} must decode to the switch position it carried"
            );
        }
        assert_eq!(FEATURE_DETAILED_LOGGING, "detailed_logging");
    }

    #[test]
    fn keep_awake_mode_round_trips_and_absorbs_unknown_values() {
        for mode in [
            KeepAwakeMode::Off,
            KeepAwakeMode::WhenBusy,
            KeepAwakeMode::Always,
        ] {
            let json = serde_json::to_string(&ClientMessage::SetKeepAwakeMode { mode })
                .expect("serialize");
            let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
            assert!(
                matches!(decoded, ClientMessage::SetKeepAwakeMode { mode: back } if back == mode),
                "{json} must decode to the mode it carried"
            );
        }
        assert_eq!(
            serde_json::to_string(&KeepAwakeMode::WhenBusy).expect("serialize"),
            r#""when_busy""#
        );

        // A mode from a newer peer must not break the containing message.
        let status: DaemonMessage = serde_json::from_str(
            r#"{"type":"keep_awake_status","enabled":true,"mode":"sometimes","active":false}"#,
        )
        .expect("parse an unknown mode");
        assert!(matches!(
            status,
            DaemonMessage::KeepAwakeStatus {
                enabled: true,
                mode: KeepAwakeMode::Unknown,
                active: false,
            }
        ));
    }

    #[test]
    fn suggest_target_round_trips_and_absorbs_unknown_kinds() {
        let cases = vec![
            SuggestTarget::Repo {
                repo_id: "r1".to_string(),
            },
            SuggestTarget::Workspace {
                workspace_id: "ws1".to_string(),
            },
        ];
        for original in cases {
            let json = serde_json::to_string(&original).expect("serialize");
            let decoded: SuggestTarget = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(original, decoded);
        }

        let decoded: SuggestTarget =
            serde_json::from_str(r#"{"kind":"something_new"}"#).expect("parse unknown kind");
        assert_eq!(decoded, SuggestTarget::Unknown);
    }

    #[test]
    fn refuse_leftover_policy_decodes() {
        let policy: WorktreeReusePolicy =
            serde_json::from_str(r#""refuse_leftover""#).expect("parse policy");
        assert_eq!(policy, WorktreeReusePolicy::RefuseLeftover);
        assert_eq!(
            serde_json::to_string(&WorktreeReusePolicy::RefuseLeftover).expect("serialize"),
            r#""refuse_leftover""#
        );
        // The omitted field still means Reuse for every already-shipped client.
        assert_eq!(WorktreeReusePolicy::default(), WorktreeReusePolicy::Reuse);
    }

    #[test]
    fn suggest_branch_name_message_round_trips() {
        let target = SuggestTarget::Workspace {
            workspace_id: "ws1".to_string(),
        };
        for request_id in [None, Some("launch-last-0".to_string())] {
            let msg = ClientMessage::SuggestBranchName {
                target: target.clone(),
                request_id: request_id.clone(),
            };
            let json = serde_json::to_string(&msg).expect("serialize");
            assert!(json.contains(r#""type":"suggest_branch_name""#));
            assert!(json.contains(r#""kind":"workspace""#));
            if request_id.is_some() {
                assert!(json.contains(r#""request_id":"launch-last-0""#));
            } else {
                assert!(
                    !json.contains("request_id"),
                    "an unset id stays off the wire"
                );
            }
            match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
                ClientMessage::SuggestBranchName {
                    target: decoded_target,
                    request_id: decoded_id,
                } => {
                    assert_eq!(decoded_target, target);
                    assert_eq!(decoded_id, request_id);
                }
                other => panic!("unexpected variant: {other:?}"),
            }
        }

        // A frame from before the field existed decodes with no id.
        let old = r#"{"type":"suggest_branch_name","target":{"kind":"repo","repo_id":"r1"}}"#;
        match serde_json::from_str::<ClientMessage>(old).expect("deserialize an old frame") {
            ClientMessage::SuggestBranchName { request_id, .. } => assert_eq!(request_id, None),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn branch_name_suggestion_message_round_trips() {
        // A frame from before the field existed decodes with no id.
        let old = r#"{"type":"branch_name_suggestion","target":{"kind":"repo","repo_id":"r1"},"name":"wt/brave-otter"}"#;
        match serde_json::from_str::<DaemonMessage>(old).expect("deserialize an old frame") {
            DaemonMessage::BranchNameSuggestion {
                target,
                name,
                request_id,
            } => {
                assert_eq!(
                    target,
                    SuggestTarget::Repo {
                        repo_id: "r1".to_string()
                    }
                );
                assert_eq!(name, "wt/brave-otter");
                assert_eq!(request_id, None, "an old frame carries no id");
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let reply = DaemonMessage::BranchNameSuggestion {
            target: SuggestTarget::Repo {
                repo_id: "r1".to_string(),
            },
            name: "wt/brave-otter".to_string(),
            request_id: Some("launch-last-3".to_string()),
        };
        let json = serde_json::to_string(&reply).expect("serialize");
        assert!(json.contains(r#""request_id":"launch-last-3""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::BranchNameSuggestion { request_id, .. } => {
                assert_eq!(request_id.as_deref(), Some("launch-last-3"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let unset = DaemonMessage::BranchNameSuggestion {
            target: SuggestTarget::Repo {
                repo_id: "r1".to_string(),
            },
            name: "wt/brave-otter".to_string(),
            request_id: None,
        };
        let json = serde_json::to_string(&unset).expect("serialize");
        assert!(
            !json.contains("request_id"),
            "an unset id stays off the wire"
        );
    }

    #[test]
    fn discard_preview_round_trips() {
        let original = MemberBranchFate {
            repo_id: "r1".to_string(),
            repo_name: "repo".to_string(),
            branch: "wt/feature".to_string(),
            fate: BranchFate::WillDelete {
                into: "main".to_string(),
                via: MergeEvidence::Ancestry,
            },
        };
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: MemberBranchFate = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(original, decoded);
    }

    #[test]
    fn spawn_request_id_round_trips_and_is_absent_when_unset() {
        let mut req = SpawnRequest {
            label: None,
            target: SpawnTarget::Workspace {
                workspace_id: "ws1".to_string(),
                branch_name: "feat/x".to_string(),
                base_branch: None,
                use_worktree: true,
                worktree_reuse: WorktreeReusePolicy::Reuse,
                existing_worktrees: Vec::new(),
            },
            mode: SessionMode::Interactive,
            initial_prompt: None,
            dangerously_skip_permissions: false,
            agent: Some(deepseek_selection()),
            extra_env: vec![],
            extra_args: Vec::new(),
            secret_env_keys: Vec::new(),
            prompt_injector: None,
            request_id: Some("req-1".to_string()),
            resume_conversation: None,
        };
        let json = serde_json::to_string(&req).expect("serialize");
        assert!(json.contains(r#""request_id":"req-1""#), "{json}");
        let decoded: SpawnRequest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(req, decoded);

        req.request_id = None;
        let old_shape = serde_json::to_string(&req).expect("serialize");
        assert!(!old_shape.contains("request_id"), "{old_shape}");
        let decoded: SpawnRequest = serde_json::from_str(&old_shape).expect("deserialize");
        assert_eq!(decoded.request_id, None);
    }

    #[test]
    fn duplicate_session_request_id_is_optional_and_round_trips() {
        let old: ClientMessage =
            serde_json::from_str(r#"{"type":"duplicate_session","session_id":"s1"}"#)
                .expect("a message without request_id decodes");
        assert!(
            matches!(
                &old,
                ClientMessage::DuplicateSession { session_id, request_id: None, .. } if session_id == "s1"
            ),
            "{old:?}"
        );
        let msg = ClientMessage::DuplicateSession {
            session_id: "s1".to_string(),
            request_id: Some("req-2".to_string()),
            carry_busy_excluded: false,
            same_checkout: false,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""request_id":"req-2""#), "{json}");
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                ClientMessage::DuplicateSession { session_id, request_id: Some(id), .. }
                    if session_id == "s1" && id == "req-2"
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn resume_session_round_trips() {
        let old: ClientMessage =
            serde_json::from_str(r#"{"type":"resume_session","session_id":"s1"}"#)
                .expect("a message without request_id decodes");
        assert!(
            matches!(
                &old,
                ClientMessage::ResumeSession { session_id, request_id: None } if session_id == "s1"
            ),
            "{old:?}"
        );
        let msg = ClientMessage::ResumeSession {
            session_id: "s1".to_string(),
            request_id: Some("req-3".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"resume_session","session_id":"s1","request_id":"req-3"}"#
        );
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                ClientMessage::ResumeSession { session_id, request_id: Some(id) }
                    if session_id == "s1" && id == "req-3"
            ),
            "{decoded:?}"
        );
        assert_eq!(FEATURE_RESUME_SESSION, "resume_session");
    }

    #[test]
    fn launch_last_round_trips() {
        let msg: ClientMessage = serde_json::from_str(
            r#"{"type":"launch_last","target":{"kind":"repo","id":"r1"},"request_id":"q1"}"#,
        )
        .expect("the message decodes");
        assert!(
            matches!(
                &msg,
                ClientMessage::LaunchLast { target: ContainerRef::Repo(id), request_id: Some(request) }
                    if id == "r1" && request == "q1"
            ),
            "{msg:?}"
        );
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"launch_last","target":{"kind":"repo","id":"r1"},"request_id":"q1"}"#
        );
        let without_id: ClientMessage = serde_json::from_str(
            r#"{"type":"launch_last","target":{"kind":"workspace","id":"w1"}}"#,
        )
        .expect("a message without request_id decodes");
        assert!(
            matches!(
                &without_id,
                ClientMessage::LaunchLast { target: ContainerRef::Workspace(id), request_id: None }
                    if id == "w1"
            ),
            "{without_id:?}"
        );
        let json = serde_json::to_string(&without_id).expect("serialize");
        assert!(!json.contains("request_id"), "{json}");
        assert_eq!(FEATURE_LAUNCH_LAST, "launch_last");
        assert_eq!(FEATURE_PRESET_JOB_REPEAT, "preset_job_repeat");
    }

    #[test]
    fn new_session_round_trips() {
        let wire = r#"{"type":"new_session","target":{"kind":"repo","id":"r1"},"initial_prompt":"/nextup","request_id":"q1"}"#;
        let msg: ClientMessage = serde_json::from_str(wire).expect("the message decodes");
        assert!(
            matches!(
                &msg,
                ClientMessage::NewSession {
                    target: ContainerRef::Repo(id),
                    initial_prompt: Some(prompt),
                    request_id: Some(request),
                } if id == "r1" && prompt == "/nextup" && request == "q1"
            ),
            "{msg:?}"
        );
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(json, wire);
        let bare: ClientMessage = serde_json::from_str(
            r#"{"type":"new_session","target":{"kind":"workspace","id":"w1"}}"#,
        )
        .expect("a message without a prompt or request_id decodes");
        assert!(
            matches!(
                &bare,
                ClientMessage::NewSession {
                    target: ContainerRef::Workspace(id),
                    initial_prompt: None,
                    request_id: None,
                } if id == "w1"
            ),
            "{bare:?}"
        );
        let json = serde_json::to_string(&bare).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"new_session","target":{"kind":"workspace","id":"w1"}}"#
        );
        assert_eq!(FEATURE_NEW_SESSION, "new_session");
    }

    #[test]
    fn preview_spawn_request_id_round_trips() {
        let msg = ClientMessage::PreviewSpawn {
            repo_id: "r1".to_string(),
            branch_name: "feat".to_string(),
            base_branch: Some("main".to_string()),
            use_worktree: true,
            request_id: Some("pv-1".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""request_id":"pv-1""#), "{json}");
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                ClientMessage::PreviewSpawn { request_id: Some(id), .. } if id == "pv-1"
            ),
            "{decoded:?}"
        );
        let ws = ClientMessage::PreviewWorkspaceSpawn {
            workspace_id: "w1".to_string(),
            branch_name: "feat".to_string(),
            base_branch: None,
            request_id: None,
        };
        let unset = serde_json::to_string(&ws).expect("serialize");
        assert!(!unset.contains("request_id"), "{unset}");
        let old: ClientMessage = serde_json::from_str(
            r#"{"type":"preview_workspace_spawn","workspace_id":"w1","branch_name":"feat","base_branch":null}"#,
        )
        .expect("a workspace preview without request_id decodes");
        assert!(
            matches!(
                &old,
                ClientMessage::PreviewWorkspaceSpawn {
                    request_id: None,
                    ..
                }
            ),
            "{old:?}"
        );
    }

    #[test]
    fn spawn_preview_without_request_id_still_decodes() {
        let preview = r#"{"repo_id":"r1","repo_name":"r1","branch_exists":false,"effective_base":null,"worktree_path":"/wt"}"#;
        let single: DaemonMessage = serde_json::from_str(&format!(
            r#"{{"type":"spawn_preview","repo_id":"r1","branch_name":"feat","preview":{preview}}}"#
        ))
        .expect("a spawn preview without request_id decodes");
        assert!(
            matches!(
                &single,
                DaemonMessage::SpawnPreview {
                    request_id: None,
                    ..
                }
            ),
            "{single:?}"
        );
        let workspace: DaemonMessage = serde_json::from_str(&format!(
            r#"{{"type":"workspace_spawn_preview","workspace_id":"w1","branch_name":"feat","per_member":[{preview}]}}"#
        ))
        .expect("a workspace spawn preview without request_id decodes");
        assert!(
            matches!(
                &workspace,
                DaemonMessage::WorkspaceSpawnPreview {
                    request_id: None,
                    ..
                }
            ),
            "{workspace:?}"
        );
        let echoed = DaemonMessage::WorkspaceSpawnPreview {
            workspace_id: "w1".to_string(),
            branch_name: "feat".to_string(),
            per_member: Vec::new(),
            request_id: Some("pv-2".to_string()),
        };
        let json = serde_json::to_string(&echoed).expect("serialize");
        let back: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(&back, DaemonMessage::WorkspaceSpawnPreview { request_id: Some(id), .. } if id == "pv-2"),
            "{back:?}"
        );
    }

    #[test]
    fn load_scrollback_request_id_is_optional_and_round_trips() {
        let old: ClientMessage =
            serde_json::from_str(r#"{"type":"load_scrollback","session_id":"s1"}"#)
                .expect("a message without request_id decodes");
        assert!(
            matches!(
                &old,
                ClientMessage::LoadScrollback { session_id, request_id: None } if session_id == "s1"
            ),
            "{old:?}"
        );
        let unset = serde_json::to_string(&old).expect("serialize");
        assert!(!unset.contains("request_id"), "{unset}");
        let msg = ClientMessage::LoadScrollback {
            session_id: "s1".to_string(),
            request_id: Some("req-5".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""request_id":"req-5""#), "{json}");
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                ClientMessage::LoadScrollback { session_id, request_id: Some(id) }
                    if session_id == "s1" && id == "req-5"
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn scrollback_request_id_is_optional_and_round_trips() {
        let old: DaemonMessage = serde_json::from_str(
            r#"{"type":"scrollback","session_id":"s1","data_b64":"","truncated":false}"#,
        )
        .expect("a reply without request_id decodes");
        assert!(
            matches!(
                &old,
                DaemonMessage::Scrollback {
                    request_id: None,
                    ..
                }
            ),
            "{old:?}"
        );
        let unset = serde_json::to_string(&old).expect("serialize");
        assert!(!unset.contains("request_id"), "{unset}");
        let msg = DaemonMessage::Scrollback {
            session_id: "s1".to_string(),
            data_b64: "aGk=".to_string(),
            truncated: true,
            request_id: Some("req-6".to_string()),
            forwarder_restarted: false,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""request_id":"req-6""#), "{json}");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                DaemonMessage::Scrollback { session_id, data_b64, truncated: true, request_id: Some(id), .. }
                    if session_id == "s1" && data_b64 == "aGk=" && id == "req-6"
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn scrollback_forwarder_restarted_is_omitted_when_false_and_round_trips() {
        let missing: DaemonMessage = serde_json::from_str(
            r#"{"type":"scrollback","session_id":"s1","data_b64":"","truncated":false,"request_id":"r"}"#,
        )
        .expect("a reply without forwarder_restarted decodes");
        assert!(
            matches!(
                &missing,
                DaemonMessage::Scrollback {
                    forwarder_restarted: false,
                    ..
                }
            ),
            "{missing:?}"
        );
        let unset = serde_json::to_string(&missing).expect("serialize");
        assert!(!unset.contains("forwarder_restarted"), "{unset}");

        let msg = DaemonMessage::Scrollback {
            session_id: "s1".to_string(),
            data_b64: String::new(),
            truncated: false,
            request_id: Some("r".to_string()),
            forwarder_restarted: true,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""forwarder_restarted":true"#), "{json}");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                DaemonMessage::Scrollback {
                    forwarder_restarted: true,
                    ..
                }
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn checkout_confirm_request_id_is_optional_and_round_trips() {
        let old: DaemonMessage = serde_json::from_str(
            r#"{"type":"checkout_confirm_required","repo_id":"r1","branch":"b","dirty_count":2}"#,
        )
        .expect("a prompt without request_id decodes");
        assert!(
            matches!(
                &old,
                DaemonMessage::CheckoutConfirmRequired {
                    dirty_count: 2,
                    request_id: None,
                    ..
                }
            ),
            "{old:?}"
        );
        let unset = serde_json::to_string(&old).expect("serialize");
        assert!(!unset.contains("request_id"), "{unset}");
        let msg = DaemonMessage::CheckoutConfirmRequired {
            repo_id: "r1".to_string(),
            branch: "b".to_string(),
            dirty_count: 3,
            request_id: Some("req-7".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""request_id":"req-7""#), "{json}");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                DaemonMessage::CheckoutConfirmRequired { repo_id, branch, dirty_count: 3, request_id: Some(id) }
                    if repo_id == "r1" && branch == "b" && id == "req-7"
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn failure_replies_carry_an_optional_request_id() {
        let old: DaemonMessage =
            serde_json::from_str(r#"{"type":"error","message":"boom"}"#).expect("old error");
        assert!(
            matches!(&old, DaemonMessage::Error { message, request_id: None, .. } if message == "boom"),
            "{old:?}"
        );
        let json = serde_json::to_string(&old).expect("serialize");
        assert!(!json.contains("request_id"), "{json}");
        let old: DaemonMessage = serde_json::from_str(
            r#"{"type":"action_failed","title":"t","detail":"d","hint":null}"#,
        )
        .expect("old action_failed");
        assert!(
            matches!(
                &old,
                DaemonMessage::ActionFailed {
                    request_id: None,
                    ..
                }
            ),
            "{old:?}"
        );

        for msg in [
            DaemonMessage::Error {
                message: "boom".to_string(),
                request_id: Some("req-4".to_string()),
                code: None,
            },
            DaemonMessage::ActionFailed {
                title: "t".to_string(),
                detail: "d".to_string(),
                hint: None,
                request_id: Some("req-4".to_string()),
            },
        ] {
            let json = serde_json::to_string(&msg).expect("serialize");
            assert!(json.contains(r#""request_id":"req-4""#), "{json}");
            let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
            assert!(
                matches!(
                    &decoded,
                    DaemonMessage::Error { request_id: Some(id), .. }
                        | DaemonMessage::ActionFailed { request_id: Some(id), .. } if id == "req-4"
                ),
                "{decoded:?}"
            );
        }
    }

    #[test]
    fn session_updated_request_id_is_optional_and_round_trips() {
        let session = serde_json::json!({
            "id": "s1",
            "label": "s1",
            "kind": "single",
            "members": [],
            "status": "idle",
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
            "recent_actions": [],
            "agent": "claude",
        });
        let old = serde_json::json!({ "type": "session_updated", "session": session });
        let decoded: DaemonMessage = serde_json::from_value(old).expect("broadcast shape decodes");
        assert!(
            matches!(
                decoded,
                DaemonMessage::SessionUpdated {
                    request_id: None,
                    ..
                }
            ),
            "{decoded:?}"
        );
        let json = serde_json::to_string(&decoded).expect("serialize");
        assert!(!json.contains("request_id"), "{json}");

        let reply = serde_json::json!({
            "type": "session_updated",
            "session": session,
            "request_id": "req-3",
        });
        let decoded: DaemonMessage = serde_json::from_value(reply).expect("reply decodes");
        let json = serde_json::to_string(&decoded).expect("serialize");
        assert!(json.contains(r#""request_id":"req-3""#), "{json}");
        match decoded {
            DaemonMessage::SessionUpdated {
                session,
                request_id,
            } => {
                assert_eq!(session.id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-3"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn handshake_without_supported_versions_falls_back_to_scalar() {
        let json = r#"{"protocol_version":22,"port":40123,"auth_token":"t","pid":7}"#;
        let handshake: DaemonHandshake =
            serde_json::from_str(json).expect("decode a handshake without supported_versions");
        assert_eq!(handshake.supported_versions, Vec::<u32>::new());
        assert_eq!(handshake.supported(), vec![22]);
    }

    #[test]
    fn handshake_supported_versions_round_trip() {
        let handshake = DaemonHandshake {
            protocol_version: 23,
            port: 40123,
            auth_token: "t".to_owned(),
            pid: 7,
            supported_versions: vec![23],
            build_version: String::new(),
        };
        let json = serde_json::to_string(&handshake).expect("encode handshake");
        let decoded: DaemonHandshake = serde_json::from_str(&json).expect("decode handshake");
        assert_eq!(decoded.supported_versions, vec![23]);
        assert_eq!(decoded.supported(), vec![23]);
        assert_eq!(decoded.protocol_version, 23);
    }

    #[test]
    fn file_snapshot_unavailable_is_optional_and_absorbs_unknown_kinds() {
        let plain: DaemonMessage = serde_json::from_str(
            r#"{"type":"file_snapshot","id":"g1","repo_id":"r1","path":"a.txt","against":null,"old":"a\n","new":"b\n","language":"plaintext"}"#,
        )
        .expect("a snapshot without unavailable decodes");
        assert!(
            matches!(
                &plain,
                DaemonMessage::FileSnapshot { old, new, unavailable: None, .. }
                    if old == "a\n" && new == "b\n"
            ),
            "{plain:?}"
        );
        let json = serde_json::to_string(&plain).expect("serialize");
        assert!(!json.contains("unavailable"), "{json}");

        for reason in [
            SnapshotUnavailable::Binary,
            SnapshotUnavailable::TooLarge {
                bytes: 3 * 1024 * 1024,
                limit: 2 * 1024 * 1024,
            },
        ] {
            let message = DaemonMessage::FileSnapshot {
                id: "g1".to_string(),
                repo_id: "r1".to_string(),
                path: "a.bin".to_string(),
                against: Some("HEAD".to_string()),
                old: String::new(),
                new: String::new(),
                language: "plaintext".to_string(),
                unavailable: Some(reason.clone()),
                worktree_path: None,
            };
            let json = serde_json::to_string(&message).expect("serialize");
            let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
            assert!(
                matches!(
                    &decoded,
                    DaemonMessage::FileSnapshot { unavailable: Some(got), .. } if got == &reason
                ),
                "{decoded:?}"
            );
        }

        // The wire shape the clients read.
        let oversized: DaemonMessage = serde_json::from_str(
            r#"{"type":"file_snapshot","id":"g1","repo_id":"r1","path":"a.bin","against":null,"old":"","new":"","language":"plaintext","unavailable":{"kind":"too_large","bytes":3145728,"limit":2097152}}"#,
        )
        .expect("decode a too_large reason");
        assert!(
            matches!(
                &oversized,
                DaemonMessage::FileSnapshot {
                    unavailable: Some(SnapshotUnavailable::TooLarge {
                        bytes: 3_145_728,
                        limit: 2_097_152,
                    }),
                    ..
                }
            ),
            "{oversized:?}"
        );

        // A reason from a newer daemon must not break the containing message,
        // whether or not it carries fields this build has never heard of.
        for reason in [
            r#"{"kind":"moon_phase"}"#,
            r#"{"kind":"lfs","oid":"x","n":3}"#,
        ] {
            let json = format!(
                r#"{{"type":"file_snapshot","id":"g1","repo_id":"r1","path":"a.bin","against":null,"old":"","new":"","language":"plaintext","unavailable":{reason}}}"#
            );
            let unknown: DaemonMessage =
                serde_json::from_str(&json).expect("decode an unknown reason");
            assert!(
                matches!(
                    &unknown,
                    DaemonMessage::FileSnapshot {
                        unavailable: Some(SnapshotUnavailable::Unknown),
                        ..
                    }
                ),
                "{unknown:?}"
            );
        }
    }

    #[test]
    fn session_end_round_trips() {
        for end in [
            SessionEnd::Exited { code: -1 },
            SessionEnd::Exited { code: 3 },
            SessionEnd::StoppedByUser,
            SessionEnd::TracerLost,
            SessionEnd::DaemonShutdown,
        ] {
            let json = serde_json::to_string(&end).expect("encode");
            let back: SessionEnd = serde_json::from_str(&json).expect("decode");
            assert_eq!(back, end, "{json}");
        }
        assert_eq!(
            serde_json::to_string(&SessionEnd::Exited { code: 3 }).expect("encode"),
            r#"{"type":"exited","code":3}"#
        );
        assert!(SessionEnd::TracerLost.is_unexpected());
        assert!(!SessionEnd::Exited { code: -1 }.is_unexpected());
        assert!(!SessionEnd::StoppedByUser.is_unexpected());
        assert!(!SessionEnd::DaemonShutdown.is_unexpected());
    }

    #[test]
    fn unknown_session_end_is_unknown() {
        let end: SessionEnd =
            serde_json::from_str(r#"{"type":"eaten_by_grue"}"#).expect("decode unknown end");
        assert_eq!(end, SessionEnd::Unknown);
        assert!(!end.is_unexpected());
    }

    #[test]
    fn unknown_history_source_is_unknown() {
        let source: HistorySource =
            serde_json::from_str(r#""carrier_pigeon""#).expect("decode unknown source");
        assert_eq!(source, HistorySource::Unknown);
        assert_eq!(
            serde_json::from_str::<HistorySource>(r#""tracer_log""#).expect("decode"),
            HistorySource::TracerLog
        );
    }

    #[test]
    fn minimal_history_entry_decodes() {
        let json = r#"{
            "session_id": "s1",
            "label": "repo:main",
            "kind": "single",
            "mode": "interactive",
            "agent": "claude",
            "members": [],
            "ended_at": "2026-09-27T10:00:00Z",
            "end": {"type": "tracer_lost"},
            "source": "record"
        }"#;
        let entry: HistoryEntry = serde_json::from_str(json).expect("decode minimal entry");
        assert_eq!(entry.session_id, "s1");
        assert_eq!(entry.end, SessionEnd::TracerLost);
        assert_eq!(entry.source, HistorySource::Record);
        assert_eq!(entry.spawn_config, None);
        assert_eq!(entry.started_at, None);
        assert_eq!(entry.conversation_id, None);
        assert_eq!(entry.agent, Some(claude_id()));
        assert_eq!(entry.recovered_at, None);
    }

    /// Decode `json` as `T` and check it re-encodes to the same JSON value.
    fn assert_round_trip<T: Serialize + serde::de::DeserializeOwned>(json: &str) -> T {
        let decoded: T = serde_json::from_str(json).expect("decode contract json");
        let expected: serde_json::Value = serde_json::from_str(json).expect("contract is json");
        assert_eq!(
            serde_json::to_value(&decoded).expect("encode"),
            expected,
            "re-encoding changes the wire shape"
        );
        decoded
    }

    #[test]
    fn list_session_history_matches_the_wire_contract() {
        let msg: ClientMessage =
            assert_round_trip(r#"{"type":"list_session_history","request_id":"r1"}"#);
        assert!(matches!(
            msg,
            ClientMessage::ListSessionHistory { request_id: Some(ref id) } if id == "r1"
        ));
    }

    #[test]
    fn list_presets_round_trips_its_request_id() {
        let msg: ClientMessage = assert_round_trip(
            r#"{"type":"list_presets","target":{"kind":"repo","repo_id":"r1"},"request_id":"p1"}"#,
        );
        assert!(matches!(
            msg,
            ClientMessage::ListPresets { request_id: Some(ref id), .. } if id == "p1"
        ));
    }

    #[test]
    fn list_presets_without_a_request_id_decodes() {
        let msg: ClientMessage = serde_json::from_str(
            r#"{"type":"list_presets","target":{"kind":"repo","repo_id":"r1"}}"#,
        )
        .expect("decode");
        assert!(matches!(
            msg,
            ClientMessage::ListPresets {
                request_id: None,
                ..
            }
        ));
        assert_round_trip::<ClientMessage>(
            r#"{"type":"list_presets","target":{"kind":"repo","repo_id":"r1"},"request_id":null}"#,
        );
    }

    #[test]
    fn presets_round_trips_its_request_id() {
        let msg: DaemonMessage = assert_round_trip(
            r#"{"type":"presets","target":{"kind":"repo","repo_id":"r1"},"entries":[],"request_id":"p1"}"#,
        );
        assert!(matches!(
            msg,
            DaemonMessage::Presets { request_id: Some(ref id), .. } if id == "p1"
        ));
    }

    #[test]
    fn presets_without_a_request_id_decodes() {
        let msg: DaemonMessage = serde_json::from_str(
            r#"{"type":"presets","target":{"kind":"repo","repo_id":"r1"},"entries":[]}"#,
        )
        .expect("decode");
        assert!(matches!(
            msg,
            DaemonMessage::Presets {
                request_id: None,
                ..
            }
        ));
        assert_round_trip::<DaemonMessage>(
            r#"{"type":"presets","target":{"kind":"repo","repo_id":"r1"},"entries":[],"request_id":null}"#,
        );
    }

    const SESSION_HISTORY_JSON: &str = r#"{"type":"session_history","request_id":"r1","items":[
      {"entry":{"session_id":"f6216fc2-54b1-497c-a257-7c297f7d9859","label":"yaat:main","kind":"workspace","mode":"interactive","agent":"claude",
                "spawn_config":{"target":{"kind":"workspace","workspace_id":"ws1","branch_name":"main","base_branch":null,
                                          "use_worktree":false,"worktree_reuse":"reuse","existing_worktrees":[]},
                                "mode":"interactive","dangerously_skip_permissions":true,
                                "agent":{"agent":"claude","options":{"permission_mode":null}},"extra_env":[]},
                "members":[{"repo_id":"repo-yaat","repo_name":"yaat","branch":"main","worktree_path":"D:\\yaat"}],
                "workspace_id":"ws1",
                "primary_cwd":"D:\\yaat","current_cwd":null,"program_name":"claude",
                "started_at":"2026-09-27T11:09:41Z","ended_at":"2026-09-27T18:29:06Z",
                "end":{"type":"tracer_lost"},"conversation_id":null,"source":"tracer_log","recovered_at":null,
                "end_time_known":true,"import_rev":1},
       "candidates":[{"id":"85573bb1-c581-489e-baaa-94d5a384744c","last_active":"2026-09-27T18:27:37Z","title":"Fix the …"}],
       "folder_is_git_repo":true,"folder_repo_id":"repo-yaat","shell_resume":false}
    ]}"#;

    #[test]
    fn session_history_matches_the_wire_contract() {
        let msg: DaemonMessage = assert_round_trip(SESSION_HISTORY_JSON);
        let DaemonMessage::SessionHistory { request_id, items } = msg else {
            panic!("decoded as another message");
        };
        assert_eq!(request_id.as_deref(), Some("r1"));
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.entry.end, SessionEnd::TracerLost);
        assert_eq!(item.entry.source, HistorySource::TracerLog);
        assert_eq!(
            item.candidates[0].id,
            "85573bb1-c581-489e-baaa-94d5a384744c"
        );
        assert_eq!(item.candidates[0].title.as_deref(), Some("Fix the …"));
        assert!(item.folder_is_git_repo);
        assert_eq!(item.folder_repo_id.as_deref(), Some("repo-yaat"));
        assert!(!item.shell_resume, "this entry's shell cannot resume it");
    }

    const IMPORTED_ENTRY_PREFIX: &str = r#"{"session_id":"s1","label":"","kind":"standalone","mode":"plain_shell",
        "agent":null,"spawn_config":null,"members":[],"workspace_id":null,"primary_cwd":"D:\\",
        "current_cwd":"D:\\","program_name":"pwsh","started_at":"2026-09-27T10:31:00Z",
        "ended_at":"2026-09-27T10:31:05Z","end":{"type":"tracer_lost"},"conversation_id":null,
        "source":"tracer_log","recovered_at":null"#;

    #[test]
    fn history_entry_defaults_end_time_known_and_import_rev_when_absent() {
        let json = format!("{IMPORTED_ENTRY_PREFIX}}}");
        let entry: HistoryEntry = serde_json::from_str(&json).expect("decode");
        assert!(entry.end_time_known, "absent end_time_known means true");
        assert_eq!(entry.import_rev, 0);
        let encoded = serde_json::to_value(&entry).expect("encode");
        assert_eq!(encoded["end_time_known"], serde_json::json!(true));
        assert_eq!(encoded["import_rev"], serde_json::json!(0));
        let again: HistoryEntry = serde_json::from_value(encoded).expect("decode again");
        assert_eq!(again, entry);
    }

    #[test]
    fn history_entry_round_trips_end_time_known_and_import_rev() {
        let json = format!(r#"{IMPORTED_ENTRY_PREFIX},"end_time_known":false,"import_rev":1}}"#);
        let entry: HistoryEntry = assert_round_trip(&json);
        assert!(!entry.end_time_known);
        assert_eq!(entry.import_rev, 1);
    }

    #[test]
    fn session_history_broadcast_carries_a_null_request_id() {
        let json = serde_json::to_value(DaemonMessage::SessionHistory {
            request_id: None,
            items: Vec::new(),
        })
        .expect("encode");
        assert_eq!(
            json,
            serde_json::json!({"type": "session_history", "request_id": null, "items": []})
        );
    }

    #[test]
    fn recover_sessions_matches_the_wire_contract() {
        let json = r#"{"type":"recover_sessions","request_id":"r2","items":[
          {"history_id":"h1","conversation_id":null,"how":{"type":"agent"}},
          {"history_id":"h2","conversation_id":"85573bb1","how":{"type":"register_repo_then_agent","path":"D:\\foo"}},
          {"history_id":"h3","conversation_id":"85573bb1","how":{"type":"shell_resume"}},
          {"history_id":"h4","conversation_id":null,"how":{"type":"shell"}}
        ]}"#;
        let msg: ClientMessage = assert_round_trip(json);
        let ClientMessage::RecoverSessions { request_id, items } = msg else {
            panic!("decoded as another message");
        };
        assert_eq!(request_id.as_deref(), Some("r2"));
        let hows: Vec<RecoverAs> = items.into_iter().map(|item| item.how).collect();
        assert_eq!(
            hows,
            [
                RecoverAs::Agent,
                RecoverAs::RegisterRepoThenAgent {
                    path: r"D:\foo".to_owned()
                },
                RecoverAs::ShellResume,
                RecoverAs::Shell,
            ]
        );
    }

    #[test]
    fn unknown_recovery_kind_decodes_as_unknown() {
        let item: RecoverItem = serde_json::from_str(
            r#"{"history_id":"h1","conversation_id":null,"how":{"type":"teleport","to":"mars"}}"#,
        )
        .expect("decode");
        assert_eq!(item.how, RecoverAs::Unknown);
    }

    #[test]
    fn recover_result_matches_the_wire_contract() {
        let json = r#"{"type":"recover_result","request_id":"r2","results":[
          {"history_id":"h1","session_id":"new-1","error":null},
          {"history_id":"h2","session_id":null,"error":"worktree D:\\x could not be recreated: gone"}
        ]}"#;
        let msg: DaemonMessage = assert_round_trip(json);
        let DaemonMessage::RecoverResult {
            request_id,
            results,
        } = msg
        else {
            panic!("decoded as another message");
        };
        assert_eq!(request_id.as_deref(), Some("r2"));
        assert_eq!(results[0].session_id.as_deref(), Some("new-1"));
        assert_eq!(results[1].session_id, None);
        assert!(results[1].error.is_some());
    }

    #[test]
    fn inbound_parser_knows_session_history() {
        let parsed = InboundDaemonMessage::from_json_str(SESSION_HISTORY_JSON).expect("parse");
        let InboundDaemonMessage::Known(msg) = parsed else {
            panic!("session_history parsed as unknown");
        };
        assert!(matches!(*msg, DaemonMessage::SessionHistory { .. }));
    }

    #[test]
    fn resume_conversation_and_add_dirs_default_when_absent() {
        let req: SpawnRequest = serde_json::from_str(
            r#"{"label":null,"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"interactive",
                "initial_prompt":null,"dangerously_skip_permissions":false,
                "agent":{"agent":"claude","options":{}}}"#,
        )
        .expect("decode a request from an older client");
        assert_eq!(req.resume_conversation, None);
        assert_eq!(
            req.target,
            SpawnTarget::Standalone {
                cwd: Some(r"D:\x".to_owned()),
                add_dirs: Vec::new()
            }
        );
        let json = serde_json::to_value(&req).expect("encode");
        assert!(json.get("resume_conversation").is_none(), "{json}");
    }

    /// A minimal snapshot a daemon that predates `status_since` sends.
    const SNAPSHOT_WITHOUT_STATUS_SINCE: &str = r#"{"id":"s1","label":"repo","kind":"single","members":[],"status":"awaiting_input","mode":"interactive","started_at":"2026-01-01T00:00:00Z","exit_code":null,"metrics":{"input_tokens":0,"output_tokens":0,"cost_usd":0.0,"last_activity_at":null},"recent_actions":[],"agent":"claude"}"#;

    #[test]
    fn session_snapshot_status_since_round_trips() {
        let json = r#"{"id":"s1","label":"repo","kind":"single","members":[],"status":"awaiting_input","status_since":"2026-01-02T03:04:05Z","mode":"interactive","started_at":"2026-01-01T00:00:00Z","exit_code":null,"metrics":{"input_tokens":0,"output_tokens":0,"cost_usd":0.0,"last_activity_at":null},"recent_actions":[],"agent":"claude"}"#;
        let snapshot: SessionSnapshot =
            serde_json::from_str(json).expect("a stamped snapshot decodes");
        let stamp = snapshot.status_since.expect("the stamp decodes");
        assert_eq!(stamp.to_rfc3339(), "2026-01-02T03:04:05+00:00");
        let encoded = serde_json::to_string(&snapshot).expect("encodes");
        let back: SessionSnapshot = serde_json::from_str(&encoded).expect("round-trips");
        assert_eq!(back, snapshot, "the stamp survives a round trip");
    }

    #[test]
    fn session_snapshot_round_trips_the_busy_exclusion() {
        let mut snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("a snapshot decodes");
        snapshot.busy_excluded = true;
        let encoded = serde_json::to_string(&snapshot).expect("encodes");
        assert!(encoded.contains(r#""busy_excluded":true"#), "{encoded}");
        let back: SessionSnapshot = serde_json::from_str(&encoded).expect("round-trips");
        assert!(back.busy_excluded, "the flag survives a round trip");
    }

    #[test]
    fn set_session_busy_excluded_round_trips() {
        let decoded: ClientMessage = assert_round_trip(
            r#"{"type":"set_session_busy_excluded","session_id":"s1","excluded":true}"#,
        );
        assert!(
            matches!(
                &decoded,
                ClientMessage::SetSessionBusyExcluded { session_id, excluded: true } if session_id == "s1"
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn duplicate_session_without_carry_decodes_false() {
        let old: ClientMessage =
            serde_json::from_str(r#"{"type":"duplicate_session","session_id":"s1"}"#)
                .expect("a message without carry_busy_excluded decodes");
        assert!(
            matches!(
                &old,
                ClientMessage::DuplicateSession {
                    carry_busy_excluded: false,
                    ..
                }
            ),
            "{old:?}"
        );
        let carried: ClientMessage = serde_json::from_str(
            r#"{"type":"duplicate_session","session_id":"s1","carry_busy_excluded":true}"#,
        )
        .expect("a message with carry_busy_excluded decodes");
        assert!(
            matches!(
                &carried,
                ClientMessage::DuplicateSession {
                    carry_busy_excluded: true,
                    ..
                }
            ),
            "{carried:?}"
        );
    }

    #[test]
    fn duplicate_session_same_checkout_round_trips_and_defaults_false() {
        let msg = ClientMessage::DuplicateSession {
            session_id: "s1".to_string(),
            request_id: None,
            carry_busy_excluded: true,
            same_checkout: true,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""same_checkout":true"#), "{json}");
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                ClientMessage::DuplicateSession {
                    same_checkout: true,
                    ..
                }
            ),
            "{decoded:?}"
        );
        let old: ClientMessage =
            serde_json::from_str(r#"{"type":"duplicate_session","session_id":"s1"}"#)
                .expect("a message without same_checkout decodes");
        assert!(
            matches!(
                &old,
                ClientMessage::DuplicateSession {
                    same_checkout: false,
                    ..
                }
            ),
            "{old:?}"
        );
    }

    #[test]
    fn history_entry_without_the_busy_flag_decodes_false() {
        let old = format!("{IMPORTED_ENTRY_PREFIX}}}");
        let entry: HistoryEntry = serde_json::from_str(&old).expect("decode an older entry");
        assert!(!entry.busy_excluded);
        let encoded = serde_json::to_value(&entry).expect("encode");
        assert!(encoded.get("busy_excluded").is_none(), "{encoded}");

        let json = format!(
            r#"{IMPORTED_ENTRY_PREFIX},"end_time_known":true,"import_rev":0,"busy_excluded":true}}"#
        );
        let entry: HistoryEntry = assert_round_trip(&json);
        assert!(entry.busy_excluded);
    }

    #[test]
    fn session_snapshot_without_status_since_decodes() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert_eq!(snapshot.status_since, None, "an absent stamp reads as None");
        assert_eq!(snapshot.status_seq, 0, "an absent sequence reads as 0");
    }

    #[test]
    fn session_snapshot_without_status_label_decodes() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert_eq!(snapshot.status_label, StatusLabel::Unknown);
        let json = serde_json::to_value(SessionSnapshot {
            status_label: StatusLabel::AwaitingInput,
            ..snapshot
        })
        .expect("encode");
        assert_eq!(
            json.get("status_label"),
            Some(&serde_json::json!("awaiting_input"))
        );
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert_eq!(
            back.status_label,
            StatusLabel::AwaitingInput,
            "the label round-trips"
        );
    }

    #[test]
    fn an_unknown_status_label_decodes_as_unknown() {
        let json = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(
            r#""agent":"claude""#,
            r#""agent":"claude","status_label":"some_future_label""#,
        );
        let snapshot: SessionSnapshot = serde_json::from_str(&json).expect("decodes");
        assert_eq!(snapshot.status_label, StatusLabel::Unknown);
    }

    /// The fixture snapshot with `status`, every lifecycle flag off and no
    /// background work.
    fn labelled(status: SessionStatus) -> SessionSnapshot {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        SessionSnapshot { status, ..snapshot }
    }

    #[test]
    fn status_label_inactive_wins_over_everything() {
        let snapshot = SessionSnapshot {
            is_inactive: true,
            is_abandoned: true,
            is_orphan: true,
            ..labelled(SessionStatus::Working)
        };
        assert_eq!(status_label(&snapshot), StatusLabel::Inactive);
    }

    #[test]
    fn status_label_abandoned_over_orphan() {
        let snapshot = SessionSnapshot {
            is_abandoned: true,
            is_orphan: true,
            ..labelled(SessionStatus::Working)
        };
        assert_eq!(status_label(&snapshot), StatusLabel::Abandoned);
    }

    #[test]
    fn status_label_orphan_over_status() {
        let snapshot = SessionSnapshot {
            is_orphan: true,
            ..labelled(SessionStatus::Idle)
        };
        assert_eq!(status_label(&snapshot), StatusLabel::Orphan);
    }

    #[test]
    fn status_label_spawning_is_starting() {
        assert_eq!(
            status_label(&labelled(SessionStatus::Spawning)),
            StatusLabel::Starting
        );
    }

    #[test]
    fn status_label_awaiting_input() {
        assert_eq!(
            status_label(&labelled(SessionStatus::AwaitingInput)),
            StatusLabel::AwaitingInput
        );
    }

    #[test]
    fn status_label_working() {
        for background in [false, true] {
            let snapshot = SessionSnapshot {
                background,
                ..labelled(SessionStatus::Working)
            };
            assert_eq!(
                status_label(&snapshot),
                StatusLabel::Working,
                "background {background}"
            );
        }
    }

    #[test]
    fn status_label_idle_with_background_work() {
        let snapshot = SessionSnapshot {
            background: true,
            ..labelled(SessionStatus::Idle)
        };
        assert_eq!(status_label(&snapshot), StatusLabel::Background);
    }

    #[test]
    fn status_label_idle() {
        assert_eq!(
            status_label(&labelled(SessionStatus::Idle)),
            StatusLabel::Idle
        );
    }

    #[test]
    fn status_label_error() {
        assert_eq!(
            status_label(&labelled(SessionStatus::Error)),
            StatusLabel::Error
        );
    }

    #[test]
    fn status_label_stopped_with_and_without_exit_code() {
        for exit_code in [Some(0), Some(3), None] {
            let snapshot = SessionSnapshot {
                exit_code,
                ..labelled(SessionStatus::Stopped)
            };
            assert_eq!(
                status_label(&snapshot),
                StatusLabel::Stopped,
                "exit {exit_code:?}"
            );
        }
    }

    #[test]
    fn session_snapshot_status_seq_round_trips() {
        let mut snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        snapshot.status_seq = 7;
        let json = serde_json::to_string(&snapshot).expect("serialize");
        assert!(json.contains(r#""status_seq":7"#), "{json}");
        let decoded: SessionSnapshot = serde_json::from_str(&json).expect("decode");
        assert_eq!(decoded.status_seq, 7);
    }

    #[test]
    fn error_without_code_decodes_and_omits_it() {
        let old: DaemonMessage =
            serde_json::from_str(r#"{"type":"error","message":"boom"}"#).expect("old error");
        assert!(
            matches!(&old, DaemonMessage::Error { code: None, .. }),
            "{old:?}"
        );
        let json = serde_json::to_string(&old).expect("serialize");
        assert!(!json.contains("code"), "{json}");
    }

    #[test]
    fn error_with_code_round_trips() {
        let error = DaemonMessage::Error {
            message: "unknown session: s1".to_owned(),
            request_id: Some("req-4".to_owned()),
            code: Some(error_codes::NOT_FOUND.to_owned()),
        };
        let json = serde_json::to_string(&error).expect("serialize");
        assert!(json.contains(r#""code":"not_found""#), "{json}");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("decode");
        assert!(
            matches!(
                &decoded,
                DaemonMessage::Error { code: Some(code), request_id: Some(id), .. }
                    if code == "not_found" && id == "req-4"
            ),
            "{decoded:?}"
        );
    }

    fn inbound(json: &str) -> InboundClientMessage {
        InboundClientMessage::from_json_str(json).expect("valid JSON")
    }

    #[test]
    fn inbound_request_id_reads_a_top_level_string_only() {
        assert_eq!(
            inbound(r#"{"type":"future_thing","request_id":"r1"}"#).request_id(),
            Some("r1")
        );
        assert_eq!(
            inbound(r#"{"type":"future_thing","request_id":7}"#).request_id(),
            None
        );
        assert_eq!(inbound(r#"{"type":"future_thing"}"#).request_id(), None);
        assert_eq!(
            inbound(r#"{"type":"future_thing","body":{"request_id":"r1"}}"#).request_id(),
            None
        );
        assert_eq!(inbound(r#"{"type":"list_repos"}"#).request_id(), None);
    }

    #[test]
    fn inbound_names_known_type_tells_a_bad_field_from_an_unknown_type() {
        assert!(!inbound(r#"{"type":"future_thing","request_id":"r1"}"#).names_known_type());
        assert!(
            inbound(r#"{"type":"stop_session","session_id":7,"request_id":"r1"}"#)
                .names_known_type()
        );
        assert!(!inbound(r#"{"request_id":"r1"}"#).names_known_type());
        assert!(!inbound(r#"{"type":"list_repos"}"#).names_known_type());
    }

    #[test]
    fn a_pending_question_without_option_descriptions_decodes_with_none() {
        let question: PendingQuestion = serde_json::from_str(
            r#"{"question":"Which branch?","header":"","options":["main","dev"],"multi_select":false}"#,
        )
        .expect("a question from a daemon that predates descriptions");
        assert_eq!(question.option_descriptions, Vec::<String>::new());
        assert_eq!(question.options, ["main", "dev"]);
    }

    #[test]
    fn a_pending_question_without_preview_reads_false() {
        // The JSON a daemon before previews sends.
        let question: PendingQuestion = serde_json::from_str(
            r#"{"question":"Which branch?","header":"","options":["main","dev"],"multi_select":false}"#,
        )
        .expect("a question from a daemon that predates previews");
        assert!(!question.preview);
    }

    #[test]
    fn pending_input_round_trips() {
        let cases = vec![
            PendingInput::Question {
                questions: vec![
                    PendingQuestion {
                        question: "Do you prefer tea or coffee?".to_owned(),
                        header: "Drink".to_owned(),
                        options: vec!["Tea".to_owned(), "Coffee".to_owned()],
                        option_descriptions: vec!["Hot leaves.".to_owned(), String::new()],
                        multi_select: true,
                        preview: false,
                    },
                    PendingQuestion {
                        question: "Which editor?".to_owned(),
                        header: String::new(),
                        options: Vec::new(),
                        option_descriptions: Vec::new(),
                        multi_select: false,
                        preview: false,
                    },
                ],
            },
            PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: "echo hi > out.txt".to_owned(),
            },
            PendingInput::PlanApproval {
                plan: Some("1. Print toasty".to_owned()),
            },
            PendingInput::PlanApproval { plan: None },
            PendingInput::Other {
                message: "linear: which issue?".to_owned(),
            },
            PendingInput::Unknown,
        ];
        for original in cases {
            let json = serde_json::to_string(&original).expect("serialize");
            let decoded: PendingInput = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(original, decoded, "{json}");
        }

        let kinds = [
            (
                PendingInput::Question {
                    questions: Vec::new(),
                },
                "question",
            ),
            (
                PendingInput::Permission {
                    tool_name: "Bash".to_owned(),
                    summary: String::new(),
                },
                "permission",
            ),
            (PendingInput::PlanApproval { plan: None }, "plan_approval"),
            (
                PendingInput::Other {
                    message: String::new(),
                },
                "other",
            ),
        ];
        for (input, kind) in kinds {
            let json = serde_json::to_value(&input).expect("encode");
            assert_eq!(json["kind"].as_str(), Some(kind), "{json}");
        }
    }

    #[test]
    fn unknown_pending_kind_decodes_as_unknown() {
        let unknown: PendingInput = serde_json::from_str(r#"{"kind":"future_thing","x":1}"#)
            .expect("an unknown kind decodes to Unknown");
        assert_eq!(unknown, PendingInput::Unknown);

        // A kind from a newer daemon must not fail the containing snapshot.
        let json = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(
            r#""agent":"claude""#,
            r#""agent":"claude","pending_input":{"kind":"future_thing","x":1}"#,
        );
        let snapshot: SessionSnapshot = serde_json::from_str(&json).expect("decodes");
        assert_eq!(snapshot.pending_input, Some(PendingInput::Unknown));
    }

    #[test]
    fn snapshot_without_pending_input_decodes() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert_eq!(
            snapshot.pending_input, None,
            "a snapshot from before the field reads as None"
        );
    }

    #[test]
    fn snapshot_without_background_decodes() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert!(
            !snapshot.background,
            "a snapshot from before the field reads as no background work"
        );
        let json = serde_json::to_value(SessionSnapshot {
            background: true,
            ..snapshot
        })
        .expect("encode");
        assert_eq!(json.get("background"), Some(&serde_json::json!(true)));
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert!(back.background, "the flag round-trips");
    }

    #[test]
    fn a_session_snapshot_without_turn_unconfirmed_reads_false() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert!(
            !snapshot.turn_unconfirmed,
            "a snapshot from before the field reads as a confirmed turn"
        );
        let json = serde_json::to_value(SessionSnapshot {
            turn_unconfirmed: true,
            ..snapshot
        })
        .expect("encode");
        assert_eq!(json.get("turn_unconfirmed"), Some(&serde_json::json!(true)));
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert!(back.turn_unconfirmed, "the flag round-trips");
    }

    /// A subagent snapshot with its id, depth and state set and nothing else.
    fn listed_subagent(agent_id: &str, depth: u8) -> SubagentSnapshot {
        SubagentSnapshot {
            agent_id: agent_id.to_owned(),
            parent_agent_id: None,
            depth,
            agent_type: None,
            description: None,
            model: None,
            effort: None,
            state: AgentState::Running,
            end_status: None,
            started_at: None,
            finished_at: None,
        }
    }

    #[test]
    fn a_full_subagent_snapshot_round_trips() {
        let subagent = SubagentSnapshot {
            agent_id: "a1b2".to_owned(),
            parent_agent_id: Some("a0".to_owned()),
            depth: 2,
            agent_type: Some("Explore".to_owned()),
            description: Some("Map the gate".to_owned()),
            model: Some("opus".to_owned()),
            effort: Some("high".to_owned()),
            state: AgentState::Running,
            end_status: Some("completed".to_owned()),
            started_at: Some(Utc::now()),
            finished_at: Some(Utc::now()),
        };
        let json = serde_json::to_value(&subagent).expect("encode");
        for field in [
            "agent_id",
            "parent_agent_id",
            "depth",
            "agent_type",
            "description",
            "model",
            "effort",
            "state",
            "end_status",
            "started_at",
            "finished_at",
        ] {
            assert!(json.get(field).is_some(), "{field} is on the wire: {json}");
        }
        assert_eq!(json.get("state"), Some(&serde_json::json!("running")));
        let back: SubagentSnapshot = serde_json::from_value(json).expect("decode");
        assert_eq!(back, subagent, "every field round-trips");
    }

    #[test]
    fn a_session_snapshot_without_subagents_decodes_with_an_empty_list() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert!(
            snapshot.subagents.is_empty(),
            "a snapshot from before the field lists no subagents"
        );
    }

    #[test]
    fn an_empty_subagent_list_is_left_out_of_a_session_snapshot() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        let json = serde_json::to_value(SessionSnapshot {
            subagents: Vec::new(),
            ..snapshot
        })
        .expect("encode");
        assert!(json.get("subagents").is_none(), "{json}");

        let listed = vec![listed_subagent("a1", 1), listed_subagent("a2", 2)];
        let json = serde_json::to_value(SessionSnapshot {
            subagents: listed.clone(),
            ..labelled(SessionStatus::Working)
        })
        .expect("encode");
        assert_eq!(
            json.get("subagents")
                .and_then(|list| list.as_array().map(Vec::len)),
            Some(2),
            "{json}"
        );
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert_eq!(back.subagents, listed, "tree order round-trips");
    }

    #[test]
    fn an_empty_resumed_from_stays_off_the_wire_and_a_list_round_trips() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert!(
            snapshot.resumed_from.is_empty(),
            "a snapshot without the field reads as no predecessor"
        );
        let json = serde_json::to_value(&snapshot).expect("encode");
        assert!(json.get("resumed_from").is_none(), "{json}");

        let lineage = vec!["older".to_owned(), "newer".to_owned()];
        let json = serde_json::to_value(SessionSnapshot {
            resumed_from: lineage.clone(),
            ..snapshot
        })
        .expect("encode");
        assert_eq!(
            json.get("resumed_from"),
            Some(&serde_json::json!(["older", "newer"]))
        );
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert_eq!(back.resumed_from, lineage, "oldest first");
    }

    #[test]
    fn snapshot_without_role_reads_as_normal() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        assert_eq!(
            snapshot.role,
            SessionRole::Normal,
            "a snapshot from before the field is an ordinary session"
        );
    }

    #[test]
    fn an_account_login_role_round_trips() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
        let json = serde_json::to_value(SessionSnapshot {
            role: SessionRole::AccountLogin,
            ..snapshot
        })
        .expect("encode");
        assert_eq!(json.get("role"), Some(&serde_json::json!("account_login")));
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert_eq!(back.role, SessionRole::AccountLogin, "the role round-trips");
    }

    #[test]
    fn an_unknown_role_still_decodes_the_snapshot() {
        let json = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(
            r#""agent":"claude""#,
            r#""agent":"claude","role":"some_future_role""#,
        );
        let snapshot: SessionSnapshot = serde_json::from_str(&json).expect("decodes");
        assert_eq!(
            snapshot.role,
            SessionRole::Unknown,
            "a role from a newer daemon does not fail the snapshot"
        );
    }

    #[test]
    fn secret_env_keys_defaults_empty_and_is_not_serialized_when_empty() {
        // A client that predates the field sends no `secret_env_keys`.
        let req: SpawnRequest = serde_json::from_str(
            r#"{"label":null,"target":{"kind":"single","repo_id":"r1","branch_name":"main","base_branch":null,"use_worktree":false},"mode":"interactive","initial_prompt":null,"dangerously_skip_permissions":false,"agent":{"agent":"claude","options":{}}}"#,
        )
        .expect("a request without secret_env_keys decodes");
        assert!(req.secret_env_keys.is_empty(), "{req:?}");

        let json = serde_json::to_value(&req).expect("encode");
        assert!(
            json.get("secret_env_keys").is_none(),
            "an empty list stays off the wire: {json}"
        );

        // A non-empty one round-trips.
        let req = SpawnRequest {
            secret_env_keys: vec!["GH_PAT".to_owned()],
            ..req
        };
        let json = serde_json::to_string(&req).expect("encode");
        assert!(json.contains(r#""secret_env_keys":["GH_PAT"]"#), "{json}");
    }

    #[test]
    fn extra_args_defaults_empty_and_is_not_serialized_when_empty() {
        // A client that predates the field sends no `extra_args`.
        let req: SpawnRequest = serde_json::from_str(
            r#"{"label":null,"target":{"kind":"single","repo_id":"r1","branch_name":"main","base_branch":null,"use_worktree":false},"mode":"interactive","initial_prompt":null,"dangerously_skip_permissions":false,"agent":{"agent":"claude","options":{}}}"#,
        )
        .expect("a request without extra_args decodes");
        assert!(req.extra_args.is_empty(), "{req:?}");

        let json = serde_json::to_value(&req).expect("encode");
        assert!(
            json.get("extra_args").is_none(),
            "an empty list stays off the wire: {json}"
        );

        // A non-empty one round-trips.
        let req = SpawnRequest {
            extra_args: vec!["--debug".to_owned(), "a b".to_owned()],
            ..req
        };
        let json = serde_json::to_string(&req).expect("encode");
        assert!(json.contains(r#""extra_args":["--debug","a b"]"#), "{json}");

        // A config saved without the field reads as no arguments, and an
        // empty list stays out of what it writes.
        let config: SpawnConfig = serde_json::from_str(
            r#"{"target":{"kind":"single","repo_id":"r1","branch_name":"main","base_branch":null,"use_worktree":false},"mode":"interactive","dangerously_skip_permissions":false,"agent":null,"extra_env":[]}"#,
        )
        .expect("a config without extra_args decodes");
        assert!(config.extra_args.is_empty(), "{config:?}");
        let json = serde_json::to_value(&config).expect("encode");
        assert!(json.get("extra_args").is_none(), "{json}");
    }

    fn claude_id() -> AgentId {
        AgentId("claude".to_owned())
    }

    fn option_values(pairs: &[(&str, OptionValue)]) -> OptionValues {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect()
    }

    fn text(value: &str) -> OptionValue {
        OptionValue::Text(value.to_owned())
    }

    /// Claude on `DeepSeek`, one of each kind of value.
    fn deepseek_selection() -> AgentSelection {
        AgentSelection {
            agent: claude_id(),
            options: option_values(&[
                ("provider", text("deepseek")),
                ("model", OptionValue::Null),
                ("sandbox", OptionValue::Bool(true)),
            ]),
        }
    }

    #[test]
    fn agent_selection_round_trips() {
        let selection = deepseek_selection();
        let json = serde_json::to_value(&selection).expect("encode");
        assert_eq!(
            json,
            serde_json::json!({
                "agent": "claude",
                "options": {"model": null, "provider": "deepseek", "sandbox": true},
            })
        );
        let back: AgentSelection = serde_json::from_value(json).expect("decode");
        assert_eq!(back, selection);
    }

    #[test]
    fn spawn_request_without_an_agent_is_a_plain_shell() {
        let req: SpawnRequest = serde_json::from_str(
            r#"{"label":null,"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"plain_shell",
                "initial_prompt":null,"dangerously_skip_permissions":false}"#,
        )
        .expect("a request naming no agent decodes");
        assert_eq!(req.agent, None);
        let json = serde_json::to_value(&req).expect("encode");
        assert_eq!(json["agent"], serde_json::Value::Null, "{json}");
        let config = SpawnConfig::from_request(&req);
        assert_eq!(config.agent, None);
        assert_eq!(config.to_clone_request().agent, None);

        let agent_req = SpawnRequest {
            agent: Some(deepseek_selection()),
            ..req
        };
        let json = serde_json::to_string(&agent_req).expect("encode");
        let back: SpawnRequest = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, agent_req);
    }

    fn sample_descriptor() -> AgentDescriptor {
        AgentDescriptor {
            id: claude_id(),
            label: "Claude".to_owned(),
            tag: "claude".to_owned(),
            accent: AccentToken::Claude,
            shift_enter: ShiftEnter::BackslashCr,
            image_paste: ImagePaste::CtrlV,
            caps: AgentCaps {
                headless: true,
                resume: true,
                extra_folders: true,
                shell_resume: true,
                user_hooks: false,
            },
            bypass: None,
            texts: AgentTexts {
                shell_resume_label: "Shell running claude --resume".to_owned(),
                no_conversation: "no conversation found".to_owned(),
            },
            fields: vec![OptionField {
                id: "provider".to_owned(),
                label: "Provider".to_owned(),
                help: None,
                kind: FieldKind::Choice {
                    choices: vec![
                        Choice {
                            value: "anthropic".to_owned(),
                            label: "Anthropic".to_owned(),
                        },
                        Choice {
                            value: "deepseek".to_owned(),
                            label: "DeepSeek".to_owned(),
                        },
                    ],
                    style: ChoiceStyle::Segmented,
                },
                default: text("anthropic"),
                settings: true,
                spawn: SpawnPlacement::Main,
                locked_when_trusted: false,
                when: vec![FieldRule {
                    if_field: "sandbox".to_owned(),
                    equals: OptionValue::Bool(true),
                    then: FieldOverride {
                        hidden: Some(true),
                        placeholder: None,
                        suggestions: None,
                    },
                }],
            }],
            chips: vec![ChipRule {
                field: "provider".to_owned(),
                hide_when: text("anthropic"),
                tip: "Runs on DeepSeek".to_owned(),
            }],
            title: TitleRules {
                glyphs: vec![
                    CharRange {
                        first: '\u{25D0}',
                        last: '\u{25D3}',
                    },
                    CharRange {
                        first: '\u{2733}',
                        last: '\u{2733}',
                    },
                ],
                placeholder: Some("Claude Code".to_owned()),
            },
            icon: None,
        }
    }

    /// The sample descriptor with a permission-mode choice field and a bypass choice naming it.
    fn bypass_descriptor() -> AgentDescriptor {
        AgentDescriptor {
            fields: vec![OptionField {
                id: "permission_mode".to_owned(),
                label: "Permission mode".to_owned(),
                help: None,
                kind: FieldKind::Choice {
                    choices: ["default", "plan", "bypass_permissions"]
                        .map(|value| Choice {
                            value: value.to_owned(),
                            label: value.to_owned(),
                        })
                        .to_vec(),
                    style: ChoiceStyle::Dropdown,
                },
                default: OptionValue::Null,
                settings: true,
                spawn: SpawnPlacement::Main,
                locked_when_trusted: false,
                when: Vec::new(),
            }],
            bypass: Some(BypassChoice {
                field: "permission_mode".to_owned(),
                value: "bypass_permissions".to_owned(),
            }),
            ..sample_descriptor()
        }
    }

    #[test]
    fn clear_bypass_removes_only_the_bypass_choice() {
        let descriptor = bypass_descriptor();
        let mut bypass = option_values(&[
            ("permission_mode", text("bypass_permissions")),
            ("model", text("opus")),
        ]);
        assert!(descriptor.clear_bypass(&mut bypass));
        assert_eq!(bypass, option_values(&[("model", text("opus"))]));

        let mut plan = option_values(&[("permission_mode", text("plan"))]);
        assert!(!descriptor.clear_bypass(&mut plan));
        assert_eq!(plan, option_values(&[("permission_mode", text("plan"))]));

        let without = AgentDescriptor {
            bypass: None,
            ..bypass_descriptor()
        };
        let mut held = option_values(&[("permission_mode", text("bypass_permissions"))]);
        assert!(!without.clear_bypass(&mut held));
        assert_eq!(
            held,
            option_values(&[("permission_mode", text("bypass_permissions"))])
        );
    }

    #[test]
    fn fold_trusted_follows_the_saved_flag() {
        let descriptor = bypass_descriptor();
        let bypass = option_values(&[("permission_mode", text("bypass_permissions"))]);
        let plan = option_values(&[("permission_mode", text("plan"))]);
        let selection = |options: &OptionValues| AgentSelection {
            agent: claude_id(),
            options: options.clone(),
        };

        for (start, returns) in [
            (OptionValues::new(), true),
            (plan.clone(), true),
            (bypass.clone(), false),
        ] {
            let mut flag = true;
            let mut sel = selection(&start);
            let changed = fold_trusted(
                &mut flag,
                SessionMode::Interactive,
                Some(&mut sel),
                Some(&descriptor),
            );
            assert_eq!(changed, returns, "{start:?}");
            assert!(flag, "{start:?}");
            assert_eq!(sel.options, bypass, "{start:?}");
        }

        let mut flag = false;
        let mut sel = selection(&plan);
        assert!(!fold_trusted(
            &mut flag,
            SessionMode::Interactive,
            Some(&mut sel),
            Some(&descriptor)
        ));
        assert!(!flag);
        assert_eq!(sel.options, plan);

        let mut flag = false;
        let mut sel = selection(&bypass);
        assert!(fold_trusted(
            &mut flag,
            SessionMode::Headless,
            Some(&mut sel),
            Some(&descriptor)
        ));
        assert!(flag);
        assert_eq!(sel.options, bypass);

        let mut flag = true;
        let mut sel = selection(&plan);
        assert!(fold_trusted(
            &mut flag,
            SessionMode::PlainShell,
            Some(&mut sel),
            Some(&descriptor)
        ));
        assert!(!flag);
        assert_eq!(sel.options, plan);

        let no_bypass = AgentDescriptor {
            bypass: None,
            ..bypass_descriptor()
        };
        for described in [None, Some(&no_bypass)] {
            let mut flag = true;
            let mut sel = selection(&OptionValues::new());
            assert!(fold_trusted(
                &mut flag,
                SessionMode::Interactive,
                Some(&mut sel),
                described
            ));
            assert!(!flag);
        }
    }

    #[test]
    fn a_spawn_request_without_the_trusted_flag_decodes_as_false() {
        let req: SpawnRequest = serde_json::from_str(
            r#"{"label":null,"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"plain_shell",
                "initial_prompt":null}"#,
        )
        .expect("a request without the flag decodes");
        assert!(!req.dangerously_skip_permissions);
        let config: SpawnConfig = serde_json::from_str(
            r#"{"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"interactive","agent":null}"#,
        )
        .expect("a config without the flag decodes");
        assert!(!config.dangerously_skip_permissions);
    }

    #[test]
    fn descriptor_bypass_round_trips_and_is_absent_when_none() {
        let json = serde_json::to_value(sample_descriptor()).expect("encode");
        assert!(json.get("bypass").is_none(), "{json}");
        let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
        assert_eq!(back.bypass, None);

        let descriptor = bypass_descriptor();
        let json = serde_json::to_value(&descriptor).expect("encode");
        assert_eq!(
            json["bypass"],
            serde_json::json!({"field": "permission_mode", "value": "bypass_permissions"})
        );
        let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
        assert_eq!(back, descriptor);
    }

    #[test]
    fn descriptor_without_an_icon_decodes_to_none() {
        let mut json = serde_json::to_value(sample_descriptor()).expect("encode");
        json.as_object_mut().expect("an object").remove("icon");
        let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
        assert_eq!(back.icon, None);
    }

    #[test]
    fn descriptor_with_an_icon_round_trips() {
        let descriptor = AgentDescriptor {
            icon: Some("<svg viewBox=\"0 0 16 16\"></svg>".to_owned()),
            ..sample_descriptor()
        };
        let json = serde_json::to_string(&descriptor).expect("encode");
        let back: AgentDescriptor = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, descriptor);
    }

    #[test]
    fn descriptor_image_paste_defaults_round_trips_and_absorbs_unknowns() {
        let mut json = serde_json::to_value(sample_descriptor()).expect("encode");
        json.as_object_mut()
            .expect("an object")
            .remove("image_paste");
        let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
        assert_eq!(back.image_paste, ImagePaste::CtrlV);

        let descriptor = AgentDescriptor {
            image_paste: ImagePaste::AltV,
            ..sample_descriptor()
        };
        let json = serde_json::to_string(&descriptor).expect("encode");
        assert!(json.contains(r#""image_paste":"alt_v""#), "{json}");
        let back: AgentDescriptor = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, descriptor);

        let unknown: ImagePaste = serde_json::from_str(r#""ctrl_shift_v""#).expect("decode");
        assert_eq!(unknown, ImagePaste::Unknown);
    }

    #[test]
    fn descriptor_without_title_rules_decodes_to_defaults() {
        let mut json = serde_json::to_value(sample_descriptor()).expect("encode");
        json.as_object_mut().expect("an object").remove("title");
        let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
        assert_eq!(back.title, TitleRules::default());
        let partial: TitleRules = serde_json::from_str("{}").expect("decode empty rules");
        assert_eq!(partial, TitleRules::default());
    }

    #[test]
    fn agents_message_round_trips_a_descriptor() {
        let msg = DaemonMessage::Agents {
            agents: vec![sample_descriptor()],
        };
        let json = serde_json::to_value(&msg).expect("encode");
        assert_eq!(json["type"], "agents");
        assert_eq!(json["agents"][0]["id"], "claude");
        assert_eq!(json["agents"][0]["fields"][0]["kind"]["kind"], "choice");
        assert_eq!(
            json["agents"][0]["title"]["glyphs"][0],
            serde_json::json!({ "first": "\u{25D0}", "last": "\u{25D3}" })
        );
        assert_eq!(json["agents"][0]["title"]["placeholder"], "Claude Code");
        let text = serde_json::to_string(&json).expect("encode text");
        let InboundDaemonMessage::Known(back) =
            InboundDaemonMessage::from_json_str(&text).expect("parse")
        else {
            panic!("agents parsed as unknown");
        };
        let DaemonMessage::Agents { agents } = *back else {
            panic!("decoded as another message: {back:?}");
        };
        assert_eq!(agents, vec![sample_descriptor()]);
    }

    #[test]
    fn agent_settings_message_round_trips_a_btreemap_keyed_by_agent_id() {
        let settings = std::collections::BTreeMap::from([
            (
                claude_id(),
                option_values(&[("provider", text("deepseek"))]),
            ),
            (AgentId("aider".to_owned()), OptionValues::new()),
        ]);
        let json = serde_json::to_value(DaemonMessage::AgentSettings {
            settings: settings.clone(),
        })
        .expect("encode");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "agent_settings",
                "settings": {"aider": {}, "claude": {"provider": "deepseek"}},
            })
        );
        let back: DaemonMessage = serde_json::from_value(json).expect("decode");
        let DaemonMessage::AgentSettings { settings: back } = back else {
            panic!("decoded as another message: {back:?}");
        };
        assert_eq!(back, settings);
    }

    #[test]
    fn set_agent_settings_round_trips() {
        let msg: ClientMessage = assert_round_trip(
            r#"{"type":"set_agent_settings","agent":"claude","options":{"permission_mode":"plan","model":null}}"#,
        );
        let ClientMessage::SetAgentSettings {
            agent,
            options,
            request_id,
        } = msg
        else {
            panic!("decoded as another message: {msg:?}");
        };
        assert_eq!(
            request_id, None,
            "a message without a request id decodes to None"
        );
        assert_eq!(agent, claude_id());
        assert_eq!(
            options,
            option_values(&[
                ("permission_mode", text("plan")),
                ("model", OptionValue::Null)
            ])
        );

        let msg: ClientMessage = assert_round_trip(
            r#"{"type":"set_agent_settings","agent":"claude","options":{},"request_id":"r2"}"#,
        );
        assert!(
            matches!(
                &msg,
                ClientMessage::SetAgentSettings { request_id: Some(id), .. } if id == "r2"
            ),
            "the request id round-trips: {msg:?}"
        );
    }

    #[test]
    fn session_snapshot_carries_agent_chips_and_conversation_id() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("decode");
        let chips = vec![
            SessionChip {
                text: "DeepSeek".to_owned(),
                tip: Some("Runs on DeepSeek".to_owned()),
            },
            SessionChip {
                text: "plan".to_owned(),
                tip: None,
            },
        ];
        let json = serde_json::to_value(SessionSnapshot {
            agent_chips: chips.clone(),
            conversation_id: Some("c-1".to_owned()),
            ..snapshot
        })
        .expect("encode");
        assert_eq!(
            json["agent_chips"],
            serde_json::json!([
                {"text": "DeepSeek", "tip": "Runs on DeepSeek"},
                {"text": "plan", "tip": null},
            ])
        );
        assert_eq!(json["conversation_id"], "c-1");
        assert!(json.get("claude_session_id").is_none(), "{json}");
        assert!(json.get("claude_provider").is_none(), "{json}");
        let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
        assert_eq!(back.agent_chips, chips);
        assert_eq!(back.conversation_id.as_deref(), Some("c-1"));
        assert_eq!(back.agent, Some(claude_id()));
    }

    #[test]
    fn session_snapshot_defaults_agent_chips_to_empty() {
        let snapshot: SessionSnapshot =
            serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("decode");
        assert!(snapshot.agent_chips.is_empty(), "{snapshot:?}");
        assert_eq!(snapshot.conversation_id, None);

        let shell = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(r#""agent":"claude""#, r#""agent":null"#);
        let shell: SessionSnapshot = serde_json::from_str(&shell).expect("decode a shell");
        assert_eq!(shell.agent, None);
    }

    #[test]
    fn recover_as_matches_the_new_wire_contract() {
        let cases = [
            (RecoverAs::Agent, serde_json::json!({"type": "agent"})),
            (
                RecoverAs::RegisterRepoThenAgent {
                    path: r"D:\foo".to_owned(),
                },
                serde_json::json!({"type": "register_repo_then_agent", "path": r"D:\foo"}),
            ),
            (
                RecoverAs::ShellResume,
                serde_json::json!({"type": "shell_resume"}),
            ),
            (RecoverAs::Shell, serde_json::json!({"type": "shell"})),
        ];
        for (how, json) in cases {
            assert_eq!(serde_json::to_value(&how).expect("encode"), json);
            let back: RecoverAs = serde_json::from_value(json).expect("decode");
            assert_eq!(back, how);
        }
        for old in [
            r#"{"type":"claude"}"#,
            r#"{"type":"register_repo_then_claude","path":"D:\\foo"}"#,
        ] {
            let how: RecoverAs = serde_json::from_str(old).expect("decode");
            assert_eq!(how, RecoverAs::Unknown, "{old}");
        }
    }

    #[test]
    fn descriptor_unknown_kinds_decode() {
        let kind: FieldKind =
            serde_json::from_str(r#"{"kind":"slider","min":0}"#).expect("decode a field kind");
        assert_eq!(kind, FieldKind::Unknown);
        let style: ChoiceStyle = serde_json::from_str(r#""radio""#).expect("decode a style");
        assert_eq!(style, ChoiceStyle::Unknown);
        let placement: SpawnPlacement =
            serde_json::from_str(r#""sidebar""#).expect("decode a placement");
        assert_eq!(placement, SpawnPlacement::Unknown);
        let accent: AccentToken = serde_json::from_str(r#""neon""#).expect("decode an accent");
        assert_eq!(accent, AccentToken::Unknown);
        let shift_enter: ShiftEnter =
            serde_json::from_str(r#""ctrl_j""#).expect("decode a shift-enter");
        assert_eq!(shift_enter, ShiftEnter::Unknown);
    }

    #[test]
    fn option_value_untagged_round_trips() {
        for (json, value) in [
            ("true", OptionValue::Bool(true)),
            ("false", OptionValue::Bool(false)),
            (r#""plan""#, text("plan")),
            (r#""""#, text("")),
            ("null", OptionValue::Null),
        ] {
            let decoded: OptionValue = serde_json::from_str(json).expect("decode");
            assert_eq!(decoded, value, "{json}");
            assert_eq!(serde_json::to_string(&value).expect("encode"), json);
        }
        let values: OptionValues =
            assert_round_trip(r#"{"model":null,"provider":"deepseek","sandbox":false}"#);
        assert_eq!(values.get("sandbox"), Some(&OptionValue::Bool(false)));
    }

    #[test]
    fn history_entry_round_trips_import_options_and_ignores_trusted() {
        let json = format!(
            r#"{IMPORTED_ENTRY_PREFIX},"end_time_known":true,"import_rev":3,
                "options":{{"model":"deepseek-flash","provider":"deepseek"}}}}"#
        );
        let entry: HistoryEntry = assert_round_trip(&json);
        assert_eq!(
            entry.options,
            Some(option_values(&[
                ("model", text("deepseek-flash")),
                ("provider", text("deepseek")),
            ]))
        );
        assert_eq!(entry.agent, None);

        let trusted = format!(r#"{IMPORTED_ENTRY_PREFIX},"trusted":true}}"#);
        let decoded: HistoryEntry =
            serde_json::from_str(&trusted).expect("an older entry's flag still decodes");
        let encoded = serde_json::to_value(&decoded).expect("encode");
        assert!(encoded.get("trusted").is_none(), "{encoded}");

        let bare: HistoryEntry =
            serde_json::from_str(&format!("{IMPORTED_ENTRY_PREFIX}}}")).expect("decode");
        assert_eq!(bare.options, None);
        let encoded = serde_json::to_value(&bare).expect("encode");
        assert!(encoded.get("options").is_none(), "{encoded}");
        assert!(encoded.get("trusted").is_none(), "{encoded}");
    }

    fn sample_chat_entries() -> Vec<ChatEntry> {
        vec![
            ChatEntry::User {
                id: "u1".to_string(),
                text: "run the tests".to_string(),
                pending: true,
            },
            ChatEntry::Answer {
                id: "a1".to_string(),
                text: "Running them now.".to_string(),
                live: true,
            },
            ChatEntry::Thinking {
                id: "t1".to_string(),
                secs: Some(14),
            },
            ChatEntry::Tool {
                id: "tool1".to_string(),
                name: "Bash".to_string(),
                summary: "cargo nextest run".to_string(),
                input: r#"{"command":"cargo nextest run"}"#.to_string(),
                result: Some(ToolOutcome {
                    text: "ok".to_string(),
                    is_error: false,
                }),
                parent_id: Some("a1".to_string()),
                tail_paths: Vec::new(),
                kind: ToolKind::Run,
                script: None,
            },
            ChatEntry::System {
                id: "sys1".to_string(),
                text: "Conversation cleared".to_string(),
            },
            ChatEntry::Agent {
                id: "ag1".to_string(),
                from: "yaat-3a".to_string(),
                text: "The fix is on main.".to_string(),
            },
            ChatEntry::Receipt {
                id: "rec1".to_string(),
                question: "Allow Bash?".to_string(),
                answer: "Yes".to_string(),
            },
            ChatEntry::TurnEnd {
                id: "end1".to_string(),
                duration_ms: Some(1200),
            },
        ]
    }

    fn sample_chat_screen() -> ChatScreen {
        ChatScreen {
            composer: ComposerState::Dialog,
            prompt: Some(ChatPrompt {
                id: "p1".to_string(),
                kind: ChatPromptKind::Permission,
                subject: "Bash".to_string(),
                body: "cargo nextest run".to_string(),
                options: vec![ChatOption {
                    number: 1,
                    label: "Yes".to_string(),
                    description: Some("Allow this command".to_string()),
                    selected: true,
                }],
                questions: vec![ChatQuestionTab {
                    label: "Command".to_string(),
                    answered: false,
                    current: true,
                }],
                can_amend: true,
                always_allow_tip: Some("Saved in .claude/settings.json".to_string()),
                multi: true,
                cursor: Some(2),
                adjust: None,
                preview: None,
            }),
        }
    }

    #[test]
    fn tail_file_round_trips() {
        let msg = ClientMessage::TailFile {
            session_id: "s1".to_string(),
            path: "C:/repo/build.log".to_string(),
            request_id: Some("req-tail".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"tail_file""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::TailFile {
                session_id,
                path,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(path, "C:/repo/build.log");
                assert_eq!(request_id.as_deref(), Some("req-tail"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare: ClientMessage =
            serde_json::from_str(r#"{"type":"tail_file","session_id":"s1","path":"x.log"}"#)
                .expect("a request id is optional");
        assert!(matches!(
            bare,
            ClientMessage::TailFile {
                request_id: None,
                ..
            }
        ));
    }

    #[test]
    fn untail_file_round_trips() {
        let msg = ClientMessage::UntailFile {
            session_id: "s1".to_string(),
            path: "x.log".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"untail_file","session_id":"s1","path":"x.log"}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::UntailFile { session_id, path } => {
                assert_eq!((session_id.as_str(), path.as_str()), ("s1", "x.log"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn fetch_folder_round_trips() {
        let msg = ClientMessage::FetchFolder {
            id: "f1".to_string(),
            repo_id: "r1".to_string(),
            worktree_path: Some("C:/wt/a".to_string()),
            path: "src/ui".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"fetch_folder""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::FetchFolder {
                id,
                repo_id,
                worktree_path,
                path,
            } => {
                assert_eq!((id.as_str(), repo_id.as_str()), ("f1", "r1"));
                assert_eq!(worktree_path.as_deref(), Some("C:/wt/a"));
                assert_eq!(path, "src/ui");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare: ClientMessage =
            serde_json::from_str(r#"{"type":"fetch_folder","id":"f2","repo_id":"r1","path":""}"#)
                .expect("a worktree path is optional");
        assert!(matches!(
            bare,
            ClientMessage::FetchFolder { worktree_path: None, ref path, .. } if path.is_empty()
        ));

        let started = DaemonMessage::FolderFetchStarted {
            id: "f1".to_string(),
            resolved_path: r"\\?\C:\repo\src\ui".to_string(),
            files: 12,
            bytes: 4096,
        };
        let json = serde_json::to_string(&started).expect("serialize");
        assert!(json.contains(r#""type":"folder_fetch_started""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::FolderFetchStarted {
                id,
                resolved_path,
                files,
                bytes,
            } => {
                assert_eq!(id, "f1");
                assert_eq!(resolved_path, r"\\?\C:\repo\src\ui");
                assert_eq!((files, bytes), (12, 4096));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn host_path_messages_round_trip() {
        let rows = [
            (
                ClientMessage::FetchHostFile {
                    id: "h1".to_string(),
                    path: r"C:\Users\me\notes.txt".to_string(),
                },
                "fetch_host_file",
            ),
            (
                ClientMessage::FetchHostFolder {
                    id: "h2".to_string(),
                    path: "/home/me/logs".to_string(),
                },
                "fetch_host_folder",
            ),
            (
                ClientMessage::StatHostPath {
                    id: "h3".to_string(),
                    path: "/etc/hosts".to_string(),
                },
                "stat_host_path",
            ),
        ];
        for (msg, tag) in rows {
            let json = serde_json::to_string(&msg).expect("serialize");
            assert!(json.contains(&format!(r#""type":"{tag}""#)), "{json}");
            let back = serde_json::from_str::<ClientMessage>(&json).expect("deserialize");
            let fields = |m: &ClientMessage| match m {
                ClientMessage::FetchHostFile { id, path }
                | ClientMessage::FetchHostFolder { id, path }
                | ClientMessage::StatHostPath { id, path } => (id.clone(), path.clone()),
                other => panic!("unexpected variant: {other:?}"),
            };
            assert_eq!(fields(&back), fields(&msg), "{json}");
            assert_eq!(
                std::mem::discriminant(&back),
                std::mem::discriminant(&msg),
                "{json}"
            );
        }
        assert_eq!(FEATURE_HOST_PATHS, "host_paths");
    }

    #[test]
    fn stat_paths_and_path_stats_round_trip() {
        let targets = vec![
            StatTarget::Repo {
                repo_id: "r1".to_string(),
                worktree_path: Some("C:/wt/x".to_string()),
                path: "docs/My".to_string(),
            },
            StatTarget::Host {
                path: "D:/clips/My Draft 1.mp4".to_string(),
            },
        ];
        let msg = ClientMessage::StatPaths {
            id: "s1".to_string(),
            targets: targets.clone(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"stat_paths""#), "{json}");
        assert!(json.contains(r#""type":"repo""#), "{json}");
        assert!(json.contains(r#""type":"host""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::StatPaths { id, targets: back } => {
                assert_eq!(id, "s1");
                assert_eq!(back, targets);
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let stats = vec![
            PathStatEntry {
                kind: PathKind::Missing,
                size: 0,
                modified: None,
            },
            PathStatEntry {
                kind: PathKind::File,
                size: 7,
                modified: Some(1_700_000_000_123),
            },
        ];
        let answer = DaemonMessage::PathStats {
            id: "s1".to_string(),
            stats: stats.clone(),
        };
        let json = serde_json::to_string(&answer).expect("serialize");
        assert!(json.contains(r#""type":"path_stats""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::PathStats { id, stats: back } => {
                assert_eq!(id, "s1");
                assert_eq!(back, stats);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"path_stats","id":"s2","stats":[{"kind":"dir","size":0}]}"#;
        match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
            DaemonMessage::PathStats { stats, .. } => assert_eq!(
                stats,
                [PathStatEntry {
                    kind: PathKind::Dir,
                    size: 0,
                    modified: None,
                }]
            ),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn a_stat_target_of_an_unknown_type_decodes_as_unknown() {
        let json = r#"{"type":"stat_paths","id":"s1","targets":[
            {"type":"repo","repo_id":"r1","path":"src"},
            {"type":"bucket","name":"b"},
            {"type":"host","path":"/etc/hosts"}
        ]}"#;
        match serde_json::from_str::<ClientMessage>(json).expect("deserialize") {
            ClientMessage::StatPaths { id, targets } => {
                assert_eq!(id, "s1");
                assert_eq!(
                    targets,
                    [
                        StatTarget::Repo {
                            repo_id: "r1".to_string(),
                            worktree_path: None,
                            path: "src".to_string(),
                        },
                        StatTarget::Unknown,
                        StatTarget::Host {
                            path: "/etc/hosts".to_string(),
                        },
                    ]
                );
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn stat_path_and_path_stat_round_trip() {
        let msg = ClientMessage::StatPath {
            id: "s1".to_string(),
            repo_id: "r1".to_string(),
            worktree_path: None,
            path: "src".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"stat_path""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::StatPath {
                id,
                repo_id,
                worktree_path,
                path,
            } => {
                assert_eq!((id.as_str(), repo_id.as_str()), ("s1", "r1"));
                assert_eq!(worktree_path, None);
                assert_eq!(path, "src");
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        for (kind, wire) in [
            (PathKind::File, "file"),
            (PathKind::Dir, "dir"),
            (PathKind::Missing, "missing"),
            (PathKind::Other, "other"),
        ] {
            let stat = DaemonMessage::PathStat {
                id: "s1".to_string(),
                kind,
                size: 7,
                modified: Some(1_700_000_000_123),
            };
            let json = serde_json::to_string(&stat).expect("serialize");
            assert!(json.contains(r#""type":"path_stat""#), "{json}");
            assert!(json.contains(&format!(r#""kind":"{wire}""#)), "{json}");
            match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
                DaemonMessage::PathStat {
                    id,
                    kind: back,
                    size,
                    modified,
                } => {
                    assert_eq!((id.as_str(), back, size), ("s1", kind, 7));
                    assert_eq!(modified, Some(1_700_000_000_123));
                }
                other => panic!("unexpected variant: {other:?}"),
            }
        }
    }

    #[test]
    fn path_stat_carries_its_modified_time() {
        let stat = DaemonMessage::PathStat {
            id: "s1".to_string(),
            kind: PathKind::File,
            size: 7,
            modified: Some(-1_700_000_000_123),
        };
        let json = serde_json::to_string(&stat).expect("serialize");
        assert!(json.contains(r#""modified":-1700000000123"#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::PathStat {
                kind,
                size,
                modified,
                ..
            } => {
                assert_eq!(
                    (kind, size, modified),
                    (PathKind::File, 7, Some(-1_700_000_000_123))
                );
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let bare: DaemonMessage =
            serde_json::from_str(r#"{"type":"path_stat","id":"s1","kind":"file","size":7}"#)
                .expect("a stat without modified decodes");
        match bare {
            DaemonMessage::PathStat {
                kind,
                size,
                modified,
                ..
            } => {
                assert_eq!((kind, size, modified), (PathKind::File, 7, None));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn list_session_folders_and_session_folders_round_trip() {
        let msg = ClientMessage::ListSessionFolders {
            id: "l1".to_string(),
            session_id: "s1".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"list_session_folders""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ListSessionFolders { id, session_id } => {
                assert_eq!((id.as_str(), session_id.as_str()), ("l1", "s1"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let folder = SessionFolder {
            repo_id: "r1".to_string(),
            repo_name: "repo".to_string(),
            path: "X:/dev/repo.wt/a/repo".to_string(),
        };
        let answer = DaemonMessage::SessionFolders {
            id: "l1".to_string(),
            folders: vec![folder.clone()],
            error: Some("git failed".to_string()),
        };
        let json = serde_json::to_string(&answer).expect("serialize");
        assert!(json.contains(r#""type":"session_folders""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::SessionFolders { id, folders, error } => {
                assert_eq!(id, "l1");
                assert_eq!(folders, [folder]);
                assert_eq!(error.as_deref(), Some("git failed"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let without_error: DaemonMessage =
            serde_json::from_str(r#"{"type":"session_folders","id":"l1","folders":[]}"#)
                .expect("a missing error decodes as none");
        assert!(matches!(
            without_error,
            DaemonMessage::SessionFolders { error: None, .. }
        ));
    }

    #[test]
    fn get_host_info_and_host_info_round_trip() {
        let msg = ClientMessage::GetHostInfo {
            id: "i1".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"get_host_info""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::GetHostInfo { id } => assert_eq!(id, "i1"),
            other => panic!("unexpected variant: {other:?}"),
        }

        for (os, wire) in [
            (HostOsKind::Windows, "windows"),
            (HostOsKind::MacOs, "macos"),
            (HostOsKind::Linux, "linux"),
        ] {
            let info = DaemonMessage::HostInfo {
                id: "i1".to_string(),
                os,
                home: Some("/home/me".to_string()),
                roots: vec!["/".to_string()],
            };
            let json = serde_json::to_string(&info).expect("serialize");
            assert!(json.contains(r#""type":"host_info""#), "{json}");
            assert!(json.contains(&format!(r#""os":"{wire}""#)), "{json}");
            match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
                DaemonMessage::HostInfo {
                    id,
                    os: back,
                    home,
                    roots,
                } => {
                    assert_eq!((id.as_str(), back), ("i1", os));
                    assert_eq!(home.as_deref(), Some("/home/me"));
                    assert_eq!(roots, ["/"]);
                }
                other => panic!("unexpected variant: {other:?}"),
            }
        }
        assert_eq!(FEATURE_HOST_BROWSE, "host_browse");
    }

    #[test]
    fn an_unknown_host_info_os_reads_as_unknown() {
        let info: DaemonMessage = serde_json::from_str(
            r#"{"type":"host_info","id":"i1","os":"plan9","home":null,"roots":[]}"#,
        )
        .expect("an unknown os decodes in place");
        assert!(matches!(
            info,
            DaemonMessage::HostInfo {
                os: HostOsKind::Unknown,
                home: None,
                ..
            }
        ));
    }

    #[test]
    fn list_dir_round_trips_and_defaults_its_cursor_and_limit() {
        let msg = ClientMessage::ListDir {
            id: "d1".to_string(),
            path: r"C:\Users".to_string(),
            cursor: Some("1notes.txt\0notes.txt".to_string()),
            limit: Some(500),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"list_dir""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ListDir {
                id,
                path,
                cursor,
                limit,
            } => {
                assert_eq!((id.as_str(), path.as_str()), ("d1", r"C:\Users"));
                assert_eq!(cursor.as_deref(), Some("1notes.txt\0notes.txt"));
                assert_eq!(limit, Some(500));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let bare: ClientMessage =
            serde_json::from_str(r#"{"type":"list_dir","id":"d1","path":"/"}"#)
                .expect("a missing cursor and limit decode as none");
        assert!(matches!(
            bare,
            ClientMessage::ListDir {
                cursor: None,
                limit: None,
                ..
            }
        ));
    }

    #[test]
    fn dir_listing_round_trips_and_defaults_its_cursor_and_error() {
        let entry = DirEntry {
            name: "notes.txt".to_string(),
            kind: PathKind::File,
            size: 7,
            modified: Some(1_700_000_000_000),
            link: true,
            hidden: true,
        };
        let answer = DaemonMessage::DirListing {
            id: "d1".to_string(),
            path: "/home/me".to_string(),
            entries: vec![entry.clone()],
            next_cursor: Some("1notes.txt\0notes.txt".to_string()),
            error: Some("nope".to_string()),
        };
        let json = serde_json::to_string(&answer).expect("serialize");
        assert!(json.contains(r#""type":"dir_listing""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::DirListing {
                id,
                path,
                entries,
                next_cursor,
                error,
            } => {
                assert_eq!((id.as_str(), path.as_str()), ("d1", "/home/me"));
                assert_eq!(entries, [entry]);
                assert_eq!(next_cursor.as_deref(), Some("1notes.txt\0notes.txt"));
                assert_eq!(error.as_deref(), Some("nope"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        let bare: DaemonMessage = serde_json::from_str(
            r#"{"type":"dir_listing","id":"d1","path":"/","entries":[
                {"name":"a","kind":"dir","size":0,"modified":null}]}"#,
        )
        .expect("a missing cursor, error, link and hidden decode as defaults");
        match bare {
            DaemonMessage::DirListing {
                entries,
                next_cursor: None,
                error: None,
                ..
            } => {
                assert_eq!(entries.len(), 1);
                assert!(!entries[0].link && !entries[0].hidden, "{entries:?}");
                assert_eq!(entries[0].kind, PathKind::Dir);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn an_unknown_path_kind_reads_as_unknown() {
        let stat: DaemonMessage =
            serde_json::from_str(r#"{"type":"path_stat","id":"s1","kind":"socket","size":0}"#)
                .expect("an unknown kind decodes in place");
        assert!(matches!(
            stat,
            DaemonMessage::PathStat {
                kind: PathKind::Unknown,
                size: 0,
                ..
            }
        ));
    }

    #[test]
    fn file_tail_round_trips() {
        let msg = DaemonMessage::FileTail {
            session_id: "s1".to_string(),
            path: "x.log".to_string(),
            data_b64: "aGk=".to_string(),
            offset: 65_536,
            reset: true,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"file_tail""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::FileTail {
                session_id,
                path,
                data_b64,
                offset,
                reset,
            } => {
                assert_eq!((session_id.as_str(), path.as_str()), ("s1", "x.log"));
                assert_eq!((data_b64.as_str(), offset, reset), ("aGk=", 65_536, true));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let no_reset: DaemonMessage = serde_json::from_str(
            r#"{"type":"file_tail","session_id":"s1","path":"x.log","data_b64":"","offset":0}"#,
        )
        .expect("reset defaults");
        assert!(matches!(
            no_reset,
            DaemonMessage::FileTail { reset: false, .. }
        ));
    }

    #[test]
    fn a_tool_entry_carries_tail_paths_only_when_it_has_some() {
        let bare = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}"}"#;
        let decoded: ChatEntry = serde_json::from_str(bare).expect("absent tail_paths decode");
        let ChatEntry::Tool { tail_paths, .. } = &decoded else {
            panic!("unexpected entry: {decoded:?}");
        };
        assert_eq!(*tail_paths, Vec::<String>::new());
        let encoded = serde_json::to_value(&decoded).expect("encode");
        assert!(encoded.get("tail_paths").is_none(), "{encoded}");

        let with = ChatEntry::Tool {
            id: "t".to_string(),
            name: "Bash".to_string(),
            summary: "make > build.log".to_string(),
            input: "{}".to_string(),
            result: None,
            parent_id: None,
            tail_paths: vec!["C:/repo/build.log".to_string()],
            kind: ToolKind::Run,
            script: None,
        };
        let json = serde_json::to_string(&with).expect("encode");
        assert!(
            json.contains(r#""tail_paths":["C:/repo/build.log"]"#),
            "{json}"
        );
        let back: ChatEntry = serde_json::from_str(&json).expect("decode");
        assert!(
            matches!(back, ChatEntry::Tool { tail_paths, .. } if tail_paths == ["C:/repo/build.log"])
        );
    }

    #[test]
    fn tool_kind_round_trips_as_tool_kind_in_snake_case() {
        for (kind, name) in [
            (ToolKind::Read, "read"),
            (ToolKind::Search, "search"),
            (ToolKind::Run, "run"),
            (ToolKind::Script, "script"),
            (ToolKind::Other, "other"),
        ] {
            let entry = ChatEntry::Tool {
                id: "t".to_string(),
                name: "x".to_string(),
                summary: String::new(),
                input: String::new(),
                result: None,
                parent_id: None,
                tail_paths: Vec::new(),
                kind,
                script: None,
            };
            let json = serde_json::to_value(&entry).expect("serialize");
            assert_eq!(json["kind"], "tool", "{json}");
            assert_eq!(json["tool_kind"], name, "{json}");
            let back: ChatEntry = serde_json::from_value(json).expect("deserialize");
            assert_eq!(back, entry);
        }
        assert_eq!(ToolKind::default(), ToolKind::Other);
    }

    #[test]
    fn a_script_entry_round_trips_its_facts() {
        let entry = ChatEntry::Tool {
            id: "t".to_string(),
            name: "x".to_string(),
            summary: "Count the lines".to_string(),
            input: String::new(),
            result: None,
            parent_id: None,
            tail_paths: Vec::new(),
            kind: ToolKind::Script,
            script: Some(ScriptFacts {
                description: "Count the lines\nin two files".to_string(),
                eval: Some(12),
                ms: Some(3200),
                error: Some("TypeError: x is not a function".to_string()),
            }),
        };
        let json = serde_json::to_value(&entry).expect("serialize");
        assert_eq!(json["tool_kind"], "script", "{json}");
        assert_eq!(
            json["script"]["description"],
            "Count the lines\nin two files"
        );
        assert_eq!(json["script"]["eval"], 12, "{json}");
        assert_eq!(json["script"]["ms"], 3200, "{json}");
        let back: ChatEntry = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, entry);

        let bare = ScriptFacts {
            description: "d".to_string(),
            ..ScriptFacts::default()
        };
        let json = serde_json::to_value(&bare).expect("serialize");
        assert_eq!(json, serde_json::json!({"description": "d"}));
    }

    #[test]
    fn a_tool_entry_without_script_facts_decodes_with_none() {
        let old = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}","tool_kind":"run"}"#;
        let decoded: ChatEntry = serde_json::from_str(old).expect("an older entry decodes");
        assert!(
            matches!(
                decoded,
                ChatEntry::Tool {
                    kind: ToolKind::Run,
                    script: None,
                    ..
                }
            ),
            "{decoded:?}"
        );
        let encoded = serde_json::to_value(&decoded).expect("encode");
        assert!(encoded.get("script").is_none(), "{encoded}");
    }

    #[test]
    fn a_tool_entry_without_a_kind_decodes_as_other() {
        let bare = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}"}"#;
        let decoded: ChatEntry = serde_json::from_str(bare).expect("absent kind decodes");
        assert!(
            matches!(
                decoded,
                ChatEntry::Tool {
                    kind: ToolKind::Other,
                    ..
                }
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn an_unknown_tool_kind_decodes_as_unknown() {
        let later = r#"{"kind":"tool","id":"t","name":"Bash","summary":"ls","input":"{}","tool_kind":"teleport"}"#;
        let decoded: ChatEntry = serde_json::from_str(later).expect("an unknown kind decodes");
        assert!(
            matches!(
                decoded,
                ChatEntry::Tool {
                    kind: ToolKind::Unknown,
                    ..
                }
            ),
            "{decoded:?}"
        );
    }

    #[test]
    fn load_chat_message_round_trips() {
        let msg = ClientMessage::LoadChat {
            session_id: "s1".to_string(),
            request_id: Some("req-chat".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"load_chat""#));
        assert!(json.contains(r#""request_id":"req-chat""#));
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::LoadChat {
                session_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-chat"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn unload_chat_message_round_trips() {
        let msg = ClientMessage::UnloadChat {
            session_id: "s1".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(json, r#"{"type":"unload_chat","session_id":"s1"}"#);
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::UnloadChat { session_id } => assert_eq!(session_id, "s1"),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn follow_transcript_message_round_trips() {
        let msg = ClientMessage::FollowTranscript {
            source: TranscriptSource::DispatchRun {
                run_id: "r1".to_string(),
            },
            request_id: Some("q1".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"follow_transcript""#), "{json}");
        assert!(json.contains(r#""kind":"dispatch_run""#), "{json}");
        assert!(json.contains(r#""run_id":"r1""#), "{json}");
        assert!(json.contains(r#""request_id":"q1""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::FollowTranscript { source, request_id } => {
                assert_eq!(
                    source,
                    TranscriptSource::DispatchRun {
                        run_id: "r1".to_string()
                    }
                );
                assert_eq!(request_id.as_deref(), Some("q1"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn unfollow_transcript_message_round_trips() {
        let msg = ClientMessage::UnfollowTranscript {
            source: TranscriptSource::DispatchRun {
                run_id: "r1".to_string(),
            },
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"unfollow_transcript","source":{"kind":"dispatch_run","run_id":"r1"}}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::UnfollowTranscript { source } => {
                assert_eq!(
                    source,
                    TranscriptSource::DispatchRun {
                        run_id: "r1".to_string()
                    }
                );
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn transcript_messages_round_trip() {
        let entries = vec![ChatEntry::Answer {
            id: "a1".to_string(),
            text: "Running them now.".to_string(),
            live: true,
        }];
        let backfill = DaemonMessage::Transcript {
            source: TranscriptSource::DispatchRun {
                run_id: "r1".to_string(),
            },
            entries: entries.clone(),
            hidden: 3,
            request_id: None,
        };
        let json = serde_json::to_string(&backfill).expect("serialize");
        assert!(json.contains(r#""type":"transcript""#), "{json}");
        assert!(!json.contains("request_id"), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::Transcript {
                source,
                entries: decoded,
                hidden,
                request_id,
            } => {
                assert_eq!(
                    source,
                    TranscriptSource::DispatchRun {
                        run_id: "r1".to_string()
                    }
                );
                assert_eq!(decoded, entries);
                assert_eq!(hidden, 3);
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let append = DaemonMessage::TranscriptAppend {
            source: TranscriptSource::DispatchRun {
                run_id: "r1".to_string(),
            },
            entries: entries.clone(),
            ended: true,
        };
        let json = serde_json::to_string(&append).expect("serialize");
        assert!(json.contains(r#""type":"transcript_append""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::TranscriptAppend {
                source,
                entries: decoded,
                ended,
            } => {
                assert_eq!(
                    source,
                    TranscriptSource::DispatchRun {
                        run_id: "r1".to_string()
                    }
                );
                assert_eq!(decoded, entries);
                assert!(ended);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn transcript_source_subagent_round_trips() {
        let source = TranscriptSource::Subagent {
            session_id: "s1".to_string(),
            agent_id: "a1b2".to_string(),
        };
        let json = serde_json::to_string(&source).expect("serializes");
        assert_eq!(
            json,
            r#"{"kind":"subagent","session_id":"s1","agent_id":"a1b2"}"#
        );
        let back: TranscriptSource = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, source);
    }

    #[test]
    fn run_subagent_transcript_source_round_trips() {
        let source = TranscriptSource::RunSubagent {
            run_id: "r1".to_string(),
            agent_id: "a1".to_string(),
        };
        let json = serde_json::to_string(&source).expect("serializes");
        assert_eq!(
            json,
            r#"{"kind":"run_subagent","run_id":"r1","agent_id":"a1"}"#
        );
        let back: TranscriptSource = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, source);
    }

    #[test]
    fn an_unknown_transcript_source_decodes_as_unknown() {
        let msg: ClientMessage = serde_json::from_str(
            r#"{"type":"unfollow_transcript","source":{"kind":"hologram","agent_id":"a"}}"#,
        )
        .expect("an unknown source decodes in place");
        assert!(matches!(
            msg,
            ClientMessage::UnfollowTranscript {
                source: TranscriptSource::Unknown
            }
        ));
    }

    #[test]
    fn chat_send_message_round_trips() {
        let msg = ClientMessage::ChatSend {
            session_id: "s1".to_string(),
            text: "and the clippy gate too".to_string(),
            request_id: Some("req-send".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_send""#));
        assert!(json.contains(r#""request_id":"req-send""#));
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ChatSend {
                session_id,
                text,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(text, "and the clippy gate too");
                assert_eq!(request_id.as_deref(), Some("req-send"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_answer_message_round_trips() {
        for answer in [
            ChatAnswerKind::Option { number: 2 },
            ChatAnswerKind::Toggle { number: 1 },
            ChatAnswerKind::Submit,
            ChatAnswerKind::TypeSomething {
                text: "none of these".to_string(),
            },
            ChatAnswerKind::AllowWithText {
                text: "only this once".to_string(),
            },
            ChatAnswerKind::DenyWithText {
                text: "use the staging dir".to_string(),
            },
            ChatAnswerKind::Back,
            ChatAnswerKind::Skip,
            ChatAnswerKind::Reveal,
        ] {
            let msg = ClientMessage::ChatAnswer {
                session_id: "s1".to_string(),
                prompt_id: "p1".to_string(),
                answer: answer.clone(),
                request_id: Some("req-answer".to_string()),
            };
            let json = serde_json::to_string(&msg).expect("serialize");
            assert!(json.contains(r#""type":"chat_answer""#));
            assert!(json.contains(r#""request_id":"req-answer""#));
            match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
                ClientMessage::ChatAnswer {
                    session_id,
                    prompt_id,
                    answer: decoded,
                    request_id,
                } => {
                    assert_eq!(session_id, "s1");
                    assert_eq!(prompt_id, "p1");
                    assert_eq!(decoded, answer, "{json}");
                    assert_eq!(request_id.as_deref(), Some("req-answer"));
                }
                other => panic!("unexpected variant: {other:?}"),
            }
        }
    }

    #[test]
    fn chat_pull_and_send_draft_messages_round_trip() {
        let pull = ClientMessage::ChatPullDraft {
            session_id: "s1".to_string(),
            request_id: Some("req-pull".to_string()),
        };
        let json = serde_json::to_string(&pull).expect("serialize");
        assert!(json.contains(r#""type":"chat_pull_draft""#), "{json}");
        assert!(json.contains(r#""request_id":"req-pull""#), "{json}");
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ChatPullDraft {
                session_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-pull"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let send = ClientMessage::ChatSendDraft {
            session_id: "s1".to_string(),
            request_id: None,
        };
        let json = serde_json::to_string(&send).expect("serialize");
        assert_eq!(json, r#"{"type":"chat_send_draft","session_id":"s1"}"#);
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ChatSendDraft {
                session_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_clear_draft_message_round_trips() {
        let clear = ClientMessage::ChatClearDraft {
            session_id: "s1".to_string(),
            request_id: Some("req-clear".to_string()),
        };
        let json = serde_json::to_string(&clear).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"chat_clear_draft","session_id":"s1","request_id":"req-clear"}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ChatClearDraft {
                session_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-clear"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"chat_clear_draft","session_id":"s1"}"#;
        match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
            ClientMessage::ChatClearDraft { request_id, .. } => assert_eq!(request_id, None),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_draft_message_round_trips() {
        let msg = DaemonMessage::ChatDraft {
            session_id: "s1".to_string(),
            request_id: Some("req-pull".to_string()),
            text: "add a done command\nthen a list command".to_string(),
            cleared: true,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_draft""#), "{json}");
        assert!(json.contains(r#""request_id":"req-pull""#), "{json}");
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::ChatDraft {
                session_id,
                request_id,
                text,
                cleared,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-pull"));
                assert_eq!(text, "add a done command\nthen a list command");
                assert!(cleared);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"chat_draft","session_id":"s1","text":"hi","cleared":false}"#;
        match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
            DaemonMessage::ChatDraft {
                request_id,
                cleared,
                ..
            } => {
                assert_eq!(request_id, None);
                assert!(!cleared);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn search_files_message_round_trips() {
        let msg = ClientMessage::SearchFiles {
            session_id: "s1".to_string(),
            query: "lib".to_string(),
            limit: Some(5),
            request_id: Some("req-files".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"search_files","session_id":"s1","query":"lib","limit":5,"request_id":"req-files"}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::SearchFiles {
                session_id,
                query,
                limit,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(query, "lib");
                assert_eq!(limit, Some(5));
                assert_eq!(request_id.as_deref(), Some("req-files"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"search_files","session_id":"s1","query":""}"#;
        match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
            ClientMessage::SearchFiles {
                query,
                limit,
                request_id,
                ..
            } => {
                assert_eq!(query, "");
                assert_eq!(limit, None);
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn file_matches_message_round_trips() {
        let msg = DaemonMessage::FileMatches {
            session_id: "s1".to_string(),
            matches: vec![FileMatch {
                path: "src/lib.rs".to_string(),
                reference: "@src/lib.rs".to_string(),
            }],
            truncated: true,
            request_id: Some("req-files".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"file_matches","session_id":"s1","matches":[{"path":"src/lib.rs","reference":"@src/lib.rs"}],"truncated":true,"request_id":"req-files"}"#
        );
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::FileMatches {
                session_id,
                matches,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(matches.len(), 1);
                assert_eq!(matches[0].path, "src/lib.rs");
                assert_eq!(matches[0].reference, "@src/lib.rs");
                assert!(truncated);
                assert_eq!(request_id.as_deref(), Some("req-files"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"file_matches","session_id":"s1"}"#;
        match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
            DaemonMessage::FileMatches {
                matches,
                truncated,
                request_id,
                ..
            } => {
                assert_eq!(matches.len(), 0);
                assert!(!truncated);
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn list_catalog_round_trips() {
        let msg = ClientMessage::ListCatalog {
            session_id: "s1".to_string(),
            request_id: Some("req-cat".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"list_catalog","session_id":"s1","request_id":"req-cat"}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ListCatalog {
                session_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-cat"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"list_catalog","session_id":"s1"}"#;
        match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
            ClientMessage::ListCatalog { request_id, .. } => assert_eq!(request_id, None),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn catalog_round_trips_with_and_without_a_description() {
        let msg = DaemonMessage::Catalog {
            session_id: "s1".to_string(),
            entries: vec![
                CatalogEntry {
                    name: "compact".to_string(),
                    kind: CatalogEntryKind::Command,
                    description: Some("Compress the conversation.".to_string()),
                    source: CatalogEntrySource::BuiltIn,
                    opens_terminal: false,
                },
                CatalogEntry {
                    name: "deploy".to_string(),
                    kind: CatalogEntryKind::Skill,
                    description: None,
                    source: CatalogEntrySource::Project,
                    opens_terminal: true,
                },
            ],
            request_id: Some("req-cat".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"catalog","session_id":"s1","entries":[{"name":"compact","kind":"command","description":"Compress the conversation.","source":"built_in","opens_terminal":false},{"name":"deploy","kind":"skill","source":"project","opens_terminal":true}],"request_id":"req-cat"}"#
        );
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::Catalog {
                session_id,
                entries,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(entries.len(), 2);
                assert_eq!(
                    entries[0].description.as_deref(),
                    Some("Compress the conversation.")
                );
                assert_eq!(entries[0].source, CatalogEntrySource::BuiltIn);
                assert_eq!(entries[1].kind, CatalogEntryKind::Skill);
                assert_eq!(entries[1].description, None);
                assert!(entries[1].opens_terminal);
                assert_eq!(request_id.as_deref(), Some("req-cat"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"catalog","session_id":"s1"}"#;
        match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
            DaemonMessage::Catalog {
                entries,
                request_id,
                ..
            } => {
                assert_eq!(entries.len(), 0);
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn get_tool_result_and_tool_result_round_trip() {
        let msg = ClientMessage::GetToolResult {
            session_id: "s1".to_string(),
            tool_id: "toolu_1".to_string(),
            request_id: Some("req-tr".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"get_tool_result","session_id":"s1","tool_id":"toolu_1","request_id":"req-tr"}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::GetToolResult {
                session_id,
                tool_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(tool_id, "toolu_1");
                assert_eq!(request_id.as_deref(), Some("req-tr"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"get_tool_result","session_id":"s1","tool_id":"toolu_1"}"#;
        match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
            ClientMessage::GetToolResult { request_id, .. } => assert_eq!(request_id, None),
            other => panic!("unexpected variant: {other:?}"),
        }

        let reply = DaemonMessage::ToolResult {
            session_id: "s1".to_string(),
            tool_id: "toolu_1".to_string(),
            text: Some("the whole result".to_string()),
            truncated: true,
            request_id: Some("req-tr".to_string()),
        };
        let json = serde_json::to_string(&reply).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"tool_result","session_id":"s1","tool_id":"toolu_1","text":"the whole result","truncated":true,"request_id":"req-tr"}"#
        );
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::ToolResult {
                session_id,
                tool_id,
                text,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(tool_id, "toolu_1");
                assert_eq!(text.as_deref(), Some("the whole result"));
                assert!(truncated);
                assert_eq!(request_id.as_deref(), Some("req-tr"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn a_tool_result_without_text_or_truncated_decodes() {
        let bare = r#"{"type":"tool_result","session_id":"s1","tool_id":"toolu_1"}"#;
        match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
            DaemonMessage::ToolResult {
                session_id,
                tool_id,
                text,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(tool_id, "toolu_1");
                assert_eq!(text, None);
                assert!(!truncated);
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn a_catalog_entry_of_an_unknown_kind_or_source_still_decodes() {
        let json = r#"{"type":"catalog","session_id":"s1","entries":[{"name":"x","kind":"macro","source":"plugin"},{"name":"y","kind":"command","source":"user","opens_terminal":true}]}"#;
        match serde_json::from_str::<DaemonMessage>(json).expect("deserialize") {
            DaemonMessage::Catalog { entries, .. } => {
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].kind, CatalogEntryKind::Unknown);
                assert_eq!(entries[0].source, CatalogEntrySource::Unknown);
                assert!(!entries[0].opens_terminal);
                assert_eq!(entries[1].kind, CatalogEntryKind::Command);
                assert_eq!(entries[1].source, CatalogEntrySource::User);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn linear_context_round_trips() {
        let msg = DaemonMessage::LinearContext {
            team_keys: vec!["RT".to_string(), "LL".to_string()],
            workspace: Some("leftos".to_string()),
            key_configured: true,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"linear_context","team_keys":["RT","LL"],"workspace":"leftos","key_configured":true}"#
        );
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::LinearContext {
                team_keys,
                workspace,
                key_configured,
            } => {
                assert_eq!(team_keys, vec!["RT".to_string(), "LL".to_string()]);
                assert_eq!(workspace.as_deref(), Some("leftos"));
                assert!(key_configured);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"linear_context"}"#;
        match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
            DaemonMessage::LinearContext {
                team_keys,
                workspace,
                key_configured,
            } => {
                assert_eq!(team_keys.len(), 0);
                assert_eq!(workspace, None);
                assert!(!key_configured);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn the_linear_settings_feature_is_linear_settings() {
        assert_eq!(FEATURE_LINEAR_SETTINGS, "linear_settings");
    }

    #[test]
    fn linear_settings_requests_round_trip() {
        let set = ClientMessage::SetLinearKey {
            key: Some(Secret("lin_api_very_secret".to_string())),
            request_id: Some("req-l1".to_string()),
        };
        let debug = format!("{set:?}");
        assert!(!debug.contains("lin_api_very_secret"), "{debug}");
        let json = serde_json::to_string(&set).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"set_linear_key","key":"lin_api_very_secret","request_id":"req-l1"}"#
        );
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::SetLinearKey { key, request_id } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(key, Some(Secret("lin_api_very_secret".to_string())));
        assert_eq!(request_id.as_deref(), Some("req-l1"));
        let clear: ClientMessage =
            serde_json::from_str(r#"{"type":"set_linear_key"}"#).expect("a clear decodes");
        assert!(matches!(
            clear,
            ClientMessage::SetLinearKey {
                key: None,
                request_id: None
            }
        ));

        let enabled = ClientMessage::SetLinearEnabled {
            enabled: false,
            request_id: Some("req-l2".to_string()),
        };
        let json = serde_json::to_string(&enabled).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"set_linear_enabled","enabled":false,"request_id":"req-l2"}"#
        );
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(
            back,
            ClientMessage::SetLinearEnabled { enabled: false, request_id: Some(id) } if id == "req-l2"
        ));

        let test = ClientMessage::TestLinear {
            request_id: Some("req-l3".to_string()),
        };
        let json = serde_json::to_string(&test).expect("serialize");
        assert_eq!(json, r#"{"type":"test_linear","request_id":"req-l3"}"#);
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(matches!(
            back,
            ClientMessage::TestLinear { request_id: Some(id) } if id == "req-l3"
        ));
    }

    #[test]
    fn linear_status_and_test_round_trip() {
        let status = DaemonMessage::LinearStatus {
            enabled: true,
            key: LinearKeyState::Environment,
            workspace_name: Some("Acme".to_string()),
            team_keys: vec!["RT".to_string()],
            last_error: Some("Linear answered HTTP 500".to_string()),
            key_saved: true,
        };
        let json = serde_json::to_string(&status).expect("serialize");
        assert!(json.contains(r#""type":"linear_status""#), "{json}");
        assert!(json.contains(r#""key":"environment""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::LinearStatus {
            enabled,
            key,
            workspace_name,
            team_keys,
            last_error,
            key_saved,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert!(enabled);
        assert_eq!(key, LinearKeyState::Environment);
        assert_eq!(workspace_name.as_deref(), Some("Acme"));
        assert_eq!(team_keys, vec!["RT".to_string()]);
        assert_eq!(last_error.as_deref(), Some("Linear answered HTTP 500"));
        assert!(key_saved);

        let reply = DaemonMessage::LinearTest {
            workspace_name: None,
            team_keys: Vec::new(),
            error: Some("Linear refused the API key".to_string()),
            request_id: Some("req-l4".to_string()),
        };
        let json = serde_json::to_string(&reply).expect("serialize");
        assert!(json.contains(r#""type":"linear_test""#), "{json}");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::LinearTest {
            workspace_name,
            team_keys,
            error,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(workspace_name, None);
        assert_eq!(team_keys, Vec::<String>::new());
        assert_eq!(error.as_deref(), Some("Linear refused the API key"));
        assert_eq!(request_id.as_deref(), Some("req-l4"));
    }

    #[test]
    fn a_bare_linear_status_decodes_with_the_defaults() {
        let bare = r#"{"type":"linear_status","enabled":false,"key":"stored"}"#;
        let DaemonMessage::LinearStatus {
            enabled,
            key,
            workspace_name,
            team_keys,
            last_error,
            key_saved,
        } = serde_json::from_str::<DaemonMessage>(bare).expect("deserialize")
        else {
            panic!("decoded as another message: {bare}");
        };
        assert!(!enabled);
        assert_eq!(key, LinearKeyState::Stored);
        assert_eq!(workspace_name, None);
        assert_eq!(team_keys, Vec::<String>::new());
        assert_eq!(last_error, None);
        assert!(!key_saved, "an older daemon's status reads as no saved key");
    }

    #[test]
    fn an_unknown_linear_key_state_decodes_as_unknown() {
        let state: LinearKeyState =
            serde_json::from_str(r#""later""#).expect("an unknown state decodes");
        assert_eq!(state, LinearKeyState::Unknown);
    }

    #[test]
    fn get_linear_issues_round_trips() {
        let msg = ClientMessage::GetLinearIssues {
            identifiers: vec!["RT-134".to_string(), "RT-116".to_string()],
            request_id: Some("req-linear".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"get_linear_issues","identifiers":["RT-134","RT-116"],"request_id":"req-linear"}"#
        );
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::GetLinearIssues {
                identifiers,
                request_id,
            } => {
                assert_eq!(
                    identifiers,
                    vec!["RT-134".to_string(), "RT-116".to_string()]
                );
                assert_eq!(request_id.as_deref(), Some("req-linear"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let bare = r#"{"type":"get_linear_issues","identifiers":["RT-1"]}"#;
        match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
            ClientMessage::GetLinearIssues { request_id, .. } => assert_eq!(request_id, None),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn linear_issues_round_trip_with_every_field_and_with_only_the_required_ones() {
        let fetched_at = "2026-11-18T09:30:00Z"
            .parse::<DateTime<Utc>>()
            .expect("a valid time");
        let updated_at = "2026-11-17T12:00:00Z"
            .parse::<DateTime<Utc>>()
            .expect("a valid time");
        let msg = DaemonMessage::LinearIssues {
            issues: vec![
                LinearIssue {
                    identifier: "RT-134".to_string(),
                    title: "Linear protocol messages".to_string(),
                    url: "https://linear.app/leftos/issue/RT-134/linear-protocol-messages"
                        .to_string(),
                    state: Some(LinearState {
                        name: "In Progress".to_string(),
                        kind: LinearStateKind::Started,
                        color: "#f2c94c".to_string(),
                    }),
                    priority: 2,
                    priority_label: "High".to_string(),
                    project: Some("Linear links".to_string()),
                    releases: vec!["v0.9.0-alpha".to_string()],
                    assignee: Some("Sam".to_string()),
                    updated_at: Some(updated_at),
                    completed_at: None,
                    fetched_at,
                    stale: false,
                },
                LinearIssue {
                    identifier: "RT-1".to_string(),
                    title: "Bare issue".to_string(),
                    url: "https://linear.app/leftos/issue/RT-1".to_string(),
                    state: None,
                    priority: 0,
                    priority_label: String::new(),
                    project: None,
                    releases: Vec::new(),
                    assignee: None,
                    updated_at: None,
                    completed_at: None,
                    fetched_at,
                    stale: false,
                },
            ],
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(
            json,
            r##"{"type":"linear_issues","issues":[{"identifier":"RT-134","title":"Linear protocol messages","url":"https://linear.app/leftos/issue/RT-134/linear-protocol-messages","state":{"name":"In Progress","kind":"started","color":"#f2c94c"},"priority":2,"priority_label":"High","project":"Linear links","releases":["v0.9.0-alpha"],"assignee":"Sam","updated_at":"2026-11-17T12:00:00Z","fetched_at":"2026-11-18T09:30:00Z","stale":false},{"identifier":"RT-1","title":"Bare issue","url":"https://linear.app/leftos/issue/RT-1","priority":0,"priority_label":"","releases":[],"fetched_at":"2026-11-18T09:30:00Z","stale":false}]}"##
        );
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::LinearIssues { issues } => {
                assert_eq!(issues.len(), 2);
                let full = &issues[0];
                assert_eq!(full.identifier, "RT-134");
                assert_eq!(full.priority, 2);
                assert_eq!(full.priority_label, "High");
                assert_eq!(full.project.as_deref(), Some("Linear links"));
                assert_eq!(full.releases, vec!["v0.9.0-alpha".to_string()]);
                assert_eq!(full.assignee.as_deref(), Some("Sam"));
                let state = full.state.as_ref().expect("state");
                assert_eq!(state.name, "In Progress");
                assert_eq!(state.kind, LinearStateKind::Started);
                assert_eq!(state.color, "#f2c94c");
                assert_eq!(full.updated_at, Some(updated_at));
                assert_eq!(full.fetched_at, fetched_at);
                assert!(!full.stale);
                let bare = &issues[1];
                assert_eq!(bare.state, None);
                assert_eq!(bare.priority, 0);
                assert_eq!(bare.priority_label, "");
                assert_eq!(bare.project, None);
                assert_eq!(bare.releases.len(), 0);
                assert_eq!(bare.assignee, None);
                assert_eq!(bare.updated_at, None);
                assert_eq!(bare.fetched_at, fetched_at);
                assert!(!bare.stale);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn a_linear_issue_without_completed_at_still_reads() {
        let completed_at = "2026-11-17T12:30:00Z"
            .parse::<DateTime<Utc>>()
            .expect("a valid time");
        let issue = LinearIssue {
            identifier: "RT-7".to_string(),
            title: "Done issue".to_string(),
            url: "https://linear.app/leftos/issue/RT-7".to_string(),
            state: None,
            priority: 0,
            priority_label: String::new(),
            project: None,
            releases: Vec::new(),
            assignee: None,
            updated_at: None,
            completed_at: Some(completed_at),
            fetched_at: completed_at,
            stale: false,
        };
        let json = serde_json::to_string(&issue).expect("serialize");
        assert!(
            json.contains(r#""completed_at":"2026-11-17T12:30:00Z""#),
            "{json}"
        );
        let back: LinearIssue = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, issue);

        let old = r#"{"identifier":"RT-7","title":"Done issue","url":"https://linear.app/leftos/issue/RT-7","fetched_at":"2026-11-17T12:30:00Z"}"#;
        let read: LinearIssue = serde_json::from_str(old).expect("an older copy reads");
        assert_eq!(read.completed_at, None);
        let without = serde_json::to_string(&LinearIssue {
            completed_at: None,
            ..issue
        })
        .expect("serialize");
        assert!(!without.contains("completed_at"), "{without}");
    }

    #[test]
    fn a_linear_state_of_an_unknown_type_still_decodes() {
        let json = r##"{"type":"linear_issues","issues":[{"identifier":"RT-1","title":"x","url":"https://linear.app/leftos/issue/RT-1","state":{"name":"Paused","kind":"paused","color":"#999999"},"fetched_at":"2026-11-18T09:30:00Z"}]}"##;
        match serde_json::from_str::<DaemonMessage>(json).expect("deserialize") {
            DaemonMessage::LinearIssues { issues } => {
                assert_eq!(issues.len(), 1);
                let state = issues[0].state.as_ref().expect("state");
                assert_eq!(state.kind, LinearStateKind::Unknown);
                assert_eq!(state.name, "Paused");
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_message_round_trips() {
        let msg = DaemonMessage::Chat {
            session_id: "s1".to_string(),
            entries: sample_chat_entries(),
            hidden: 3,
            screen: sample_chat_screen(),
            request_id: Some("req-chat".to_string()),
            catching_up: false,
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat""#));
        assert!(json.contains(r#""request_id":"req-chat""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::Chat {
                session_id,
                entries,
                hidden,
                screen,
                request_id,
                ..
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(entries, sample_chat_entries());
                assert_eq!(hidden, 3);
                assert_eq!(screen, sample_chat_screen());
                assert_eq!(request_id.as_deref(), Some("req-chat"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_append_message_round_trips() {
        let entries = sample_chat_entries();
        let msg = DaemonMessage::ChatAppend {
            session_id: "s1".to_string(),
            entries: entries.clone(),
            removed: vec!["live:m1".to_string()],
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_append""#));
        assert!(json.contains(r#""removed":["live:m1"]"#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::ChatAppend {
                session_id,
                entries: decoded,
                removed,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(decoded, entries);
                assert_eq!(removed, vec!["live:m1".to_string()]);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn a_chat_append_without_removed_decodes() {
        let json = r#"{"type":"chat_append","session_id":"s1","entries":[
            {"kind":"system","id":"sys1","text":"Conversation cleared"}]}"#;
        match serde_json::from_str::<DaemonMessage>(json).expect("an older append decodes") {
            DaemonMessage::ChatAppend {
                entries, removed, ..
            } => {
                assert_eq!(entries.len(), 1);
                assert_eq!(removed, Vec::<String>::new());
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_screen_changed_message_round_trips() {
        let screen = sample_chat_screen();
        let msg = DaemonMessage::ChatScreenChanged {
            session_id: "s1".to_string(),
            screen: screen.clone(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_screen_changed""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::ChatScreenChanged {
                session_id,
                screen: decoded,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(decoded, screen);
                let prompt = decoded.prompt.expect("the prompt survives");
                assert!(prompt.multi);
                assert_eq!(prompt.cursor, Some(2));
                assert!(prompt.questions[0].current);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    fn sample_stretch_lines() -> Vec<StretchLine> {
        let at = |text: &str| text.parse::<DateTime<Utc>>().expect("a valid time");
        vec![
            StretchLine {
                id: "u-1".to_string(),
                from_entry: "u-1".to_string(),
                to_entry: "t-2".to_string(),
                started_at: Some(at("2026-10-30T10:00:00Z")),
                ended_at: Some(at("2026-10-30T10:04:00Z")),
                text: "Fix the login bug (4m, 1 tool)".to_string(),
                source: SummarySource::Template,
            },
            StretchLine {
                id: "u-1#1".to_string(),
                from_entry: "a-3".to_string(),
                to_entry: "a-3".to_string(),
                started_at: None,
                ended_at: None,
                text: "Done".to_string(),
                source: SummarySource::Model,
            },
        ]
    }

    #[test]
    fn a_stretch_line_round_trips_and_leaves_out_unknown_times() {
        let lines = sample_stretch_lines();
        for line in &lines {
            let json = serde_json::to_string(line).expect("serialize");
            assert_eq!(
                json.contains("started_at"),
                line.started_at.is_some(),
                "{json}"
            );
            let decoded: StretchLine = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(&decoded, line);
        }
        let json = serde_json::to_string(&lines[0]).expect("serialize");
        assert!(json.contains(r#""source":"template""#), "{json}");
        assert!(json.contains(r#""from_entry":"u-1""#), "{json}");
    }

    #[test]
    fn load_summary_message_round_trips() {
        let msg = ClientMessage::LoadSummary {
            session_id: "s1".to_string(),
            request_id: Some("req-summary".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"load_summary""#));
        assert!(json.contains(r#""request_id":"req-summary""#));
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::LoadSummary {
                session_id,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-summary"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn unload_summary_message_round_trips() {
        let msg = ClientMessage::UnloadSummary {
            session_id: "s1".to_string(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert_eq!(json, r#"{"type":"unload_summary","session_id":"s1"}"#);
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::UnloadSummary { session_id } => assert_eq!(session_id, "s1"),
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn summary_message_round_trips() {
        let msg = DaemonMessage::Summary {
            session_id: "s1".to_string(),
            lines: sample_stretch_lines(),
            request_id: Some("req-summary".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"summary""#));
        assert!(json.contains(r#""request_id":"req-summary""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::Summary {
                session_id,
                lines,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(lines, sample_stretch_lines());
                assert_eq!(request_id.as_deref(), Some("req-summary"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn summary_append_message_round_trips() {
        let msg = DaemonMessage::SummaryAppend {
            session_id: "s1".to_string(),
            lines: sample_stretch_lines(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"summary_append""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::SummaryAppend { session_id, lines } => {
                assert_eq!(session_id, "s1");
                assert_eq!(lines, sample_stretch_lines());
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn chat_model_message_round_trips() {
        let msg = DaemonMessage::ChatModel {
            session_id: "s1".to_string(),
            model: Some("model-7".to_string()),
            label: Some("Model 7".to_string()),
            effort: Some("high".to_string()),
            switch_command: Some("/model".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_model""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::ChatModel {
                session_id,
                model,
                label,
                effort,
                switch_command,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(model.as_deref(), Some("model-7"));
                assert_eq!(label.as_deref(), Some("Model 7"));
                assert_eq!(effort.as_deref(), Some("high"));
                assert_eq!(switch_command.as_deref(), Some("/model"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
        let cleared = DaemonMessage::ChatModel {
            session_id: "s1".to_string(),
            model: None,
            label: None,
            effort: None,
            switch_command: None,
        };
        let json = serde_json::to_string(&cleared).expect("serialize");
        assert_eq!(json, r#"{"type":"chat_model","session_id":"s1"}"#);
        assert!(matches!(
            serde_json::from_str::<DaemonMessage>(&json).expect("deserialize"),
            DaemonMessage::ChatModel {
                model: None,
                label: None,
                switch_command: None,
                ..
            }
        ));
        assert_eq!(FEATURE_CHAT_MODEL, "chat_model");
    }

    #[test]
    fn chat_work_message_round_trips() {
        let since = "2026-10-30T12:00:00Z"
            .parse::<DateTime<Utc>>()
            .expect("a valid time");
        let subagents = vec![
            WorkSubagent {
                id: "a1".to_string(),
                description: "Explore the map".to_string(),
                agent_type: Some("Explore".to_string()),
                since: Some(since),
                from_screen: false,
            },
            WorkSubagent {
                id: String::new(),
                description: String::new(),
                agent_type: None,
                since: None,
                from_screen: true,
            },
        ];
        let shells = vec![WorkShell {
            id: "b1".to_string(),
            description: "Run tests".to_string(),
            command: Some("cargo test".to_string()),
            since: Some(since),
            from_screen: false,
        }];
        let msg = DaemonMessage::ChatWork {
            session_id: "s1".to_string(),
            subagents: subagents.clone(),
            shells: shells.clone(),
            wakeup_at: Some(since),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_work""#));
        match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
            DaemonMessage::ChatWork {
                session_id,
                subagents: read_subagents,
                shells: read_shells,
                wakeup_at,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(read_subagents, subagents);
                assert_eq!(read_shells, shells);
                assert_eq!(wakeup_at, Some(since));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn a_chat_prompt_without_multi_cursor_or_current_decodes() {
        let json = r#"{"id":"p1","kind":"question","subject":"Pick","body":"",
            "questions":[{"label":"Next fn","answered":true}]}"#;
        let prompt: ChatPrompt = serde_json::from_str(json).expect("an older prompt decodes");
        assert!(!prompt.multi);
        assert_eq!(prompt.cursor, None);
        assert!(!prompt.questions[0].current);
    }

    #[test]
    fn an_agent_entry_round_trips_as_kind_agent() {
        let entry = ChatEntry::Agent {
            id: "ag1".to_string(),
            from: "yaat-3a".to_string(),
            text: "The fix is on main.".to_string(),
        };
        let json = serde_json::to_string(&entry).expect("serialize");
        assert_eq!(
            json,
            r#"{"kind":"agent","id":"ag1","from":"yaat-3a","text":"The fix is on main."}"#
        );
        let decoded: ChatEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, entry);
    }

    #[test]
    fn chat_entry_round_trips_every_variant() {
        for entry in sample_chat_entries() {
            let json = serde_json::to_string(&entry).expect("serialize");
            let decoded: ChatEntry = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(decoded, entry, "{json}");
        }
        // Unset optionals stay off the wire and decode back to `None`.
        for entry in [
            ChatEntry::Thinking {
                id: "t2".to_string(),
                secs: None,
            },
            ChatEntry::Tool {
                id: "tool2".to_string(),
                name: "Read".to_string(),
                summary: "README.md".to_string(),
                input: String::new(),
                result: None,
                parent_id: None,
                tail_paths: Vec::new(),
                kind: ToolKind::Read,
                script: None,
            },
            ChatEntry::TurnEnd {
                id: "end2".to_string(),
                duration_ms: None,
            },
        ] {
            let json = serde_json::to_string(&entry).expect("serialize");
            let decoded: ChatEntry = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(decoded, entry, "{json}");
        }
    }

    #[test]
    fn chat_entry_unknown_kind_decodes_to_unknown() {
        let entry: ChatEntry =
            serde_json::from_str(r#"{"kind":"hologram","id":"x1"}"#).expect("decode");
        assert_eq!(entry, ChatEntry::Unknown);

        // An unknown row inside a message leaves the message decodable.
        let json = r#"{"type":"chat_append","session_id":"s1","entries":[
            {"kind":"hologram","id":"x1"},
            {"kind":"system","id":"sys2","text":"Conversation cleared"}]}"#;
        match serde_json::from_str::<DaemonMessage>(json).expect("decode message") {
            DaemonMessage::ChatAppend {
                session_id,
                entries,
                ..
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0], ChatEntry::Unknown);
                assert_eq!(
                    entries[1],
                    ChatEntry::System {
                        id: "sys2".to_string(),
                        text: "Conversation cleared".to_string(),
                    }
                );
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    #[test]
    fn composer_state_unknown_decodes_to_unknown() {
        let state: ComposerState =
            serde_json::from_str(r#"{"state":"teleporting"}"#).expect("decode");
        assert_eq!(state, ComposerState::Unknown);
        let known: ComposerState = serde_json::from_str(r#"{"state":"working"}"#).expect("decode");
        assert_eq!(known, ComposerState::Working);
        let overlay: ComposerState =
            serde_json::from_str(r#"{"state":"overlay","name":"help"}"#).expect("decode");
        assert_eq!(
            overlay,
            ComposerState::Overlay {
                name: "help".to_string()
            }
        );
    }

    #[test]
    fn composer_state_suggestion_round_trips() {
        let state = ComposerState::Suggestion {
            text: "write todo.py".to_string(),
        };
        let json = serde_json::to_string(&state).expect("encode");
        assert_eq!(json, r#"{"state":"suggestion","text":"write todo.py"}"#);
        let back: ComposerState = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, state);
    }

    #[test]
    fn chat_prompt_kind_unknown_decodes_to_unknown() {
        let kind: ChatPromptKind = serde_json::from_str(r#""telepathy""#).expect("decode");
        assert_eq!(kind, ChatPromptKind::Unknown);
        let known: ChatPromptKind = serde_json::from_str(r#""heads_up""#).expect("decode");
        assert_eq!(known, ChatPromptKind::HeadsUp);
        let picker: ChatPromptKind = serde_json::from_str(r#""model_picker""#).expect("decode");
        assert_eq!(picker, ChatPromptKind::ModelPicker);
        let confirm: ChatPromptKind = serde_json::from_str(r#""confirm""#).expect("decode");
        assert_eq!(confirm, ChatPromptKind::Confirm);
        assert_eq!(
            serde_json::to_string(&ChatPromptKind::ModelPicker).expect("encode"),
            r#""model_picker""#
        );
    }

    #[test]
    fn an_overlay_prompt_kind_round_trips() {
        let json = serde_json::to_string(&ChatPromptKind::Overlay).expect("encode");
        assert_eq!(json, r#""overlay""#);
        let kind: ChatPromptKind = serde_json::from_str(&json).expect("decode");
        assert_eq!(kind, ChatPromptKind::Overlay);
    }

    #[test]
    fn chat_prompt_kind_mcp_server_round_trips() {
        let json = serde_json::to_string(&ChatPromptKind::McpServer).expect("encode");
        assert_eq!(json, r#""mcp_server""#);
        let kind: ChatPromptKind = serde_json::from_str(&json).expect("decode");
        assert_eq!(kind, ChatPromptKind::McpServer);
    }

    #[test]
    fn chat_answer_kind_unknown_decodes_to_unknown() {
        let answer: ChatAnswerKind = serde_json::from_str(r#"{"kind":"bribe"}"#).expect("decode");
        assert_eq!(answer, ChatAnswerKind::Unknown);
        let known: ChatAnswerKind =
            serde_json::from_str(r#"{"kind":"option","number":3}"#).expect("decode");
        assert_eq!(known, ChatAnswerKind::Option { number: 3 });
    }

    #[test]
    fn chat_answer_kind_reveal_round_trips() {
        let json = serde_json::to_string(&ChatAnswerKind::Reveal).expect("encode");
        assert_eq!(json, r#"{"kind":"reveal"}"#);
        let back: ChatAnswerKind = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, ChatAnswerKind::Reveal);
    }

    #[test]
    fn chat_answer_kind_adjust_round_trips() {
        let raise = ChatAnswerKind::Adjust { raise: true };
        let json = serde_json::to_string(&raise).expect("encode");
        assert_eq!(json, r#"{"kind":"adjust","raise":true}"#);
        let back: ChatAnswerKind = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, raise);
        let lower: ChatAnswerKind =
            serde_json::from_str(r#"{"kind":"adjust","raise":false}"#).expect("decode");
        assert_eq!(lower, ChatAnswerKind::Adjust { raise: false });
    }

    #[test]
    fn chat_prompt_adjust_round_trips_and_defaults_to_none() {
        let mut prompt = ChatPrompt {
            id: "p1".to_owned(),
            kind: ChatPromptKind::ModelPicker,
            subject: "Select model".to_owned(),
            body: String::new(),
            options: Vec::new(),
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: None,
            adjust: None,
            preview: None,
        };
        let bare = serde_json::to_string(&prompt).expect("encode");
        assert!(!bare.contains("adjust"), "{bare}");
        let back: ChatPrompt = serde_json::from_str(&bare).expect("decode");
        assert_eq!(back.adjust, None);
        prompt.adjust = Some("High effort".to_owned());
        let json = serde_json::to_string(&prompt).expect("encode");
        assert!(json.contains(r#""adjust":"High effort""#), "{json}");
        let back: ChatPrompt = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, prompt);
    }

    #[test]
    fn chat_prompt_preview_round_trips_and_defaults_to_none() {
        let mut prompt = ChatPrompt {
            id: "p1".to_owned(),
            kind: ChatPromptKind::Question,
            subject: "Which layout?".to_owned(),
            body: String::new(),
            options: Vec::new(),
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: Some(1),
            adjust: None,
            preview: None,
        };
        let bare = serde_json::to_string(&prompt).expect("encode");
        assert!(!bare.contains("preview"), "{bare}");
        let back: ChatPrompt = serde_json::from_str(&bare).expect("decode");
        assert_eq!(back.preview, None);
        prompt.preview = Some("+--+\n| A |\n+--+".to_owned());
        let json = serde_json::to_string(&prompt).expect("encode");
        assert!(json.contains(r#""preview":"+--+\n| A |\n+--+""#), "{json}");
        let back: ChatPrompt = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, prompt);
        prompt.preview = Some(String::new());
        let json = serde_json::to_string(&prompt).expect("encode");
        assert!(json.contains(r#""preview":"""#), "{json}");
        let back: ChatPrompt = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, prompt);
    }

    #[test]
    fn chat_message_decodes_with_defaults() {
        let json = r#"{"type":"chat","session_id":"s1","screen":{"composer":{"state":"ready"}}}"#;
        match serde_json::from_str::<DaemonMessage>(json).expect("decode") {
            DaemonMessage::Chat {
                session_id,
                entries,
                hidden,
                screen,
                request_id,
                ..
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(entries, Vec::<ChatEntry>::new());
                assert_eq!(hidden, 0);
                assert_eq!(screen.composer, ComposerState::Ready);
                assert_eq!(screen.prompt, None);
                assert_eq!(request_id, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }

        // The prompt's vecs and flags default too, so a card is readable with
        // only its text.
        let bare_prompt = r#"{"type":"chat","session_id":"s1","screen":{
            "composer":{"state":"dialog"},
            "prompt":{"id":"p1","kind":"question","subject":"Which dir?","body":""}}}"#;
        match serde_json::from_str::<DaemonMessage>(bare_prompt).expect("decode") {
            DaemonMessage::Chat { screen, .. } => {
                let prompt = screen.prompt.expect("prompt");
                assert_eq!(prompt.kind, ChatPromptKind::Question);
                assert_eq!(prompt.options, Vec::<ChatOption>::new());
                assert_eq!(prompt.questions, Vec::<ChatQuestionTab>::new());
                assert!(!prompt.can_amend);
                assert_eq!(prompt.always_allow_tip, None);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    /// A member as every release before the start sha wrote it.
    const MEMBER_WITHOUT_START_SHA: &str =
        r#"{"repo_id":"r1","repo_name":"App","branch":"main","worktree_path":"X:\\wt\\app"}"#;

    #[test]
    fn session_member_without_start_sha_parses_as_none() {
        let member: SessionMember =
            serde_json::from_str(MEMBER_WITHOUT_START_SHA).expect("an older member parses");
        assert_eq!(member.worktree_path, r"X:\wt\app");
        assert_eq!(member.start_sha, None);
    }

    #[test]
    fn session_member_skips_a_none_start_sha() {
        let mut member: SessionMember =
            serde_json::from_str(MEMBER_WITHOUT_START_SHA).expect("an older member parses");
        let bare = serde_json::to_string(&member).expect("serialize the member");
        assert!(!bare.contains("start_sha"), "absent when none: {bare}");

        member.start_sha = Some("0123abcd".to_owned());
        let value = serde_json::to_value(&member).expect("serialize the member");
        assert_eq!(value["start_sha"], "0123abcd");
        let back: SessionMember = serde_json::from_value(value).expect("parse it back");
        assert_eq!(back, member);
    }
}
