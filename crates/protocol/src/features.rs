//! The names the two sides of a connection advertise features by, and the fixed texts and size
//! caps they share.

/// The version this build reports to the other side of a connection: the
/// daemon sends it as `Welcome.build_version`, a client as
/// `Hello.client_version`. Every crate in the workspace shares the version, so
/// this is the one string both sides of a connection compare.
pub const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");

/// `Welcome.features` entry: the daemon keeps a per-agent launch command
/// ([`crate::ClientMessage::SetAgentCommand`], [`crate::DaemonMessage::AgentCommands`]). A
/// client offers the launch-command rows only when the connected daemon lists
/// it.
pub const FEATURE_AGENT_COMMANDS: &str = "agent_commands";

/// `Welcome.features` entry: the daemon pairs tailnet devices — an unpaired
/// device asks ([`crate::ClientMessage::DevicePairRequest`]), the owner's local
/// client approves ([`crate::ClientMessage::ApproveDevice`]), and the device redeems
/// a one-time code for its token ([`crate::DaemonMessage::DeviceToken`]). A client
/// offers the pairing flow only when the connected daemon lists it.
pub const FEATURE_DEVICE_PAIRING: &str = "device_pairing";

/// `Welcome.features` entry: blocking a device ([`crate::ClientMessage::RevokeDevice`])
/// or forgetting it ([`crate::ClientMessage::ForgetDevice`]) ends its live tailnet
/// connections at once, a block holds until the device is forgotten, and
/// [`crate::DeviceInfo::connected`] counts each device's live connections. A client
/// offers Block only when the connected daemon lists it.
pub const FEATURE_DEVICE_BLOCK: &str = "device_block";

/// `Welcome.features` entry: the daemon names itself with a stable id
/// (`Welcome.daemon_id`), kept across restarts, so a client can tell two
/// connections to the same daemon apart from connections to two daemons.
pub const FEATURE_DAEMON_ID: &str = "daemon_id";

/// `Welcome.features` entry: the daemon follows a file it can read for a
/// session ([`crate::ClientMessage::TailFile`], [`crate::DaemonMessage::FileTail`],
/// [`crate::ClientMessage::UntailFile`]). A client offers a tail only when the
/// connected daemon lists it.
pub const FEATURE_FILE_TAIL: &str = "file_tail";

/// `Welcome.features` entry: the daemon follows the log of a gate run it
/// published, named by the run, never by a path
/// ([`crate::ClientMessage::TailGateLog`], [`crate::DaemonMessage::GateLogTail`],
/// [`crate::ClientMessage::UntailGateLog`]). Listed only beside `gate_state`.
/// A client offers a gate log follow only when the connected daemon lists it.
pub const FEATURE_GATE_LOG_TAIL: &str = "gate_log_tail";

/// `Welcome.features` entry: the daemon reads a gate run's log for a view of
/// it: its outline and its numbered lines
/// ([`crate::ClientMessage::ViewGateLog`],
/// [`crate::ClientMessage::ReadGateLogLines`],
/// [`crate::ClientMessage::UnviewGateLog`],
/// [`crate::ClientMessage::FindInGateLog`],
/// [`crate::DaemonMessage::GateLogOutline`],
/// [`crate::DaemonMessage::GateLogLines`],
/// [`crate::DaemonMessage::GateLogMatches`]). Listed only beside
/// `gate_log_tail`. A client offers the view only when the connected daemon
/// lists it.
pub const FEATURE_GATE_LOG_VIEW: &str = "gate_log_view";

/// `Welcome.features` entry: the daemon's log filter is reloadable at runtime
/// ([`crate::ClientMessage::SetDetailedLogging`], [`crate::DaemonMessage::DetailedLogging`]).
/// A client offers the Detailed logging switch only when the connected daemon
/// lists it.
pub const FEATURE_DETAILED_LOGGING: &str = "detailed_logging";

