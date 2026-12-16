//! Claude Code's hook vocabulary: its event names and payload fields, mapped
//! onto a [`HookReport`].
//!
//! Any agent whose hooks speak this vocabulary calls [`map`] instead of
//! copying it. Reading is tolerant: an unknown event, an unknown field and a
//! body that is not a JSON object are all ignored rather than refused.

use crate::{HookReport, LiveLine, PendingUpdate};
use protocol::{PendingInput, PendingQuestion, SessionStatus};
use serde_json::Value;

/// Characters of a plan kept before the text is cut short.
const PLAN_MAX_CHARS: usize = 2000;

/// Characters of a serialised tool input kept as a permission summary, and
/// of a failure reason kept in its recent-actions line.
const DETAIL_MAX_CHARS: usize = 200;

/// Characters kept of a question's text and of an `Other` prompt's message.
const MESSAGE_MAX_CHARS: usize = 1000;

/// The message a `permission_prompt` notification carries when the dialog has
/// no detail of its own, a question's and a plan approval's included, so it
/// names no kind at all.
const BARE_PERMISSION_MESSAGE: &str = "Claude needs your permission";

/// Questions kept from one `AskUserQuestion` payload.
const MAX_QUESTIONS: usize = 8;

/// Option labels kept per question.
const MAX_OPTIONS: usize = 8;

/// The opening of a prompt the agent delivers as its own finished background
/// work: a task's notice envelope.
const DELIVERED_TASK_NOTIFICATION_PREFIX: &str = "<task-notification>";

/// The opening of a prompt the agent delivers as a poll event it watched for.
/// The trailing space keeps a prompt starting "<eventual" the owner's own.
const DELIVERED_EVENT_PREFIX: &str = "<event ";

/// The openings of a poll event whose element carries no attributes, which
/// the agent's CLI accepts as well.
const DELIVERED_BARE_EVENT_PREFIXES: [&str; 2] = ["<event>", "<event/>"];

/// The openings of a prompt the agent delivers as another session's message:
/// a subagent's `SendMessage` to its parent, or another session's message over
/// the cross-session channel. The trailing space keeps a prompt starting
/// "<agent-messages" or "<cross-session-messages" the owner's own; both
/// envelopes always carry `from=`.
const DELIVERED_PEER_MESSAGE_PREFIXES: [&str; 2] = ["<agent-message ", "<cross-session-message "];

/// The longest kind a field-declared poll event names.
const MAX_POLL_EVENT_KIND: usize = 64;

/// The work a main agent's turn end reports still running beside its idle
/// turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StopWork {
    /// The background tasks still running, in the payload's order.
    pub tasks: Vec<StopTask>,
    /// The one-shot wakeups still pending, in the payload's order. A
    /// recurring cron is not a wakeup: it does not fire once and stop.
    pub wakeups: Vec<StopWakeup>,
}

/// One background task a `Stop` lists as running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopTask {
    /// The task's own id: a background shell's `backgroundTaskId`, or a
    /// background subagent's `agent_id`. It is what the same task carries
    /// across the stops that list it.
    pub id: String,
    /// What kind of task it is.
    pub kind: StopTaskKind,
    /// The task's description, or empty when the payload carries none.
    pub description: String,
}

/// The kind of work a background task is, as its `type` field names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopTaskKind {
    /// A shell command running in the background, with the command when the
    /// payload carries one.
    Shell {
        /// The command line the task runs, when the payload carries it.
        command: Option<String>,
    },
    /// A background subagent, with its agent type when the payload carries
    /// one.
    Subagent {
        /// The subagent's `agent_type` (`general-purpose`, `Explore`, …),
        /// when the payload carries it.
        agent_type: Option<String>,
    },
    /// Any other kind, named as its `type` field names it, or empty when the
    /// payload names none.
    Other {
        /// The payload's `type`, or empty when it has none.
        kind: String,
    },
}

/// A one-shot wakeup the agent scheduled; an element of the payload's
/// `session_crons`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopWakeup {
    /// The cron's own id.
    pub id: String,
    /// The cron schedule as the payload gives it: five fields, of which the
    /// fire minute and hour are pinned (`"21 12 * * *"`). The fire time
    /// itself is not on the wire and is computed where the wakeup is used.
    pub schedule: String,
}

/// The payload fields a mapped event carries beside its status and pending
/// input.
#[derive(Debug, Clone, PartialEq)]
pub struct HookDetails {
    /// The event's `hook_event_name`, or empty when it names none.
    pub event: String,
    /// Claude's conversation id for the session.
    pub session_id: Option<String>,
    /// A `SessionStart`'s source: `startup`, `resume`, `clear`, `fork` or
    /// `compact`. `/branch` starts its new conversation with `fork`.
    pub source: Option<String>,
    /// The assistant message a `Stop` ended the turn with.
    pub last_assistant_message: Option<String>,
    /// The CLI's own permission mode at the time of the event.
    pub permission_mode: Option<String>,
    /// The payload's `tool_name`: the tool a `PreToolUse`, `PermissionRequest`,
    /// `PostToolUse` or `PostToolUseFailure` is about.
    pub tool_name: Option<String>,
    /// Why a `StopFailure` failed: the payload's `reason`, else its `message`.
    pub failure_detail: Option<String>,
    /// The payload's `reason`: why a `SessionEnd` ended (`clear` for a
    /// `/clear` and `resume` for a `/resume` or `/branch`, both of which keep
    /// the agent running).
    pub reason: Option<String>,
    /// Whether a subagent's tool call fired the event: its input carries a
    /// non-empty `agent_id`. (`agent_type` alone also marks a main agent run
    /// with `--agent`, so it is not the marker.)
    pub subagent: bool,
    /// The payload's non-empty `agent_id`: the subagent that fired the event.
    pub agent_id: Option<String>,
    /// The payload's `prompt_id`: the prompt whose turn fired the event.
    pub prompt_id: Option<String>,
    /// The work the payload reports running beside an idle turn: its
    /// `background_tasks` elements with `"status": "running"`, and its
    /// `session_crons` elements with `"recurring": false` (pending one-shot
    /// wakeups). Missing keys, non-arrays and malformed elements count as
    /// none.
    pub background_work: StopWork,
    /// Whether the payload reports background work at all, by the flag's own
    /// rule: any `background_tasks` element with `"status": "running"`, or
    /// any `session_crons` element with `"recurring": false`, whatever other
    /// fields it carries. [`Self::background_work`] keeps only the elements
    /// it can describe, so the two disagree on a malformed one.
    pub reports_background: bool,
}

/// Read the extra fields out of one hook payload.
///
/// Tolerant like [`map`]: every field is optional, and one of the wrong JSON
/// type reads as absent. Never panics.
#[must_use]
pub fn details(body: &Value) -> HookDetails {
    let text = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_owned);
    HookDetails {
        event: text("hook_event_name").unwrap_or_default(),
        session_id: text("session_id"),
        source: text("source"),
        last_assistant_message: text("last_assistant_message"),
        permission_mode: text("permission_mode"),
        tool_name: text("tool_name"),
        failure_detail: text("reason")
            .filter(|reason| !reason.is_empty())
            .or_else(|| text("message")),
        reason: text("reason"),
        subagent: text("agent_id").is_some_and(|id| !id.is_empty()),
        agent_id: text("agent_id").filter(|id| !id.is_empty()),
        prompt_id: text("prompt_id"),
        background_work: background_work(body),
        reports_background: reports_background_work(body),
    }
}

/// Whether `body` reports background work at all: any `background_tasks`
/// element with `"status": "running"`, or any `session_crons` element with
/// `"recurring": false`, whatever other fields it carries. This is the rule
/// the flag has always used, so an element [`background_work`] drops as one
/// it cannot describe still counts here.
fn reports_background_work(body: &Value) -> bool {
    let array = |key: &str| body.get(key).and_then(Value::as_array);
    let running_task = array("background_tasks").is_some_and(|tasks| {
        tasks
            .iter()
            .any(|task| task.get("status").and_then(Value::as_str) == Some("running"))
    });
    let one_shot_cron = array("session_crons").is_some_and(|crons| {
        crons
            .iter()
            .any(|cron| cron.get("recurring").and_then(Value::as_bool) == Some(false))
    });
    running_task || one_shot_cron
}

