//! A session's chat: its entries, tool outcomes and running work, the composer's state, and the
//! prompts and questions it shows.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::SummarySource;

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
        /// [`crate::ClientMessage::TailFile`]. Empty for a call that names none.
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

/// What a [`crate::DaemonMessage::SessionNotice`] tells the user.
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