/// `Welcome.features` entry: the daemon sends a folder of a repo or worktree
/// as one archive ([`crate::ClientMessage::FetchFolder`]) and says what a path
/// names ([`crate::ClientMessage::StatPath`]). A client offers a folder fetch only
/// when the connected daemon lists it.
pub const FEATURE_FOLDER_FETCH: &str = "folder_fetch";

/// `Welcome.features` entry: the daemon answers [`crate::ClientMessage::StatPaths`]
/// with one [`crate::DaemonMessage::PathStats`]. A client sends it only when the
/// connected daemon lists it.
pub const FEATURE_STAT_BATCH: &str = "stat_batch";

/// The most targets one [`crate::ClientMessage::StatPaths`] is answered for: a
/// request naming more answers every entry [`crate::PathKind::Missing`].
pub const MAX_STAT_TARGETS: usize = 64;

/// `Welcome.features` entry: the daemon lists the folders a session's link
/// paths may lie in ([`crate::ClientMessage::ListSessionFolders`]) and serves
/// `FetchFile`, `FetchFolder` and `StatPath` from every git worktree of a
/// registered repo. A client asks only when the connected daemon lists it.
pub const FEATURE_SESSION_FOLDERS: &str = "session_folders";

/// `Welcome.features` entry: the host serves
/// [`crate::ClientMessage::FetchHostFile`], [`crate::ClientMessage::FetchHostFolder`] and
/// [`crate::ClientMessage::StatHostPath`]: any absolute path its user can read. A
/// client sends them only when the connected daemon lists it.
pub const FEATURE_HOST_PATHS: &str = "host_paths";

/// `Welcome.features` entry: the host answers [`crate::ClientMessage::GetHostInfo`]
/// with its OS, home folder and roots, and lists any folder its user can
/// read by its absolute host path ([`crate::ClientMessage::ListDir`]). A client
/// sends them only when the connected daemon lists it.
pub const FEATURE_HOST_BROWSE: &str = "host_browse";

/// `Welcome.features` entry: the daemon keeps a default shell for plain-shell
/// sessions and for the shell that hosts an interactive agent
/// ([`crate::ClientMessage::SetDefaultShell`], [`crate::DaemonMessage::DefaultShell`]) and
/// lists the shells its host has ([`crate::ClientMessage::ListShellChoices`],
/// [`crate::DaemonMessage::ShellChoices`]). A client offers the Default shell row
/// only when the connected daemon lists it.
pub const FEATURE_DEFAULT_SHELL: &str = "default_shell";

/// `Welcome.features` entry: the daemon keeps a host setting for how a
/// session's finished subagents are listed
/// ([`crate::ClientMessage::SetSubagentListing`], [`crate::DaemonMessage::SubagentListing`]).
/// A client offers the Finished subagents rows only when the connected daemon
/// lists it.
pub const FEATURE_SUBAGENT_LISTING: &str = "subagent_listing";

/// `Welcome.features` entry: the daemon reads, installs and removes its hooks
/// in an agent's user settings file ([`crate::ClientMessage::GetAgentUserHooks`],
/// [`crate::ClientMessage::SetAgentUserHooks`], [`crate::DaemonMessage::AgentUserHooks`]),
/// so a session the user starts by hand reports too. A client offers the
/// Hooks switch only when the connected daemon lists it.
pub const FEATURE_AGENT_USER_HOOKS: &str = "agent_user_hooks";

/// `Welcome.features` entry: the daemon answers [`crate::ClientMessage::ListAccounts`]
/// with [`crate::DaemonMessage::Accounts`] and may broadcast
/// [`crate::DaemonMessage::AccountsUpdated`]. A client asks for the accounts only
/// when the connected daemon lists it.
pub const FEATURE_ACCOUNTS: &str = "accounts";

/// `Welcome.features` entry: the daemon answers [`crate::ClientMessage::GetCosts`]
/// with [`crate::DaemonMessage::Costs`]. Listed exactly where [`FEATURE_ACCOUNTS`]
/// is. A client shows the costs only when the connected daemon lists it.
pub const FEATURE_COSTS: &str = "costs";