/// The work `body` lists beside an idle turn: its running background tasks
/// and its pending one-shot cron wakeups, each kept only when it carries
/// what the record needs (a task's id, a wakeup's id and schedule). A
/// recurring cron alone is not work, since it keeps firing rather than
/// ending.
fn background_work(body: &Value) -> StopWork {
    let array = |key: &str| body.get(key).and_then(Value::as_array);
    let tasks = array("background_tasks")
        .map(|tasks| tasks.iter().filter_map(stop_task).collect())
        .unwrap_or_default();
    let wakeups = array("session_crons")
        .map(|crons| crons.iter().filter_map(stop_wakeup).collect())
        .unwrap_or_default();
    StopWork { tasks, wakeups }
}

/// One `background_tasks` element, when it is a running task carrying an id.
fn stop_task(task: &Value) -> Option<StopTask> {
    if task.get("status").and_then(Value::as_str) != Some("running") {
        return None;
    }
    let field = |key: &str| task.get(key).and_then(Value::as_str).map(str::to_owned);
    let kind = match field("type").as_deref() {
        Some("shell") => StopTaskKind::Shell {
            command: field("command"),
        },
        Some("subagent") => StopTaskKind::Subagent {
            agent_type: field("agent_type"),
        },
        other => StopTaskKind::Other {
            kind: other.unwrap_or_default().to_owned(),
        },
    };
    Some(StopTask {
        id: field("id")?,
        kind,
        description: field("description").unwrap_or_default(),
    })
}

/// One `session_crons` element, when it is a one-shot carrying an id and a
/// schedule.
fn stop_wakeup(cron: &Value) -> Option<StopWakeup> {
    if cron.get("recurring").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let field = |key: &str| cron.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(StopWakeup {
        id: field("id")?,
        schedule: field("schedule")?,
    })
}

/// Map one hook payload onto what it says about its session.
///
/// Tolerant by design: an unknown event, a body that is not a JSON object and
/// a body with no `hook_event_name` all answer `None`, and unknown fields are
/// ignored. Never panics. The report names no permission mismatch: only the
/// agent knows the mode its spawn asked for.
#[must_use]
pub fn map(body: &Value) -> Option<HookReport> {
    let signal = map_signal(body)?;
    Some(report(signal, &details(body), delivers_result(body)))
}

/// Whether the payload delivers the agent's own background result or another
/// session's message as a prompt: a `UserPromptSubmit` naming a non-empty
/// string `source`, which a prompt the owner types does not carry, or one
/// whose `prompt` is a delivered envelope (see [`delivered_envelope`]), which
/// the agent's CLI sends in its place on a payload with no `source` at all.
fn delivers_result(body: &Value) -> bool {
    if body.get("hook_event_name").and_then(Value::as_str) != Some("UserPromptSubmit") {
        return false;
    }
    let named_source = body
        .get("source")
        .and_then(Value::as_str)
        .is_some_and(|source| !source.is_empty());
    named_source
        || body
            .get("prompt")
            .and_then(Value::as_str)
            .is_some_and(delivered_envelope)
}

/// Whether a prompt's text is an envelope the agent delivers rather than
/// input the owner typed: a finished task's notice, a poll event's element
/// (with or without attributes), a field-declared poll event, or another
/// session's message, after any leading whitespace.
fn delivered_envelope(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    prompt.starts_with(DELIVERED_TASK_NOTIFICATION_PREFIX)
        || prompt.starts_with(DELIVERED_EVENT_PREFIX)
        || DELIVERED_BARE_EVENT_PREFIXES
            .iter()
            .any(|prefix| prompt.starts_with(prefix))
        || DELIVERED_PEER_MESSAGE_PREFIXES
            .iter()
            .any(|prefix| prompt.starts_with(prefix))
        || field_declared_poll_event(prompt)
}

/// Whether `prompt` is a poll event whose kind the host declared with
/// fields, which the CLI hands the hook as its kind, its time and its fields
/// on lines of their own: the first line a kind (a lowercase letter, then up
/// to 63 lowercase letters, digits or hyphens), the second an RFC 3339 time.
fn field_declared_poll_event(prompt: &str) -> bool {
    let mut lines = prompt.lines();
    let (Some(kind), Some(at)) = (lines.next(), lines.next()) else {
        return false;
    };
    poll_event_kind(kind) && chrono::DateTime::parse_from_rfc3339(at).is_ok()
}