/// `Welcome.features` entry: the daemon broadcasts
/// [`crate::DaemonMessage::AccountEvent`] when something happens to the host's
/// accounts that a client may tell the user of, such as a switch.
pub const FEATURE_ACCOUNT_EVENTS: &str = "account_events";

/// `Welcome.features` entry: the host takes
/// [`crate::ClientMessage::SetAccountMaySpendCredits`] and sends
/// `AccountSnapshot.prepaid` and `may_spend_credits`.
pub const FEATURE_ACCOUNT_SPEND_CREDITS: &str = "account_spend_credits";

/// `Welcome.features` entry: the daemon pushes [`crate::DaemonMessage::GateState`]
/// and answers [`crate::ClientMessage::SetGateSlotCount`] and
/// [`crate::ClientMessage::GateHistory`]. A client shows the Gates view only when
/// the connected daemon lists it.
pub const FEATURE_GATE_STATE: &str = "gate_state";

/// `Welcome.features` entry: the daemon answers [`crate::ClientMessage::WatchPerf`]
/// and sends a subscribed connection one [`crate::DaemonMessage::Perf`] sample per
/// interval. A client shows the performance monitor only when the connected
/// daemon lists it.
pub const FEATURE_PERF_MONITOR: &str = "perf_monitor";

/// `Welcome.features` entry: the daemon answers
/// [`crate::ClientMessage::ListHostLayouts`] with [`crate::DaemonMessage::HostLayouts`],
/// listing its own hostname and every other client's non-empty layout on it.
/// A client asks a host for its layouts only when the host's daemon lists it.
pub const FEATURE_HOST_LAYOUTS: &str = "host_layouts";

/// `Welcome.features` entry: the daemon watches the dispatch tool's live-run
/// folder and sends [`crate::DaemonMessage::DispatchRuns`],
/// [`crate::DaemonMessage::DispatchRunUpdated`] and
/// [`crate::DaemonMessage::DispatchRunRemoved`]. A client draws dispatch runs only
/// when the connected daemon lists it.
pub const FEATURE_DISPATCH_RUNS: &str = "dispatch_runs";

/// `Welcome.features` entry: the daemon sends relay pushes to `apns` and
/// `fcm` subscriptions ([`crate::PushRegistration`]). A daemon lists it once it sends relay pushes.
pub const FEATURE_RELAY_PUSH: &str = "relay_push";

/// `Welcome.features` entry: the daemon answers a local
/// [`crate::ClientMessage::SendFallbackPush`] by sending every phone registered for
/// relay push one push its notification extension cannot open.
pub const FEATURE_FALLBACK_PUSH: &str = "fallback_push";

/// `Welcome.features` entry: the daemon saves a file a client sends into a
/// session's folder ([`crate::ClientMessage::UploadFile`]).
pub const FEATURE_UPLOAD_FILE: &str = "upload_file";

/// `Welcome.features` entry: the daemon records whether its owner is at the
/// desk from [`crate::ClientMessage::ReportPresence`], and while one live connection
/// reports `active` it holds a push to a subscription whose `hold_at_desk` is
/// on: a Needs you push arrives when the owner leaves, if the session still
/// needs the user, and a Finished push is dropped. A client sends a report
/// only to a daemon that lists it.
pub const FEATURE_CLIENT_PRESENCE: &str = "client_presence";

/// `Welcome.features` entry: the daemon accepts the typed answers
/// [`crate::PromptChoice::TypeSomething`] and [`crate::PromptChoice::DenyWithText`] in
/// [`crate::ClientMessage::AnswerPrompt`]. A client offers a typed answer only when
/// the connected daemon lists it.
pub const FEATURE_TYPED_PROMPT_ANSWERS: &str = "typed_prompt_answers";

/// `Welcome.features` entry: the daemon pulls the draft in a session's
/// terminal prompt box into the chat ([`crate::ClientMessage::ChatPullDraft`],
/// answered with [`crate::DaemonMessage::ChatDraft`]) and sends it as it stands
/// ([`crate::ClientMessage::ChatSendDraft`]). A client offers Pull only on a host
/// that lists it.
pub const FEATURE_CHAT_DRAFT: &str = "chat_draft";

/// `Welcome.features` entry: the daemon clears the draft in a session's
/// terminal prompt box ([`crate::ClientMessage::ChatClearDraft`]). A client offers
/// Clear only on a host that lists it.
pub const FEATURE_CHAT_CLEAR_DRAFT: &str = "chat_clear_draft";

/// `Welcome.features` entry: the daemon searches a session's folder for the
/// files a chat composer's `@` mention names ([`crate::ClientMessage::SearchFiles`],
/// answered with [`crate::DaemonMessage::FileMatches`]). A client offers its mention
/// popup only on a host that lists it.
pub const FEATURE_FILE_SEARCH: &str = "file_search";

/// `Welcome.features` entry: the daemon lists the commands and skills a
/// session's agent can invoke, for a chat composer's `/` catalog
/// ([`crate::ClientMessage::ListCatalog`], answered with [`crate::DaemonMessage::Catalog`]).
/// A client offers its `/` catalog only on a host that lists it.
pub const FEATURE_CHAT_CATALOG: &str = "chat_catalog";

/// `Welcome.features` entry: the daemon answers [`crate::ClientMessage::GetToolResult`]
/// with a tool result's whole text from the session's transcript
/// ([`crate::DaemonMessage::ToolResult`]). A client offers to show the rest of a
/// cut tool result only on a host that lists it.
pub const FEATURE_CHAT_TOOL_RESULT: &str = "chat_tool_result";

/// `Welcome.features` entry: the daemon tells a session's chat loaders which
/// model the session's main agent answers with ([`crate::DaemonMessage::ChatModel`]).
pub const FEATURE_CHAT_MODEL: &str = "chat_model";

/// `Welcome.features` entry: the daemon answers a delivered
/// [`crate::ClientMessage::ChatSend`] carrying a `request_id` with
/// [`crate::DaemonMessage::ChatSent`] carrying it. A client waits for that
/// answer only on a host that lists it.
pub const FEATURE_CHAT_SENT: &str = "chat_sent";

/// `Welcome.features` entry: the daemon detects Linear issue identifiers in
/// terminal text: it sends [`crate::DaemonMessage::LinearContext`] at connect and
/// again whenever any of it changes, and answers
/// [`crate::ClientMessage::GetLinearIssues`] with [`crate::DaemonMessage::LinearIssues`].
/// A client detects Linear issues only on a host that lists it.
pub const FEATURE_LINEAR_LINKS: &str = "linear_links";

/// `Welcome.features` entry: the daemon keeps a Linear API key in its secret
/// store and an on/off switch for Linear: it takes
/// [`crate::ClientMessage::SetLinearKey`], [`crate::ClientMessage::SetLinearEnabled`] and
/// [`crate::ClientMessage::TestLinear`], and sends [`crate::DaemonMessage::LinearStatus`] at
/// connect and whenever any of it changes. A client offers its Linear
/// settings page only on a host that lists it.
pub const FEATURE_LINEAR_SETTINGS: &str = "linear_settings";

/// `Welcome.features` entry: the daemon serves the Plan board to a client
/// that sends [`crate::ClientMessage::WatchPlan`]: it sends
/// [`crate::DaemonMessage::PlanBoard`] at subscribe and on each change, and takes
/// [`crate::ClientMessage::GetPlanBacklog`], [`crate::ClientMessage::GetPlanIssue`] and
/// [`crate::ClientMessage::SetRepoLinearTeam`]. A client offers its Plan tab only on
/// a host that lists it.
pub const FEATURE_PLAN_BOARD: &str = "plan_board";

/// `Welcome.features` entry: the daemon resumes a session from one
/// [`crate::ClientMessage::ResumeSession`], choosing by the session's state how. A
/// client talking to a daemon without it sends the older recipe:
/// [`crate::ClientMessage::DuplicateSession`] with `carry_busy_excluded` and
/// `same_checkout` for a parked or stopped session, and
/// [`crate::ClientMessage::ResumeAbandoned`] for an abandoned one.
pub const FEATURE_RESUME_SESSION: &str = "resume_session";