/// Whether `kind` matches `^[a-z][a-z0-9-]{0,63}$`.
fn poll_event_kind(kind: &str) -> bool {
    let mut chars = kind.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && kind.len() <= MAX_POLL_EVENT_KIND
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The live line a `MessageDisplay` payload carries: its `delta` as the
/// text, its `index`, its `message_id` as the message key and its
/// `prompt_id` as the prompt key.
///
/// Any other event answers `None`, as does a `MessageDisplay` without a
/// string `delta` or a whole-number `index`, since such a line has no text or
/// no place. An empty or missing id is no key. [`map`] answers `None` for
/// this event, so it never changes or orders the session's status. Never
/// panics.
#[must_use]
pub fn live_line(body: &Value) -> Option<LiveLine> {
    if body.get("hook_event_name")?.as_str()? != "MessageDisplay" {
        return None;
    }
    let key = |name: &str| {
        body.get(name)
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    Some(LiveLine {
        text: body.get("delta")?.as_str()?.to_owned(),
        index: body.get("index")?.as_u64()?,
        message_key: key("message_id"),
        prompt_key: key("prompt_id"),
    })
}

/// The report of an event whose status and pending input are `signal`, with
/// the rest read from its `details`.
fn report(signal: Signal, details: &HookDetails, delivered: bool) -> HookReport {
    let event = details.event.as_str();
    let failure = (event == "StopFailure").then(|| {
        match details
            .failure_detail
            .as_deref()
            .filter(|detail| !detail.is_empty())
        {
            Some(detail) => format!("stop failed: {}", truncate(detail, DETAIL_MAX_CHARS)),
            None => "stop failed".to_owned(),
        }
    });
    // Only the main agent's turn end reports the work beside it: a
    // subagent's snapshot is taken before its own task record updates. The
    // flag keeps the raw rule over the payload, so an element the lists drop
    // still reports background work.
    let is_stop = event == "Stop" && !details.subagent;
    let background = is_stop.then_some(details.reports_background);
    let stop_work = is_stop.then(|| details.background_work.clone());
    let begun = turn_prompt(details, delivered);
    let turn_conversation = begun.as_ref().and_then(|_| details.session_id.clone());
    HookReport {
        weak_idle: event == "Notification" && signal.status == Some(SessionStatus::Idle),
        delivered,
        status: signal.status,
        pending: signal.pending,
        conversation_id: details
            .session_id
            .clone()
            .filter(|_| event == "SessionStart"),
        last_message: details
            .last_assistant_message
            .clone()
            .filter(|_| event == "Stop"),
        failure,
        // The name is capped as the stored prompt's is, so a long tool can
        // still match its own `PostToolUse`; an empty one names no tool.
        finished_tool: details
            .tool_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .filter(|_| matches!(event, "PostToolUse" | "PostToolUseFailure"))
            .map(|name| truncate(name, DETAIL_MAX_CHARS)),
        permission_mismatch: None,
        agent_ended: event == "SessionEnd"
            && !matches!(details.reason.as_deref(), Some("clear" | "resume")),
        agent_started: event == "SessionStart",
        // A `SubagentStop` is a subagent's event even when its payload names
        // no agent.
        subagent: details.subagent || event == "SubagentStop",
        agent_id: details.agent_id.clone(),
        subagent_stopped: event == "SubagentStop",
        background,
        stop_work,
        turn_prompt: begun,
        turn_conversation,
        conversation_kept: keeps_conversation(details),
        background_copy: None,
    }
}

/// The prompt an owner-typed `UserPromptSubmit` begins: its non-empty prompt
/// id. A delivered result's submit carries the prompt id of the turn it
/// wakes, so it begins none, nor does any other event.
fn turn_prompt(details: &HookDetails, delivered: bool) -> Option<String> {
    if details.event != "UserPromptSubmit" || delivered {
        return None;
    }
    details.prompt_id.clone().filter(|id| !id.is_empty())
}

/// Whether the event is a `SessionStart` that goes on in the same
/// conversation: a compaction's, whose prompt ids survive it.
fn keeps_conversation(details: &HookDetails) -> bool {
    details.event == "SessionStart" && details.source.as_deref() == Some("compact")
}

/// What one hook event says about its session's status and pending input.
struct Signal {
    status: Option<SessionStatus>,
    pending: PendingUpdate,
}

/// The status and pending-input change one hook payload implies.
fn map_signal(body: &Value) -> Option<Signal> {
    let event = body.get("hook_event_name")?.as_str()?;
    match event {
        "SessionStart" => Some(Signal {
            status: session_start_status(body),
            pending: PendingUpdate::Clear,
        }),
        // A subagent's end says nothing about main's status, and as a
        // subagent's event it spares a waiting prompt unless that prompt is
        // the one it raised (the daemon's rule).
        "SessionEnd" | "SubagentStop" => Some(signal(None, PendingUpdate::Clear)),
        "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" => {
            Some(signal(Some(SessionStatus::Working), PendingUpdate::Clear))
        }
        "PreToolUse" => Some(pre_tool_use(body)),
        "PermissionRequest" => permission_request(body),
        "Notification" => notification(body),
        "Elicitation" => Some(signal(
            Some(SessionStatus::AwaitingInput),
            PendingUpdate::Set(PendingInput::Other {
                message: elicitation_message(body),
            }),
        )),
        "Stop" | "StopFailure" => Some(signal(Some(SessionStatus::Idle), PendingUpdate::Clear)),
        _ => None,
    }
}

/// A signal with `status` and `pending`, for the rows that need no field of
/// their own.
fn signal(status: Option<SessionStatus>, pending: PendingUpdate) -> Signal {
    Signal { status, pending }
}

/// `SessionStart` says nothing about the status unless the session starts
/// fresh, so its `Idle` cannot demote a resumed session's prompt.
fn session_start_status(body: &Value) -> Option<SessionStatus> {
    match body.get("source").and_then(Value::as_str) {
        Some("startup") => Some(SessionStatus::Idle),
        _ => None,
    }
}

/// A tool about to run: the two prompt tools say what is being asked, any
/// other tool means the turn is working.
fn pre_tool_use(body: &Value) -> Signal {
    let name = tool_name(body).unwrap_or_default();
    let input = body.get("tool_input");
    match name {
        "AskUserQuestion" => signal(
            Some(SessionStatus::AwaitingInput),
            PendingUpdate::Set(PendingInput::Question {
                questions: questions(input),
            }),
        ),
        "ExitPlanMode" => signal(
            Some(SessionStatus::AwaitingInput),
            PendingUpdate::Set(PendingInput::PlanApproval { plan: plan(input) }),
        ),
        _ => signal(Some(SessionStatus::Working), PendingUpdate::Clear),
    }
}

/// A permission prompt, mapped by `tool_name`: it fires for the two prompt
/// tools as well, and a plain `Permission` would overwrite the richer
/// pending input their `PreToolUse` set 90-300 ms earlier.
///
/// A prompt with no tool name is malformed and says nothing: a nameless
/// `Permission` would describe nothing about what is up.
fn permission_request(body: &Value) -> Option<Signal> {
    let name = body.get("tool_name").and_then(Value::as_str)?;
    let input = body.get("tool_input");
    let pending = match name {
        "AskUserQuestion" => PendingInput::Question {
            questions: questions(input),
        },
        "ExitPlanMode" => PendingInput::PlanApproval { plan: plan(input) },
        _ => PendingInput::Permission {
            tool_name: truncate(name, DETAIL_MAX_CHARS),
            summary: permission_summary(input),
        },
    };
    Some(signal(
        Some(SessionStatus::AwaitingInput),
        PendingUpdate::Set(pending),
    ))
}

/// A notification is the backstop for a prompt `PermissionRequest` misses.
/// Its message counts only when nothing richer is already pending, and a
/// `permission_prompt`'s message names no kind at all.
fn notification(body: &Value) -> Option<Signal> {
    let kind = body.get("notification_type").and_then(Value::as_str)?;
    if kind == "idle_prompt" {
        return Some(signal(Some(SessionStatus::Idle), PendingUpdate::Clear));
    }
    if kind == "permission_prompt" {
        // Claude fires this about 6 s after every dialog draws, deferred by
        // keystrokes, a question's and a plan's too, so the bare wording names a permission the prompt may
        // never have asked for; one that names its tool still says something.
        // Both clients draw their own neutral line for an empty message.
        let named = body
            .get("message")
            .and_then(Value::as_str)
            .filter(|message| {
                let message = message.trim();
                !message.is_empty() && message != BARE_PERMISSION_MESSAGE
            });
        let message =
            named.map_or_else(String::new, |message| truncate(message, MESSAGE_MAX_CHARS));
        return Some(signal(
            Some(SessionStatus::AwaitingInput),
            PendingUpdate::KeepOr(PendingInput::Other { message }),
        ));
    }
    if kind.starts_with("elicitation_") {
        // An elicitation's `message` is not guaranteed, so it falls back to
        // what the prompt is.
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("An MCP server asks for input");
        return Some(signal(
            Some(SessionStatus::AwaitingInput),
            PendingUpdate::KeepOr(PendingInput::Other {
                message: truncate(message, MESSAGE_MAX_CHARS),
            }),
        ));
    }
    None
}

/// The tool a payload names, when it names one.
fn tool_name(body: &Value) -> Option<&str> {
    body.get("tool_name").and_then(Value::as_str)
}

/// The tool a pending prompt belongs to, which is the one whose `PostToolUse`
/// ends it: `Question` is Claude's `AskUserQuestion` and `PlanApproval` its
/// `ExitPlanMode`, a `Permission` belongs to the tool it names, and any other
/// kind to no tool at all.
#[must_use]
pub fn pending_tool(pending: &PendingInput) -> Option<&str> {
    match pending {
        PendingInput::Question { .. } => Some("AskUserQuestion"),
        PendingInput::PlanApproval { .. } => Some("ExitPlanMode"),
        PendingInput::Permission { tool_name, .. } => Some(tool_name),
        PendingInput::Other { .. } | PendingInput::Unknown => None,
    }
}

/// The questions an `AskUserQuestion` payload carries; empty when it carries
/// none.
fn questions(input: Option<&Value>) -> Vec<PendingQuestion> {
    input
        .and_then(|input| input.get("questions"))
        .and_then(Value::as_array)
        .map(|items| items.iter().take(MAX_QUESTIONS).map(question).collect())
        .unwrap_or_default()
}

/// One question, with what the prompt left out filled in.
fn question(item: &Value) -> PendingQuestion {
    // Each labelled option with its description, an empty one where it has
    // none, so the two lists stay in step.
    let (options, option_descriptions) = item
        .get("options")
        .and_then(Value::as_array)
        .map(|options| {
            options
                .iter()
                .filter_map(|option| {
                    let label = option.get("label").and_then(Value::as_str)?;
                    let description = option
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Some((
                        truncate(label, DETAIL_MAX_CHARS),
                        truncate(description, MESSAGE_MAX_CHARS),
                    ))
                })
                .take(MAX_OPTIONS)
                .unzip()
        })
        .unwrap_or_default();
    // A preview is drawn beside its option instead of answering the question
    // from a toast, so the question is marked as one a toast cannot answer.
    let preview = item
        .get("options")
        .and_then(Value::as_array)
        .is_some_and(|options| {
            options.iter().any(|option| {
                option
                    .get("preview")
                    .and_then(Value::as_str)
                    .is_some_and(|preview| !preview.is_empty())
            })
        });
    PendingQuestion {
        question: truncate(&text(item, "question"), MESSAGE_MAX_CHARS),
        header: truncate(&text(item, "header"), DETAIL_MAX_CHARS),
        options,
        option_descriptions,
        multi_select: item
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        preview,
    }
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The plan an `ExitPlanMode` call carries, when it carries one.
fn plan(input: Option<&Value>) -> Option<String> {
    let raw = input?.get("plan")?.as_str()?;
    Some(truncate(raw, PLAN_MAX_CHARS))
}

/// What a permission prompt asks for: the command, the file, or the
/// serialised input when it has neither. Every form is capped, so a command
/// thousands of characters long does not ride every snapshot.
fn permission_summary(input: Option<&Value>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    if let Some(command) = input.get("command").and_then(Value::as_str) {
        return truncate(command, DETAIL_MAX_CHARS);
    }
    if let Some(path) = input.get("file_path").and_then(Value::as_str) {
        return truncate(path, DETAIL_MAX_CHARS);
    }
    json_prefix(input, DETAIL_MAX_CHARS)
}

/// `value` serialised as JSON and cut like [`truncate`] to `max` characters,
/// without serialising more of it than the cut keeps.
fn json_prefix(value: &Value, max: usize) -> String {
    let mut buf = CappedBuf {
        bytes: Vec::new(),
        limit: max * 4 + 4,
    };
    // The error is the stop signal once the buffer is full, not a failure.
    let _ = serde_json::to_writer(&mut buf, value);
    let text = match std::str::from_utf8(&buf.bytes) {
        Ok(text) => text,
        // The cut lands inside a multi-byte char only at the very end, and
        // every byte before it is exactly the prefix that had been written.
        Err(err) => std::str::from_utf8(&buf.bytes[..err.valid_up_to()]).unwrap_or(""),
    };
    truncate(text, max)
}

/// A byte sink that keeps at most `limit` bytes and then refuses the write,
/// which is how [`serde_json::to_writer`] is stopped early.
struct CappedBuf {
    bytes: Vec<u8>,
    limit: usize,
}

impl std::io::Write for CappedBuf {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let room = self.limit.saturating_sub(self.bytes.len());
        if room == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        let taken = data.len().min(room);
        self.bytes.extend_from_slice(&data[..taken]);
        if taken < data.len() {
            // Full: refusing the rest is how the serializer is told to stop.
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An MCP elicitation's message, named by its server.
fn elicitation_message(body: &Value) -> String {
    let server = body
        .get("mcp_server_name")
        .and_then(Value::as_str)
        .unwrap_or("An MCP server");
    let message = match body.get("message").and_then(Value::as_str) {
        Some(message) => format!("{server}: {message}"),
        None => format!("{server} asks for input"),
    };
    truncate(&message, MESSAGE_MAX_CHARS)
}

/// `text` cut to at most `max` characters, the trailing `…` counted inside
/// them when it was longer — the same convention as the transcript title's
/// cut in agent-claude's `transcripts` module.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `body` as [`map`] reports it.
    fn map_event(body: &Value) -> Option<HookReport> {
        map(body)
    }

    /// A `MessageDisplay` payload carrying `delta` at `index`.
    fn message_display(delta: &str, index: u64) -> Value {
        json!({
            "hook_event_name": "MessageDisplay",
            "prompt_id": "p1",
            "message_id": "m1",
            "index": index,
            "final": false,
            "delta": delta,
        })
    }

    #[test]
    fn message_display_maps_to_a_live_line() {
        assert_eq!(
            live_line(&message_display("Red\n", 0)),
            Some(LiveLine {
                text: "Red\n".to_owned(),
                index: 0,
                message_key: Some("m1".to_owned()),
                prompt_key: Some("p1".to_owned()),
            })
        );
    }

    #[test]
    fn message_display_lines_out_of_order_keep_their_index() {
        let lines: Vec<(u64, String)> = [("Blue\n", 2), ("Red\n", 0), ("Yellow\n", 1)]
            .into_iter()
            .map(|(delta, index)| {
                let line = live_line(&message_display(delta, index)).expect("a live line");
                (line.index, line.text)
            })
            .collect();
        assert_eq!(
            lines,
            [
                (2, "Blue\n".to_owned()),
                (0, "Red\n".to_owned()),
                (1, "Yellow\n".to_owned()),
            ]
        );
    }

    #[test]
    fn message_display_without_ids_has_no_keys() {
        let body = json!({
            "hook_event_name": "MessageDisplay",
            "message_id": "",
            "index": 3,
            "delta": "text",
        });
        let line = live_line(&body).expect("a live line");
        assert_eq!((line.message_key, line.prompt_key), (None, None));
    }

    #[test]
    fn message_display_without_text_or_index_is_no_line() {
        for body in [
            json!({"hook_event_name": "MessageDisplay", "index": 0}),
            json!({"hook_event_name": "MessageDisplay", "index": 0, "delta": 5}),
            json!({"hook_event_name": "MessageDisplay", "delta": "text"}),
            json!({"hook_event_name": "MessageDisplay", "index": -1, "delta": "text"}),
            json!({"hook_event_name": "MessageDisplay", "index": "0", "delta": "text"}),
        ] {
            assert_eq!(live_line(&body), None, "{body}");
        }
    }

    #[test]
    fn only_message_display_carries_a_live_line() {
        for body in [
            json!({"hook_event_name": "Stop", "index": 0, "delta": "text"}),
            json!({"index": 0, "delta": "text"}),
            json!("not an object"),
        ] {
            assert_eq!(live_line(&body), None, "{body}");
        }
    }

    #[test]
    fn message_display_reports_no_status() {
        assert_eq!(map(&message_display("Red\n", 0)), None);
    }

    #[test]
    fn only_a_compact_session_start_keeps_the_conversation() {
        for (source, kept) in [
            ("startup", false),
            ("resume", false),
            ("clear", false),
            ("fork", false),
            ("compact", true),
        ] {
            let body = json!({"hook_event_name": "SessionStart", "source": source});
            assert_eq!(signal(&body).conversation_kept, kept, "{source}");
        }
        let end = json!({"hook_event_name": "SessionEnd", "reason": "other"});
        assert!(
            !signal(&end).conversation_kept,
            "an agent end keeps nothing"
        );
    }

    #[test]
    fn a_user_prompt_submit_tags_its_turn_with_its_conversation() {
        let submit = |prompt: &str| {
            json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "conv-a",
                "prompt_id": "p1",
                "prompt": prompt,
            })
        };
        assert_eq!(
            signal(&submit("go")).turn_conversation.as_deref(),
            Some("conv-a")
        );
        let delivered = submit("<task-notification>done</task-notification>");
        assert_eq!(
            signal(&delivered).turn_conversation,
            None,
            "a delivered submit begins no turn"
        );
        let stop = json!({"hook_event_name": "Stop", "session_id": "conv-a"});
        assert_eq!(signal(&stop).turn_conversation, None);
    }

    #[test]
    fn a_user_prompt_submit_names_its_turn_prompt() {
        let captured: Value = serde_json::from_str(include_str!(
            "../../claude/tests/fixtures/hooks/user_prompt_submit.json"
        ))
        .expect("the fixture is JSON");
        assert_eq!(
            signal(&captured).turn_prompt.as_deref(),
            Some("a98f1a1b-8568-4cd5-bf85-3f138376001d"),
            "an owner-typed submit begins its prompt's turn"
        );
        let submit = |prompt_id: &str, prompt: &str| json!({"hook_event_name": "UserPromptSubmit", "prompt_id": prompt_id, "prompt": prompt});
        assert_eq!(
            signal(&submit("", "hello")).turn_prompt,
            None,
            "an empty id begins no turn"
        );
        let delivered = submit("p1", "<task-notification>done</task-notification>");
        assert!(
            signal(&delivered).delivered,
            "the envelope is a delivered result"
        );
        assert_eq!(
            signal(&delivered).turn_prompt,
            None,
            "a delivered submit begins no turn"
        );
        let sourced = json!({"hook_event_name": "UserPromptSubmit", "prompt_id": "p1", "source": "task", "prompt": "x"});
        assert_eq!(
            signal(&sourced).turn_prompt,
            None,
            "a sourced submit begins no turn"
        );
        for event in ["Stop", "PostToolUse", "SessionStart"] {
            let other = json!({"hook_event_name": event, "prompt_id": "p1"});
            assert_eq!(signal(&other).turn_prompt, None, "{event} begins no turn");
        }
    }

    /// The report `body` maps to.
    fn signal(body: &Value) -> HookReport {
        map_event(body).expect("the payload maps to a signal")
    }

    /// The status `body` implies.
    fn status_of(body: &Value) -> Option<SessionStatus> {
        signal(body).status
    }

    /// How `body` changes the pending input.
    fn pending_of(body: &Value) -> PendingUpdate {
        signal(body).pending
    }

    /// A permission prompt's summary.
    fn summary_of(body: &Value) -> String {
        match signal(body).pending {
            PendingUpdate::Set(PendingInput::Permission { summary, .. }) => summary,
            other => format!("not a permission prompt: {other:?}"),
        }
    }

    /// The questions a question prompt carries, when the payload maps to one.
    fn questions_of(body: &Value) -> Option<Vec<PendingQuestion>> {
        match pending_of(body) {
            PendingUpdate::Set(PendingInput::Question { questions }) => Some(questions),
            _ => None,
        }
    }

    /// The message of an `Other` prompt, when the payload maps to one.
    fn other_message_of(body: &Value) -> Option<String> {
        match pending_of(body) {
            PendingUpdate::Set(PendingInput::Other { message }) => Some(message),
            _ => None,
        }
    }

    /// The tool name and summary of a permission prompt, when the payload
    /// maps to one.
    fn permission_of(body: &Value) -> Option<(String, String)> {
        match pending_of(body) {
            PendingUpdate::Set(PendingInput::Permission { tool_name, summary }) => {
                Some((tool_name, summary))
            }
            _ => None,
        }
    }

    #[test]
    fn map_reports_the_flags_hook_status_used_to_read_from_event_names() {
        let mapped = |body: Value| map(&body).expect("the payload is mapped");
        let started = mapped(json!({"hook_event_name": "SessionStart", "source": "startup"}));
        assert!(started.agent_started, "a start starts the agent's run");
        assert!(!started.agent_ended);
        let logout = mapped(json!({"hook_event_name": "SessionEnd", "reason": "logout"}));
        assert!(logout.agent_ended, "a logout ends the agent");
        assert!(!logout.agent_started);
        let clear = mapped(json!({"hook_event_name": "SessionEnd", "reason": "clear"}));
        assert!(!clear.agent_ended, "a /clear ends only the conversation");
        let resume = mapped(json!({"hook_event_name": "SessionEnd", "reason": "resume"}));
        assert!(
            !resume.agent_ended,
            "a /resume ends only the conversation the agent left"
        );
        let idle =
            mapped(json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"}));
        assert!(idle.weak_idle, "an idle prompt is a weak idle");
        let asking = mapped(
            json!({"hook_event_name": "Notification", "notification_type": "permission_prompt"}),
        );
        assert!(!asking.weak_idle, "a prompt notification is no idle at all");
        let stop = mapped(json!({
            "hook_event_name": "Stop",
            "background_tasks": [{"id": "b1", "type": "shell", "status": "running"}],
        }));
        assert_eq!(
            stop.background,
            Some(true),
            "the main agent's stop reports its work"
        );
        assert!(!stop.subagent);
        let prompt = mapped(json!({"hook_event_name": "UserPromptSubmit"}));
        assert_eq!(
            prompt.background, None,
            "only a stop reports background work"
        );
        let subagent = mapped(json!({"hook_event_name": "PostToolUse", "agent_id": "a1"}));
        assert!(subagent.subagent, "an agent id marks a subagent's event");
        let subagent_stop = mapped(json!({
            "hook_event_name": "Stop",
            "agent_id": "a1",
            "background_tasks": [{"id": "a1", "type": "subagent", "status": "running"}],
        }));
        assert_eq!(
            subagent_stop.background, None,
            "a subagent's stop says nothing about it"
        );
    }

    /// The `SubagentStop` Claude Code 2.1.330 fired when an async subagent
    /// ended, as captured: it names the agent that stopped.
    #[test]
    fn a_subagent_stop_reports_the_agent_that_stopped() {
        let body = json!({
            "session_id": "ad08a9e8-43b6-4d9a-a7fe-a8352a76fe8e",
            "transcript_path": concat!(
                "X:\\dev\\rustling-tulip.wt\\rt-549-cap\\.tmp\\rt549\\home330\\projects\\",
                "X--dev-rustling-tulip-wt-rt-549-cap--tmp-rt549-proj330\\",
                "ad08a9e8-43b6-4d9a-a7fe-a8352a76fe8e.jsonl",
            ),
            "cwd": "X:\\dev\\rustling-tulip.wt\\rt-549-cap\\.tmp\\rt549\\proj330",
            "prompt_id": "14cc5ae3-e69d-415a-abee-cf6a740609e4",
            "permission_mode": "default",
            "agent_id": "a8d62a562343558c3",
            "agent_type": "general-purpose",
            "effort": {"level": "medium"},
            "hook_event_name": "SubagentStop",
            "stop_hook_active": false,
            "agent_transcript_path": concat!(
                "X:\\dev\\rustling-tulip.wt\\rt-549-cap\\.tmp\\rt549\\home330\\projects\\",
                "X--dev-rustling-tulip-wt-rt-549-cap--tmp-rt549-proj330\\",
                "ad08a9e8-43b6-4d9a-a7fe-a8352a76fe8e\\subagents\\agent-a8d62a562343558c3.jsonl",
            ),
            "last_assistant_message": "sub done",
            "background_tasks": [{
                "id": "a8d62a562343558c3",
                "type": "subagent",
                "status": "running",
                "description": "Make a folder",
                "agent_type": "general-purpose",
            }],
            "session_crons": [],
        });
        let stop = signal(&body);
        assert!(
            stop.subagent_stopped,
            "a SubagentStop reports a subagent's end"
        );
        assert_eq!(stop.agent_id.as_deref(), Some("a8d62a562343558c3"));
        assert!(stop.subagent, "a SubagentStop is a subagent's event");
        assert_eq!(
            stop.status, None,
            "a subagent's end says nothing of main's status"
        );
        assert_eq!(stop.background, None, "a subagent's end reports no work");
        assert_eq!(
            stop.last_message, None,
            "a subagent's message is not main's"
        );

        let unnamed = signal(&json!({"hook_event_name": "SubagentStop"}));
        assert!(unnamed.subagent_stopped);
        assert!(
            unnamed.subagent,
            "an unnamed SubagentStop is still a subagent's"
        );
        assert_eq!(unnamed.agent_id, None);

        let main = signal(&json!({"hook_event_name": "Stop"}));
        assert!(!main.subagent_stopped, "main's Stop ends no subagent");
        assert_eq!(main.agent_id, None);
    }

    #[test]
    fn a_prompt_with_a_source_is_delivered() {
        let delivered = |body: Value| signal(&body).delivered;
        assert!(
            delivered(json!({"hook_event_name": "UserPromptSubmit", "source": "poll_event"})),
            "a sourced prompt delivers the agent's own result"
        );
        assert!(
            !delivered(json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on"})),
            "a typed prompt delivers nothing"
        );
        assert!(
            !delivered(json!({"hook_event_name": "UserPromptSubmit", "source": ""})),
            "an empty source is no delivery"
        );
        assert!(
            !delivered(json!({"hook_event_name": "UserPromptSubmit", "source": 5})),
            "a source that is not a string is no delivery"
        );
        assert!(
            !delivered(json!({"hook_event_name": "SessionStart", "source": "startup"})),
            "another event's source delivers nothing"
        );
    }

    #[test]
    fn session_start_is_idle_only_on_a_startup() {
        let startup = json!({"hook_event_name": "SessionStart", "source": "startup"});
        assert_eq!(status_of(&startup), Some(SessionStatus::Idle));
        assert_eq!(pending_of(&startup), PendingUpdate::Clear);
        for source in ["resume", "clear", "compact", "fork"] {
            assert_eq!(
                status_of(&json!({"hook_event_name": "SessionStart", "source": source})),
                None,
                "a {source} leaves the status alone"
            );
        }
        assert_eq!(status_of(&json!({"hook_event_name": "SessionStart"})), None);
    }

    #[test]
    fn a_new_prompt_or_a_finished_tool_means_working() {
        for event in ["UserPromptSubmit", "PostToolUse", "PostToolUseFailure"] {
            assert_eq!(
                status_of(&json!({"hook_event_name": event, "prompt": "say hi"})),
                Some(SessionStatus::Working),
                "{event}"
            );
            assert_eq!(
                pending_of(&json!({"hook_event_name": event})),
                PendingUpdate::Clear
            );
        }
        assert_eq!(
            status_of(&json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "Bash",
                "tool_input": {"command": "ls"},
            })),
            Some(SessionStatus::Working)
        );
    }

    #[test]
    fn a_question_tool_carries_its_questions() {
        let body = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [
                {
                    "question": "Do you prefer tea or coffee?",
                    "header": "Drink",
                    "options": [
                        {"label": "Tea", "description": "You prefer tea."},
                        {"label": "Coffee", "description": "You prefer coffee."}
                    ],
                    "multiSelect": true
                },
                {"question": "Which editor?", "options": [{"label": "vim"}]}
            ]},
        });
        assert_eq!(status_of(&body), Some(SessionStatus::AwaitingInput));
        assert_eq!(
            pending_of(&body),
            PendingUpdate::Set(PendingInput::Question {
                questions: vec![
                    PendingQuestion {
                        question: "Do you prefer tea or coffee?".to_owned(),
                        header: "Drink".to_owned(),
                        options: vec!["Tea".to_owned(), "Coffee".to_owned()],
                        option_descriptions: vec![
                            "You prefer tea.".to_owned(),
                            "You prefer coffee.".to_owned()
                        ],
                        multi_select: true,
                        preview: false,
                    },
                    PendingQuestion {
                        question: "Which editor?".to_owned(),
                        header: String::new(),
                        options: vec!["vim".to_owned()],
                        option_descriptions: vec![String::new()],
                        multi_select: false,
                        preview: false,
                    },
                ],
            })
        );
    }

    #[test]
    fn a_question_keeps_each_options_description_in_step_with_its_label() {
        let body = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{
                "question": "Which branch?",
                "options": [
                    {"label": "main", "description": "The release branch."},
                    {"label": "dev"}
                ]
            }]},
        });
        assert_eq!(
            pending_of(&body),
            PendingUpdate::Set(PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: "Which branch?".to_owned(),
                    header: String::new(),
                    options: vec!["main".to_owned(), "dev".to_owned()],
                    option_descriptions: vec!["The release branch.".to_owned(), String::new()],
                    multi_select: false,
                    preview: false,
                }],
            }),
            "an option with no description holds its place with an empty one"
        );
    }

    #[test]
    fn a_question_with_a_preview_is_marked() {
        let body = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{
                "question": "Which shape?",
                "options": [
                    {"label": "Current", "preview": "fn shape() {\n    let a = 1;\n}"},
                    {"label": "Other"}
                ]
            }]},
        });
        let questions = questions_of(&body).expect("a question prompt");
        let question = questions.first().expect("one question");
        assert!(
            question.preview,
            "an option carrying a preview marks the question"
        );
    }

    #[test]
    fn a_question_without_one_is_not() {
        let body = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{
                "question": "Which branch?",
                "options": [
                    {"label": "main", "preview": ""},
                    {"label": "dev"}
                ]
            }]},
        });
        let questions = questions_of(&body).expect("a question prompt");
        let question = questions.first().expect("one question");
        assert!(!question.preview, "no option carries a preview");
    }

    #[test]
    fn a_plan_approval_carries_the_plan_it_has() {
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "ExitPlanMode",
                "tool_input": {
                    "plan": "1. Print toasty\n",
                    "planFilePath": "C:\\plans\\plan-toasty.md",
                },
            })),
            PendingUpdate::Set(PendingInput::PlanApproval {
                plan: Some("1. Print toasty\n".to_owned()),
            })
        );
        // The model can call the tool with no plan written: `tool_input` is
        // then `{}` and the approval carries none.
        let empty = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "ExitPlanMode",
            "tool_input": {},
        });
        assert_eq!(status_of(&empty), Some(SessionStatus::AwaitingInput));
        assert_eq!(
            pending_of(&empty),
            PendingUpdate::Set(PendingInput::PlanApproval { plan: None })
        );
    }

    #[test]
    fn a_permission_request_is_mapped_by_tool_name() {
        // `PermissionRequest` fires for the two prompt tools too, 90-300 ms
        // after their `PreToolUse`, with the same `tool_input`.
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "AskUserQuestion",
                "tool_input": {"questions": [{"question": "Tea or coffee?"}]},
            })),
            PendingUpdate::Set(PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: "Tea or coffee?".to_owned(),
                    header: String::new(),
                    options: Vec::new(),
                    option_descriptions: Vec::new(),
                    multi_select: false,
                    preview: false,
                }],
            })
        );
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "ExitPlanMode",
                "tool_input": {"plan": "1. Print toasty"},
            })),
            PendingUpdate::Set(PendingInput::PlanApproval {
                plan: Some("1. Print toasty".to_owned()),
            })
        );
        let bash = json!({
            "hook_event_name": "PermissionRequest",
            "permission_mode": "default",
            "tool_name": "Bash",
            "tool_input": {"command": "echo hi > out.txt", "description": "Write hi"},
            "permission_suggestions": [{"type": "addDirectories"}],
        });
        assert_eq!(status_of(&bash), Some(SessionStatus::AwaitingInput));
        assert_eq!(
            pending_of(&bash),
            PendingUpdate::Set(PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: "echo hi > out.txt".to_owned(),
            })
        );
    }

    #[test]
    fn a_permission_summary_names_the_command_or_the_file() {
        assert_eq!(
            summary_of(&json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "Write",
                "tool_input": {"file_path": "D:\\x\\out.txt", "content": "hi"},
            })),
            "D:\\x\\out.txt"
        );
        // Neither a command nor a file: the serialised input stands in.
        assert_eq!(
            summary_of(&json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": "WebFetch",
                "tool_input": {"url": "https://example.com"},
            })),
            r#"{"url":"https://example.com"}"#
        );
        let long = "y".repeat(300);
        let summary = summary_of(&json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "WebFetch",
            "tool_input": {"url": long},
        }));
        assert_eq!(summary.chars().count(), DETAIL_MAX_CHARS, "{summary}");
        assert!(summary.starts_with(r#"{"url":"yyy"#), "{summary}");
        assert!(summary.ends_with('…'), "{summary}");
        // A command and a file path are capped the same way: a heredoc
        // thousands of characters long must not ride every snapshot.
        let command = summary_of(&json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "Bash",
            "tool_input": {"command": "z".repeat(5000)},
        }));
        assert_eq!(command, format!("{}…", "z".repeat(DETAIL_MAX_CHARS - 1)));
        let path = summary_of(&json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "Write",
            "tool_input": {"file_path": format!("D:\\{}", "p".repeat(5000))},
        }));
        assert_eq!(path.chars().count(), DETAIL_MAX_CHARS, "{path}");
        assert!(path.ends_with('…'), "{path}");
    }

    #[test]
    fn a_permission_request_without_a_tool_name_is_malformed() {
        assert!(
            map_event(&json!({"hook_event_name": "PermissionRequest", "tool_input": {}})).is_none()
        );
        assert!(
            map_event(&json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": 7,
            }))
            .is_none()
        );
        // A `PreToolUse` without one is just an unnamed tool: the turn works.
        assert_eq!(
            status_of(&json!({"hook_event_name": "PreToolUse"})),
            Some(SessionStatus::Working)
        );
        assert_eq!(
            status_of(&json!({"hook_event_name": "PreToolUse", "tool_name": 7})),
            Some(SessionStatus::Working)
        );
    }

    #[test]
    fn a_prompt_notification_is_a_backstop_that_keeps_a_richer_answer() {
        let permission = json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "Claude needs your permission",
        });
        assert_eq!(status_of(&permission), Some(SessionStatus::AwaitingInput));
        assert_eq!(
            pending_of(&permission),
            PendingUpdate::KeepOr(PendingInput::Other {
                message: String::new(),
            })
        );
        // The kind says nothing about what is asking: Claude fires it for a
        // question and a plan approval too, so its message is not kept.
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
            })),
            PendingUpdate::KeepOr(PendingInput::Other {
                message: String::new(),
            })
        );
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "Notification",
                "notification_type": "elicitation_dialog",
            })),
            PendingUpdate::KeepOr(PendingInput::Other {
                message: "An MCP server asks for input".to_owned(),
            })
        );
        assert_eq!(
            status_of(&json!({
                "hook_event_name": "Notification",
                "notification_type": "elicitation_url_dialog",
                "message": "An MCP server wants input",
            })),
            Some(SessionStatus::AwaitingInput)
        );
    }

    #[test]
    fn a_permission_notification_that_names_the_tool_keeps_its_message() {
        for message in [
            "Claude needs your permission to use Bash",
            "Claude Code needs your approval for the plan",
        ] {
            assert_eq!(
                pending_of(&json!({
                    "hook_event_name": "Notification",
                    "notification_type": "permission_prompt",
                    "message": message,
                })),
                PendingUpdate::KeepOr(PendingInput::Other {
                    message: message.to_owned(),
                }),
                "{message}"
            );
        }
        // The bare wording and an absent message say nothing about the kind.
        for body in [
            json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
                "message": "Claude needs your permission",
            }),
            json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
                "message": "  Claude needs your permission  ",
            }),
            json!({
                "hook_event_name": "Notification",
                "notification_type": "permission_prompt",
            }),
        ] {
            assert_eq!(
                pending_of(&body),
                PendingUpdate::KeepOr(PendingInput::Other {
                    message: String::new(),
                }),
                "{body}"
            );
        }
    }

    #[test]
    fn an_idle_notification_is_idle_and_other_kinds_say_nothing() {
        let idle = json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"});
        assert_eq!(status_of(&idle), Some(SessionStatus::Idle));
        assert_eq!(pending_of(&idle), PendingUpdate::Clear);
        assert!(
            map_event(&json!({
                "hook_event_name": "Notification",
                "notification_type": "something_else",
            }))
            .is_none()
        );
        assert!(map_event(&json!({"hook_event_name": "Notification"})).is_none());
    }

    #[test]
    fn an_elicitation_names_the_mcp_server() {
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "Elicitation",
                "mcp_server_name": "linear",
                "message": "which issue?",
            })),
            PendingUpdate::Set(PendingInput::Other {
                message: "linear: which issue?".to_owned(),
            })
        );
        let named = json!({"hook_event_name": "Elicitation", "mcp_server_name": "linear"});
        assert_eq!(status_of(&named), Some(SessionStatus::AwaitingInput));
        assert_eq!(
            pending_of(&named),
            PendingUpdate::Set(PendingInput::Other {
                message: "linear asks for input".to_owned(),
            })
        );
        assert_eq!(
            pending_of(&json!({"hook_event_name": "Elicitation"})),
            PendingUpdate::Set(PendingInput::Other {
                message: "An MCP server asks for input".to_owned(),
            })
        );
    }

    #[test]
    fn details_reads_each_field() {
        let body = json!({
            "hook_event_name": "StopFailure",
            "session_id": "0b6f4c7e-1111-4222-8333-944455556666",
            "source": "resume",
            "last_assistant_message": "Done.",
            "permission_mode": "plan",
            "reason": "overloaded",
            "message": "ignored",
            "background_tasks": [{"id": "b1", "type": "shell", "status": "running"}],
        });
        assert_eq!(
            details(&body),
            HookDetails {
                event: "StopFailure".to_owned(),
                session_id: Some("0b6f4c7e-1111-4222-8333-944455556666".to_owned()),
                source: Some("resume".to_owned()),
                last_assistant_message: Some("Done.".to_owned()),
                permission_mode: Some("plan".to_owned()),
                tool_name: None,
                failure_detail: Some("overloaded".to_owned()),
                reason: Some("overloaded".to_owned()),
                subagent: false,
                agent_id: None,
                prompt_id: None,
                background_work: StopWork {
                    tasks: vec![StopTask {
                        id: "b1".to_owned(),
                        kind: StopTaskKind::Shell { command: None },
                        description: String::new(),
                    }],
                    wakeups: Vec::new(),
                },
                reports_background: true,
            }
        );
    }

    #[test]
    fn details_tolerates_missing_fields() {
        let missing = json!({"hook_event_name": "Stop"});
        assert_eq!(
            details(&missing),
            HookDetails {
                event: "Stop".to_owned(),
                session_id: None,
                source: None,
                last_assistant_message: None,
                permission_mode: None,
                tool_name: None,
                failure_detail: None,
                reason: None,
                subagent: false,
                agent_id: None,
                prompt_id: None,
                background_work: StopWork::default(),
                reports_background: false,
            }
        );
        // A wrong-typed field reads as absent, and `message` stands in for a
        // missing or non-string `reason`.
        let typed = json!({
            "session_id": 7,
            "reason": 3,
            "message": "boom",
            "background_tasks": {"status": "running"},
            "session_crons": "nope",
        });
        let read = details(&typed);
        assert_eq!(read.event, "");
        assert_eq!(read.session_id, None);
        assert_eq!(read.failure_detail.as_deref(), Some("boom"));
        assert_eq!(
            read.background_work,
            StopWork::default(),
            "non-arrays are no background work"
        );
    }

    #[test]
    fn details_falls_back_from_an_empty_reason_to_the_message() {
        let body = json!({
            "hook_event_name": "StopFailure",
            "reason": "",
            "message": "boom",
        });
        assert_eq!(details(&body).failure_detail.as_deref(), Some("boom"));
        let neither = json!({"hook_event_name": "StopFailure", "reason": ""});
        assert_eq!(details(&neither).failure_detail, None);
    }

    #[test]
    fn a_finished_turn_is_idle_and_an_ended_session_leaves_the_status() {
        for event in ["Stop", "StopFailure"] {
            assert_eq!(
                status_of(&json!({"hook_event_name": event, "last_assistant_message": "Done."})),
                Some(SessionStatus::Idle),
                "{event}"
            );
            assert_eq!(
                pending_of(&json!({"hook_event_name": event})),
                PendingUpdate::Clear
            );
        }
        let end = json!({"hook_event_name": "SessionEnd", "reason": "prompt_input_exit"});
        assert_eq!(status_of(&end), None);
        assert_eq!(pending_of(&end), PendingUpdate::Clear);
    }

    #[test]
    fn a_body_that_names_no_known_hook_says_nothing() {
        assert!(map_event(&json!({"hook_event_name": "SomethingNew"})).is_none());
        assert!(map_event(&json!(["an", "array"])).is_none());
        assert!(map_event(&json!("a string")).is_none());
        assert!(map_event(&json!({"tool_name": "Bash"})).is_none());
        assert!(map_event(&json!({"hook_event_name": 7})).is_none());
    }

    #[test]
    fn a_long_plan_is_cut_at_two_thousand_characters() {
        // The cap counts the `…` it ends with, so a 2,000-character plan
        // comes out as 2,000 characters, ellipsis included.
        let long = "x".repeat(PLAN_MAX_CHARS + 500);
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "ExitPlanMode",
                "tool_input": {"plan": long},
            })),
            PendingUpdate::Set(PendingInput::PlanApproval {
                plan: Some(format!("{}…", "x".repeat(PLAN_MAX_CHARS - 1))),
            })
        );
        // A plan exactly at the cap is not cut.
        assert_eq!(
            pending_of(&json!({
                "hook_event_name": "PreToolUse",
                "tool_name": "ExitPlanMode",
                "tool_input": {"plan": "x".repeat(PLAN_MAX_CHARS)},
            })),
            PendingUpdate::Set(PendingInput::PlanApproval {
                plan: Some("x".repeat(PLAN_MAX_CHARS)),
            })
        );
    }

    #[test]
    fn a_long_question_and_its_labels_are_capped() {
        // A question, its header and its labels are all capped where they are
        // built, so no prompt can put an unbounded string on the wire.
        let long_input = json!({"questions": [{
            "question": "q".repeat(MESSAGE_MAX_CHARS + 50),
            "header": "h".repeat(500),
            "options": [{"label": "o".repeat(500)}, {"label": "short"}],
        }]});
        for event in ["PreToolUse", "PermissionRequest"] {
            let body = json!({
                "hook_event_name": event,
                "tool_name": "AskUserQuestion",
                "tool_input": long_input.clone(),
            });
            let questions = questions_of(&body).expect("the payload is a question prompt");
            assert_eq!(questions.len(), 1, "{event}");
            let asked = &questions[0];
            assert_eq!(
                asked.question,
                format!("{}…", "q".repeat(MESSAGE_MAX_CHARS - 1)),
                "{event}"
            );
            assert_eq!(asked.header.chars().count(), DETAIL_MAX_CHARS, "{event}");
            assert!(asked.header.ends_with('…'), "{event}");
            assert_eq!(asked.options.len(), 2, "{event}");
            assert_eq!(
                asked.options[0].chars().count(),
                DETAIL_MAX_CHARS,
                "{event}"
            );
            assert!(asked.options[0].ends_with('…'), "{event}");
            assert_eq!(asked.options[1], "short", "{event}");
        }
    }

    #[test]
    fn question_and_option_counts_are_capped() {
        // The first ones in order are kept; the rest are dropped.
        let items: Vec<Value> = (0..12)
            .map(|q| {
                let options: Vec<Value> = (0..12)
                    .map(|o| json!({ "label": format!("q{q}-o{o}") }))
                    .collect();
                json!({ "question": format!("question {q}"), "options": options })
            })
            .collect();
        let body = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "AskUserQuestion",
            "tool_input": {"questions": items},
        });
        let questions = questions_of(&body).expect("the payload is a question prompt");
        assert_eq!(questions.len(), MAX_QUESTIONS);
        assert_eq!(questions[0].question, "question 0");
        let last = MAX_QUESTIONS - 1;
        assert_eq!(questions[last].question, format!("question {last}"));
        for question in &questions {
            assert_eq!(question.options.len(), MAX_OPTIONS);
        }
        assert_eq!(questions[0].options[0], "q0-o0");
        assert_eq!(
            questions[0].options[MAX_OPTIONS - 1],
            format!("q0-o{}", MAX_OPTIONS - 1)
        );
    }

    #[test]
    fn a_long_elicitation_message_is_capped() {
        let body = json!({
            "hook_event_name": "Elicitation",
            "mcp_server_name": "linear",
            "message": "m".repeat(5000),
        });
        let message = other_message_of(&body).expect("the payload is an Other prompt");
        assert_eq!(message.chars().count(), MESSAGE_MAX_CHARS);
        assert!(message.starts_with("linear: mmm"), "{message}");
        assert!(message.ends_with('…'), "{message}");
    }

    #[test]
    fn a_long_notification_message_is_capped() {
        let body = json!({
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "n".repeat(5000),
        });
        assert_eq!(
            pending_of(&body),
            PendingUpdate::KeepOr(PendingInput::Other {
                message: format!("{}…", "n".repeat(MESSAGE_MAX_CHARS - 1)),
            })
        );
    }

    #[test]
    fn a_long_permission_tool_name_is_capped() {
        // The tool name rides every snapshot with the prompt, so it is capped
        // like the summary beside it.
        let body = json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "t".repeat(500),
            "tool_input": {"command": "ls"},
        });
        let (tool_name, summary) =
            permission_of(&body).expect("the payload is a permission prompt");
        assert_eq!(tool_name, format!("{}…", "t".repeat(DETAIL_MAX_CHARS - 1)));
        assert_eq!(summary, "ls");
    }

    #[test]
    fn json_prefix_matches_a_full_serialisation_cut_the_same_way() {
        let values = [
            json!({"url": "https://example.com"}),
            json!({"url": "y".repeat(300)}),
            json!({"k": "é".repeat(400)}),
            json!({"a": [1, 2, 3], "b": {"c": "z".repeat(10_000)}}),
        ];
        for value in values {
            assert_eq!(
                json_prefix(&value, DETAIL_MAX_CHARS),
                truncate(&value.to_string(), DETAIL_MAX_CHARS),
                "{value}"
            );
        }
        // A serialisation exactly at the cap is kept whole, with no ellipsis.
        let exact = json!({"k": "a".repeat(DETAIL_MAX_CHARS - 8)});
        assert_eq!(exact.to_string().chars().count(), DETAIL_MAX_CHARS);
        let prefix = json_prefix(&exact, DETAIL_MAX_CHARS);
        assert_eq!(prefix, exact.to_string());
        assert!(!prefix.ends_with('…'), "{prefix}");
    }

    /// The `Stop` the spike captured: a running shell and a running
    /// background subagent beside a finished shell, and a pending one-shot
    /// wakeup beside a recurring cron.
    fn stop_with_work() -> Value {
        json!({
            "hook_event_name": "Stop",
            "last_assistant_message": "started",
            "background_tasks": [
                {
                    "id": "btzw7sew7",
                    "type": "shell",
                    "status": "running",
                    "description": "sleep",
                    "command": "sleep 20; echo done-sleeping",
                },
                {
                    "id": "a2bfb811c49c06f72",
                    "type": "subagent",
                    "status": "running",
                    "description": "sleep helper",
                    "agent_type": "general-purpose",
                },
                {
                    "id": "x1",
                    "type": "shell",
                    "status": "completed",
                    "description": "done",
                    "command": "true",
                },
            ],
            "session_crons": [
                {
                    "id": "d62c3318",
                    "schedule": "21 12 * * *",
                    "recurring": false,
                    "prompt": "p",
                },
                {
                    "id": "cc6750c9",
                    "schedule": "* * * * *",
                    "recurring": true,
                    "prompt": "p",
                },
            ],
        })
    }

    #[test]
    fn stop_keeps_running_tasks_and_one_shot_crons() {
        let report = signal(&stop_with_work());
        assert_eq!(
            report.stop_work,
            Some(StopWork {
                tasks: vec![
                    StopTask {
                        id: "btzw7sew7".to_owned(),
                        kind: StopTaskKind::Shell {
                            command: Some("sleep 20; echo done-sleeping".to_owned()),
                        },
                        description: "sleep".to_owned(),
                    },
                    StopTask {
                        id: "a2bfb811c49c06f72".to_owned(),
                        kind: StopTaskKind::Subagent {
                            agent_type: Some("general-purpose".to_owned()),
                        },
                        description: "sleep helper".to_owned(),
                    },
                ],
                wakeups: vec![StopWakeup {
                    id: "d62c3318".to_owned(),
                    schedule: "21 12 * * *".to_owned(),
                }],
            }),
            "the running tasks and the one-shot cron, in payload order"
        );
        assert_eq!(
            report.background,
            Some(true),
            "the lists are what the flag reports"
        );
    }

    /// The `Stop` Claude Code 2.1.330 fired with a Monitor and a background
    /// shell running, as captured: `background_tasks` lists the monitor
    /// first, then the shell, beside an empty `session_crons`.
    fn stop_with_monitor_and_shell() -> Value {
        json!({
            "session_id": "ad08a9e8-43b6-4d9a-a7fe-a8352a76fe8e",
            "transcript_path": concat!(
                "X:\\dev\\rustling-tulip.wt\\rt-549-cap\\.tmp\\rt549\\home330\\projects\\",
                "X--dev-rustling-tulip-wt-rt-549-cap--tmp-rt549-proj330\\",
                "ad08a9e8-43b6-4d9a-a7fe-a8352a76fe8e.jsonl",
            ),
            "cwd": "X:\\dev\\rustling-tulip.wt\\rt-549-cap\\.tmp\\rt549\\proj330",
            "prompt_id": "418788c2-3d24-4b6c-b634-7edc52274dcc",
            "permission_mode": "default",
            "effort": {"level": "medium"},
            "hook_event_name": "Stop",
            "stop_hook_active": false,
            "last_assistant_message": "both running",
            "background_tasks": [
                {
                    "id": "bkwld1ziu",
                    "type": "monitor",
                    "status": "running",
                    "description": "Mock monitor",
                    "command": "sleep 900",
                },
                {
                    "id": "bd2f891s3",
                    "type": "shell",
                    "status": "running",
                    "description": "Mock command: sleep 900",
                    "command": "sleep 900",
                },
            ],
            "session_crons": [],
        })
    }

    #[test]
    fn a_stop_with_a_monitor_and_a_shell_reports_background_work() {
        let report = signal(&stop_with_monitor_and_shell());
        assert_eq!(
            report.background,
            Some(true),
            "a running monitor counts beside a running shell"
        );
        assert_eq!(
            report.stop_work,
            Some(StopWork {
                tasks: vec![
                    StopTask {
                        id: "bkwld1ziu".to_owned(),
                        kind: StopTaskKind::Other {
                            kind: "monitor".to_owned(),
                        },
                        description: "Mock monitor".to_owned(),
                    },
                    StopTask {
                        id: "bd2f891s3".to_owned(),
                        kind: StopTaskKind::Shell {
                            command: Some("sleep 900".to_owned()),
                        },
                        description: "Mock command: sleep 900".to_owned(),
                    },
                ],
                wakeups: Vec::new(),
            }),
            "both running tasks, in payload order"
        );
    }

    #[test]
    fn a_stop_with_only_a_running_monitor_reports_background_work() {
        let mut body = stop_with_monitor_and_shell();
        let tasks = body["background_tasks"]
            .as_array_mut()
            .expect("the captured payload lists its tasks");
        tasks.retain(|task| task["type"] == "monitor");
        let report = signal(&body);
        assert_eq!(
            report.background,
            Some(true),
            "a running monitor alone is background work"
        );
        assert_eq!(
            report.stop_work.map(|work| work.tasks),
            Some(vec![StopTask {
                id: "bkwld1ziu".to_owned(),
                kind: StopTaskKind::Other {
                    kind: "monitor".to_owned(),
                },
                description: "Mock monitor".to_owned(),
            }]),
            "the monitor is the work listed beside the stop"
        );
    }

    #[test]
    fn subagent_stop_carries_no_stop_work() {
        let mut body = stop_with_work();
        body["agent_id"] = json!("a2bfb811c49c06f72");
        let report = signal(&body);
        assert_eq!(
            report.stop_work, None,
            "a subagent's stop says nothing about the work beside it"
        );
        assert_eq!(report.background, None);
    }

    #[test]
    fn stop_with_no_lists_has_empty_work() {
        let report = signal(&json!({"hook_event_name": "Stop"}));
        assert_eq!(report.stop_work, Some(StopWork::default()));
        assert_eq!(
            report.background,
            Some(false),
            "no lists, no background work"
        );
    }

    #[test]
    fn a_running_task_without_an_id_still_reports_background() {
        // The flag keeps its raw rule: a running task or a one-shot cron
        // counts whatever other fields the element carries. Only the lists
        // drop the malformed ones.
        let bodies = [
            json!({
                "hook_event_name": "Stop",
                "background_tasks": [{"type": "shell", "status": "running"}],
                "session_crons": [],
            }),
            json!({
                "hook_event_name": "Stop",
                "background_tasks": [],
                "session_crons": [{"recurring": false}],
            }),
        ];
        for body in bodies {
            let report = signal(&body);
            assert_eq!(report.background, Some(true), "{body}");
            assert_eq!(report.stop_work, Some(StopWork::default()), "{body}");
        }
    }
}