/// `Welcome.features` entry: the daemon launches a repo's or workspace's last
/// spawn config from one [`crate::ClientMessage::LaunchLast`].
pub const FEATURE_LAUNCH_LAST: &str = "launch_last";

/// `Welcome.features` entry: the daemon starts an interactive session in a
/// repo or workspace from one [`crate::ClientMessage::NewSession`].
pub const FEATURE_NEW_SESSION: &str = "new_session";

/// `Welcome.features` entry: the daemon reads [`crate::SpawnRequest::extra_args`],
/// passes them to an interactive agent spawn and saves them in its
/// [`crate::SpawnConfig`]. A daemon without it drops the field unread, so a client
/// sends no extra arguments to it.
pub const FEATURE_SPAWN_EXTRA_ARGS: &str = "spawn_extra_args";

/// `Welcome.features` entry: the daemon answers a [`crate::ClientMessage::LaunchPreset`]
/// whose `job_id` names a job it still holds a snapshot of with that job's latest
/// [`crate::DaemonMessage::PresetLaunchJobUpdated`], to the sender only, and starts no
/// second job, so a client may resend an unanswered launch with its job id.
pub const FEATURE_PRESET_JOB_REPEAT: &str = "preset_job_repeat";

/// `Welcome.features` entry: the daemon answers [`crate::ClientMessage::RemoteUpdate`]:
/// it updates itself to the newest release, or says why it cannot.
pub const FEATURE_REMOTE_UPDATE: &str = "remote_update";

/// What a daemon's `AuthFailed.reason` starts with when the client's `Hello`
/// shares no protocol version with it. Clients of older releases match on
/// it to tell a host that moved past their protocol, so the text never
/// changes.
pub const NO_COMMON_PROTOCOL_REASON: &str = "no compatible protocol version";

/// `Welcome.features` entry: the daemon tells its connected clients to update
/// themselves ([`crate::ClientMessage::UpdateConnectedClients`]).
pub const FEATURE_CLIENT_UPDATE: &str = "client_update";

/// `Welcome.features` entry: the daemon accepts
/// [`crate::ClientMessage::UpdateConnectedClients`] from a paired tailnet device, not
/// only from this PC. Always listed together with [`FEATURE_CLIENT_UPDATE`].
pub const FEATURE_CLIENT_UPDATE_REMOTE: &str = "client_update_remote";

/// The `requested_by` a daemon sends for a request from its own PC.
pub const THIS_PC_REQUESTER: &str = "a connection on this PC";

/// The `requested_by` a daemon sends for a request from an SSH client.
pub const SSH_REQUESTER: &str = "an SSH client";

/// `Hello.client_features` entry: this client updates itself when a host asks
/// it to ([`crate::DaemonMessage::UpdateYourself`]).
pub const CLIENT_FEATURE_UPDATE_YOURSELF: &str = "update_yourself";

/// The most file bytes one [`crate::ClientMessage::UploadFile`] carries, checked by
/// the client before sending and by the daemon.
pub const UPLOAD_MAX_BYTES: usize = 8 * 1024 * 1024;

/// The most bytes of a tool result a [`crate::DaemonMessage::ToolResult`]'s `text`
/// keeps: a longer result is cut at a character boundary and closed with a
/// line saying how much it left out, "… N more lines" or, for text of one
/// line, "… N more characters", with `truncated` set.
pub const TOOL_RESULT_FULL_CAP: usize = 1_048_576;

/// The [`crate::DaemonMessage::DevicePairFailed`] reason a tailnet connection gets
/// right after `Welcome` when its `Hello` carried no valid device token: the
/// connection stays open as a pairing connection. The daemon also answers it
/// to anything such a connection sends but its own pairing steps.
pub const DEVICE_NOT_APPROVED: &str = "device not approved";
