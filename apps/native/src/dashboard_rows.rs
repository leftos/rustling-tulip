//! What one Dashboard row shows: its now line, state word, stuck flags, agent
//! counts, context figure, activity bars, summary lines, ages, cost and
//! tokens; the rows a session's agent tree adds below it; and the header's
//! pills and the queue strip's chips.
//!
//! Plain Rust over the model's [`DashboardRow`], its snapshot and the daemon's
//! `SessionFacts`, so every wording and every number is unit-testable without
//! GPUI; the Dashboard view draws these.

use chrono::{DateTime, Local, Utc};
use protocol::{
    AgentDescriptor, AgentKind, AgentNode, AgentState, ChatPrompt, ChatPromptKind, NowKind,
    PendingInput, PendingQuestion, PromptChoice, PullRequestChecks, PullRequestState, RecentWork,
    SessionFacts, SessionMember, SessionMode, SessionSnapshot, SessionStatus, StuckReason,
    SummaryLine, SummarySource, WorkPullRequest,
};

use crate::accounts::{FleetCard, FleetKind};
use crate::activity_track::Track;
use crate::dashboard::{DashboardRow, GroupKind, HeaderCounts};
use crate::dashboard_facts::FactsStore;
use crate::linear_card::{Card, Notice};
use crate::needs_you::{self, Reason};
use crate::sidebar::SidebarModel;
use crate::status_glyph::{Glyph, glyph};
use crate::ui_theme::UiTheme;

/// The ten-minute window of a session nothing was counted for yet.
const QUIET_WINDOW: [u16; 10] = [0; 10];

/// The queue strip's trailing hint: the waits it lists run longest first.
pub(crate) const QUEUE_HINT: &str = "Oldest first";

/// The daemon's wording for a working session with nothing read yet.
const THINKING: &str = "Thinking";
/// The wording for a session whose turn left background work running.
const WAITING_ON_BACKGROUND: &str = "Waiting on a background task";
/// A session the daemon has not started yet.
const STARTING: &str = "Starting";
/// An idle session whose last turn ended unseen.
const TURN_FINISHED: &str = "Turn finished · not looked at yet";
/// An idle session with nothing to say about itself.
const IDLE: &str = "Idle";
/// A session that ended in an error.
const ERROR: &str = "Error";
/// What a column shows when nothing is known about it.
pub(crate) const DASH: &str = "—";

/// What a row's text is read from: the listed session, its snapshot, the
/// daemon's facts for it, the client's unseen flag and the agent plugins'
/// descriptors.
pub(crate) struct RowInput<'a> {
    /// The model's row: its label, container and id.
    pub(crate) row: &'a DashboardRow,
    /// The session's snapshot, from the sidebar's model.
    pub(crate) session: &'a SessionSnapshot,
    /// The daemon's facts for the session; `None` until they arrive.
    pub(crate) facts: Option<&'a SessionFacts>,
    /// Every agent plugin's descriptor, for the terminal-title fallback.
    pub(crate) agents: &'a [AgentDescriptor],
    /// Whether the sidebar leaf marks the session's last turn unseen.
    pub(crate) unseen: bool,
    /// The prompt card the session's loaded chat holds, when a chat or
    /// summary pane has it loaded: it says which permission choices the
    /// dialog offers and their digits.
    pub(crate) prompt: Option<&'a ChatPrompt>,
    /// Whether the session's drawer is open under its By status row.
    pub(crate) drawer_open: bool,
}

/// A row for `session` read outside the Dashboard's model, which lists only
/// some sessions: its sidebar leaf's label and container, else its own id.
pub(crate) fn row_of(sidebar: &SidebarModel, session: &SessionSnapshot) -> DashboardRow {
    let leaf = sidebar.containers().iter().find_map(|container| {
        let leaf = container.leaves.iter().find(|leaf| leaf.id == session.id)?;
        Some((container.name.clone(), leaf.label.clone()))
    });
    let (container_name, label) = leaf.unwrap_or_else(|| (String::new(), session.id.clone()));
    DashboardRow {
        session_id: session.id.clone(),
        container_name,
        label,
        busy_excluded: session.busy_excluded,
    }
}

/// The line under a row's state word: the highest now-line rule that applies.
///
/// The daemon words rules 2 to 6; the client words the rest, from the pending
/// prompt, the unseen turn, the summary or the end.
pub(crate) fn now_text(input: &RowInput<'_>) -> String {
    let session = input.session;
    match session.status {
        SessionStatus::AwaitingInput => needs_you::detail_of(Reason::Asking, session, input.agents),
        SessionStatus::Working => daemon_line(input.facts).unwrap_or_else(|| THINKING.to_owned()),
        SessionStatus::Spawning => STARTING.to_owned(),
        SessionStatus::Idle if session.background => {
            daemon_line(input.facts).unwrap_or_else(|| WAITING_ON_BACKGROUND.to_owned())
        }
        SessionStatus::Idle if needs_you::is_answer(session) => {
            headline(session).unwrap_or_else(|| IDLE.to_owned())
        }
        SessionStatus::Idle if input.unseen => TURN_FINISHED.to_owned(),
        SessionStatus::Idle => headline(session).unwrap_or_else(|| IDLE.to_owned()),
        SessionStatus::Stopped => session.exit_code.map_or_else(
            || "Session ended".to_owned(),
            |code| format!("Session ended · exit {code}"),
        ),
        SessionStatus::Error => ERROR.to_owned(),
    }
}

/// The word beside the status glyph, from the status, the prompt's kind and
/// the now line.
pub(crate) fn state_word(input: &RowInput<'_>) -> String {
    let session = input.session;
    match session.status {
        SessionStatus::AwaitingInput => match session.pending_input.as_ref() {
            Some(PendingInput::Question { .. }) => "Question",
            Some(PendingInput::Permission { .. }) => "Permission",
            Some(PendingInput::PlanApproval { .. }) => "Plan",
            _ => "Waiting",
        }
        .to_owned(),
        SessionStatus::Working if in_gate(input.facts) => "In gate".to_owned(),
        SessionStatus::Working => "Working".to_owned(),
        SessionStatus::Spawning => STARTING.to_owned(),
        SessionStatus::Idle if session.background => "Working".to_owned(),
        SessionStatus::Idle if needs_you::is_answer(session) => IDLE.to_owned(),
        SessionStatus::Idle if input.unseen => "Finished".to_owned(),
        SessionStatus::Idle => IDLE.to_owned(),
        SessionStatus::Stopped => session
            .exit_code
            .map_or_else(|| "Stopped".to_owned(), |code| format!("Exited {code}")),
        SessionStatus::Error => ERROR.to_owned(),
    }
}

/// The flags beside the state word that say the session looks stuck.
pub(crate) fn stuck_flags(stuck: &[StuckReason]) -> Vec<String> {
    stuck
        .iter()
        .filter_map(|reason| match reason {
            StuckReason::ToolFailures { count } => {
                Some(format!("⚑ {count} tool calls failed in a row"))
            }
            StuckReason::ContextHigh => Some("⚑ context high".to_owned()),
            StuckReason::Unknown => None,
        })
        .collect()
}

/// How many of each kind the session's agent tree holds, below its main
/// agent: subagents, how many of them run, dispatch runs and background work.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct AgentCounts {
    subs: usize,
    live: usize,
    dispatch: usize,
    bg: usize,
}

impl AgentCounts {
    fn add(&mut self, nodes: &[AgentNode]) {
        for node in nodes {
            match node.kind {
                AgentKind::Subagent => {
                    self.subs += 1;
                    if matches!(node.state, AgentState::Running | AgentState::Queued) {
                        self.live += 1;
                    }
                }
                AgentKind::Dispatch => self.dispatch += 1,
                AgentKind::Shell | AgentKind::Monitor | AgentKind::Gate => self.bg += 1,
                AgentKind::Unknown => {}
            }
            self.add(&node.children);
        }
    }
}

/// The agent counts as one line, e.g. `1 sub (1 live) · 1 dispatch · 2 bg`,
/// or `—` for a session running nothing below its main agent.
pub(crate) fn agents_summary(agents: &[AgentNode]) -> String {
    let mut counts = AgentCounts::default();
    counts.add(agents);
    let mut parts = Vec::new();
    if counts.subs > 0 {
        parts.push(if counts.live > 0 {
            format!("{} sub ({} live)", counts.subs, counts.live)
        } else {
            format!("{} sub", counts.subs)
        });
    }
    if counts.dispatch > 0 {
        parts.push(format!("{} dispatch", counts.dispatch));
    }
    if counts.bg > 0 {
        parts.push(format!("{} bg", counts.bg));
    }
    if parts.is_empty() {
        DASH.to_owned()
    } else {
        parts.join(" · ")
    }
}

/// A row's context figure: its text and whether it reads hot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContextFigure {
    /// The percentage; the tokens for a model whose window is not known; or
    /// `—` before the first assistant record.
    pub(crate) text: String,
    /// True past 80 percent, the point the bar turns to the danger colour.
    pub(crate) hot: bool,
}

/// The context use past which a figure reads hot, in percent.
const CONTEXT_HOT_ABOVE: u8 = 80;

/// The context column: the figure `facts` give, else `—`.
pub(crate) fn context(facts: Option<&SessionFacts>) -> ContextFigure {
    facts
        .and_then(context_figure)
        .unwrap_or_else(|| ContextFigure {
            text: DASH.to_owned(),
            hot: false,
        })
}

/// The context figure `facts` give: a percentage that reads hot past 80, else
/// the tokens, never hot; `None` when they hold neither.
fn context_figure(facts: &SessionFacts) -> Option<ContextFigure> {
    if let Some(percent) = facts.context_percent {
        return Some(ContextFigure {
            text: format!("{percent}%"),
            hot: percent > CONTEXT_HOT_ABOVE,
        });
    }
    facts.context_tokens.map(|tokens| ContextFigure {
        text: format_tokens(tokens),
        hot: false,
    })
}

/// A chat header's context label: `ctx 41%`, or `ctx 52k` for a model whose
/// window is not known, and whether it reads hot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContextLabel {
    /// `ctx {n}%`, the figure as the daemon sent it, over 100 included, or
    /// `ctx {tokens}`.
    pub(crate) text: String,
    /// True past 80 percent, as the Dashboard's context column.
    pub(crate) hot: bool,
}

impl ContextLabel {
    /// The colour it draws in: the danger colour while hot, else the
    /// secondary text's, as the Dashboard's context figure.
    pub(crate) fn colour(&self, t: &UiTheme) -> u32 {
        if self.hot { t.context_hot } else { t.text_2 }
    }
}

/// The context label of a session with `facts`: `None` before its facts
/// arrive or before its first assistant record gives a figure.
pub(crate) fn context_label(facts: Option<&SessionFacts>) -> Option<ContextLabel> {
    let figure = context_figure(facts?)?;
    Some(ContextLabel {
        text: format!("ctx {}", figure.text),
        hot: figure.hot,
    })
}

/// A row's ten-minute bars: their heights and whether the session is quiet.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActivityBars {
    /// One height in pixels per minute counted, oldest first.
    pub(crate) heights: Vec<f32>,
    /// True when nothing was counted in the window, or none was read yet.
    pub(crate) quiet: bool,
}

/// The ten-minute column's bars: heights scaled to a floor of 6 calls, at
/// least 2 pixels tall each.
pub(crate) fn activity_bars(activity: &[u16]) -> ActivityBars {
    let top = activity.iter().copied().max().unwrap_or(0);
    let scale = f32::from(top.max(6));
    ActivityBars {
        heights: activity
            .iter()
            .map(|count| (f32::from(*count) / scale * 18.0).max(2.0))
            .collect(),
        quiet: activity.iter().all(|count| *count == 0),
    }
}

/// How long ago `since` was, in the daemon's own wording: `<1m`, `5m`,
/// `1h05m`. A time after `now` reads `<1m`.
pub(crate) fn format_age(since: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - since).num_minutes();
    if minutes < 1 {
        return "<1m".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    format!("{}h{:02}m", minutes / 60, minutes % 60)
}

/// A cost in dollars, to the cent: `$0.46`, `$0.00` for a known zero, and
/// `<$0.01` for a cost under a cent that is not zero; `—` when unknown.
pub(crate) fn format_cost(cost: Option<f64>) -> String {
    cost.map_or_else(
        || DASH.to_owned(),
        |cost| {
            if cost > 0.0 && cost < 0.01 {
                "<$0.01".to_owned()
            } else {
                format!("${cost:.2}")
            }
        },
    )
}

/// A token count: plain under a thousand, then `842k`, then `3.1M`.
pub(crate) fn format_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    if tokens < 1_000_000 {
        return format!("{}k", tokens / 1_000);
    }
    let tenths = tokens / 100_000;
    if tenths.is_multiple_of(10) {
        format!("{}M", tenths / 10)
    } else {
        format!("{}.{}M", tenths / 10, tenths % 10)
    }
}

/// The cost column's two lines: the cost, then the input tokens.
pub(crate) fn cost_and_tokens(facts: Option<&SessionFacts>) -> (String, String) {
    facts.map_or_else(
        || (DASH.to_owned(), DASH.to_owned()),
        |facts| {
            (
                format_cost(Some(facts.cost_usd)),
                format_tokens(facts.tokens_in),
            )
        },
    )
}

/// The Linear column's issue key, or `—` when none was detected.
pub(crate) fn issue_key(facts: Option<&SessionFacts>) -> String {
    facts
        .and_then(|facts| facts.issue.clone())
        .filter(|issue| !issue.trim().is_empty())
        .unwrap_or_else(|| DASH.to_owned())
}

/// The Run and last columns: the runtime since the session started, and how
/// long ago it last did anything. An ended session's run stops at its end,
/// falling back to now when it carries no status stamp.
pub(crate) fn run_and_last(input: &RowInput<'_>, now: DateTime<Utc>) -> (String, String) {
    let session = input.session;
    let end = match session.status {
        SessionStatus::Stopped | SessionStatus::Error => session.status_since.unwrap_or(now),
        _ => now,
    };
    let run = format_age(session.started_at, end);
    let last = input
        .facts
        .and_then(|facts| facts.last_activity_at)
        .map_or_else(
            || DASH.to_owned(),
            |at| format!("{} ago", format_age(at, now)),
        );
    (run, last)
}

/// The summary column's two lines: the newest summary line, then the one
/// before it prefixed by its age (`15m · …`). A session with no summary reads
/// `—` on its first line and nothing on its second.
pub(crate) fn summary_lines(input: &RowInput<'_>, now: DateTime<Utc>) -> (String, Option<String>) {
    let Some(summary) = input.session.summary.as_ref() else {
        return (DASH.to_owned(), None);
    };
    let mut lines = summary.lines.iter();
    let first = lines
        .next()
        .map_or_else(|| DASH.to_owned(), |line| line.text.clone());
    let second = lines
        .next()
        .map(|line| format!("{} · {}", format_age(line.at, now), line.text));
    (first, second)
}

/// The session column's second line: the first member's branch, then the
/// count of the other members of a workspace.
pub(crate) fn branch_label(session: &SessionSnapshot) -> String {
    let Some(first) = session.members.first() else {
        return DASH.to_owned();
    };
    let rest = session.members.len() - 1;
    if rest == 0 {
        first.branch.clone()
    } else {
        format!("{} +{rest}", first.branch)
    }
}

/// One row the session's agent tree adds below it.
#[derive(Debug, Clone, PartialEq)]
pub struct NestedRow {
    /// The node's key, stable across updates.
    pub key: String,
    /// How far below the tree's root the node sits.
    pub depth: usize,
    /// Where the node is in its run.
    pub state: AgentState,
    /// A subagent's description, a dispatch run's title, `bg shell <id>`.
    pub name: String,
    /// What it runs now, or how it ended.
    pub task: String,
    /// A subagent's model and effort, `Opus 5.5 · high`; `None` when neither
    /// is known.
    pub spawn: Option<String>,
    /// True for a task that runs something now, drawn in the monospace face.
    pub mono: bool,
    /// Its own stuck flag, worded as the row's flags are.
    pub stuck: Option<String>,
    /// How long ago it started.
    pub age: String,
    /// True for a node that finished: its row draws dimmed.
    pub dimmed: bool,
    /// A dispatch run's own Last 2 h track; `None` for every other node and
    /// while no record is held.
    pub track: Option<Track>,
}

/// The glyph a nested row's node shows for where it is in its run: a
/// running node as working, a queued one as the faint ring, a finished one
/// as the stopped dot, a failed one as the error dot.
pub(crate) fn agent_glyph(state: AgentState, t: &UiTheme) -> Glyph {
    let status = match state {
        AgentState::Running => SessionStatus::Working,
        AgentState::Queued => SessionStatus::Spawning,
        AgentState::Finished => SessionStatus::Stopped,
        AgentState::Failed => SessionStatus::Error,
        AgentState::Unknown => SessionStatus::Idle,
    };
    glyph(status, false, SessionMode::Interactive, false, t)
}

/// Everything one Dashboard row draws, column by column.
#[derive(Debug, Clone, PartialEq)]
pub struct RowCells {
    pub session_id: String,
    /// The Session column: the label, then the container and the branch.
    pub label: String,
    pub container: String,
    pub branch: String,
    /// The Linear column's issue key, or `—`.
    pub issue: String,
    /// The issue's workflow state, its colour as `0xrrggbb` and its title,
    /// from the host's copy of the issue; `None` with no copy, when the key
    /// is drawn alone.
    pub issue_state: Option<String>,
    pub issue_state_color: Option<u32>,
    pub issue_title: Option<String>,
    /// The Now column's first line: the state word, how long the status has
    /// held (`None` without a stamp) and the stuck flags.
    pub state_word: String,
    pub age: Option<String>,
    pub stuck: Vec<String>,
    /// The Now column's second line.
    pub now: String,
    /// The Summary column: the newest line, then the one before with its
    /// age.
    pub summary: String,
    pub summary_older: Option<String>,
    /// The Agents column.
    pub agents: String,
    /// The Context column's figure, whether it reads hot, and the bar's
    /// fill in percent.
    pub context: String,
    pub context_hot: bool,
    pub context_percent: Option<u8>,
    /// The ten-minute bars' heights in pixels, and whether they read quiet.
    pub activity: Vec<f32>,
    pub activity_quiet: bool,
    /// The Run · last column.
    pub run: String,
    pub last: String,
    /// The Cost column: the cost, then the input tokens.
    pub cost: String,
    pub tokens: String,
    /// A row waiting on the user: washed and striped.
    pub asking: bool,
    /// The ask block under a waiting row: only under a Needs you row whose
    /// session waits on a reported prompt.
    pub ask: Option<AskBlock>,
    /// The rows its agent tree adds below it: only under a Working row or a
    /// row whose drawer is open.
    pub nested: Vec<NestedRow>,
    /// The Last 2 h column; `None` while no record of the session is held.
    pub track: Option<Track>,
}

impl RowCells {
    /// Whether the context column draws its bar: for a percentage and for `—`,
    /// not for a token figure, which fills no known share.
    pub(crate) fn has_context_bar(&self) -> bool {
        self.context_percent.is_some() || self.context == DASH
    }
}

/// What the row of `input`, listed in group `kind`, draws at `now`. A
/// session without facts reads dashes and quiet bars, and only a Working
/// row, or a row whose drawer is open, carries nested rows.
pub(crate) fn row_cells(input: &RowInput<'_>, kind: GroupKind, now: DateTime<Utc>) -> RowCells {
    let facts = input.facts;
    let figure = context(facts);
    let window = facts
        .map(|facts| facts.activity.as_slice())
        .filter(|activity| !activity.is_empty())
        .unwrap_or(&QUIET_WINDOW);
    let bars = activity_bars(window);
    let (summary, summary_older) = summary_lines(input, now);
    let (run, last) = run_and_last(input, now);
    let (cost, tokens) = cost_and_tokens(facts);
    RowCells {
        session_id: input.row.session_id.clone(),
        label: input.row.label.clone(),
        container: input.row.container_name.clone(),
        branch: branch_label(input.session),
        issue: issue_key(facts),
        issue_state: None,
        issue_state_color: None,
        issue_title: None,
        state_word: state_word(input),
        age: input
            .session
            .status_since
            .map(|since| format_age(since, now)),
        stuck: facts.map_or_else(Vec::new, |facts| stuck_flags(&facts.stuck)),
        now: now_text(input),
        summary,
        summary_older,
        agents: facts.map_or_else(|| DASH.to_owned(), |facts| agents_summary(&facts.agents)),
        context: figure.text,
        context_hot: figure.hot,
        context_percent: facts.and_then(|facts| facts.context_percent),
        activity: bars.heights,
        activity_quiet: bars.quiet,
        run,
        last,
        cost,
        tokens,
        asking: kind == GroupKind::NeedsYou,
        ask: if kind == GroupKind::NeedsYou {
            ask_block(input)
        } else {
            None
        },
        nested: match facts {
            Some(facts) if kind == GroupKind::Working || input.drawer_open => {
                nested_rows(&facts.agents, now)
            }
            _ => Vec::new(),
        },
        track: None,
    }
}

/// The ask block's label before a question's text.
pub const ASK_QUESTION: &str = "Question ·";
/// The ask block's label before a permission's text.
pub const ASK_PERMISSION: &str = "Permission ·";
/// The ask block's last button, which shows the session's pane.
pub const GO_TO_PANE: &str = "Go to pane";

/// One answer button of an ask block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskChoice {
    /// The button's text: an option's label, `Allow`, `Always allow`, `Deny`.
    pub label: String,
    /// The key hint drawn beside it, `None` when no digit is known.
    pub hint: Option<String>,
    /// What a press sends in `AnswerPrompt`.
    pub choice: PromptChoice,
    /// The option's description, shown as the button's tooltip; `None` when
    /// it has none, and for a permission's choices.
    pub description: Option<String>,
}

/// One option of a question, as a card that cannot answer it draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskOption {
    /// The option's label.
    pub label: String,
    /// The option's description; `None` when it has none.
    pub description: Option<String>,
}

/// One question a prompt asks, as a card that cannot answer it draws it
/// read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskQuestion {
    /// The short heading the prompt shows above the question; empty when
    /// the payload carried none.
    pub header: String,
    /// The question the agent asks.
    pub question: String,
    /// The choices it offers, in the prompt's order.
    pub options: Vec<AskOption>,
}

/// The block under a waiting row: what the session asks, and the buttons
/// that answer it from the Dashboard, the first of them primary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskBlock {
    pub session_id: String,
    /// `Question ·`, `Permission ·`, or the state word for any other prompt.
    pub label: String,
    /// The prompt's text.
    pub text: String,
    /// A permission's command, drawn in a mono box.
    pub command: Option<String>,
    /// The snapshot's status stamp the answer is chosen against.
    pub since: Option<DateTime<Utc>>,
    /// The answer buttons; empty when the prompt cannot be answered from
    /// here, leaving `Go to pane` alone.
    pub choices: Vec<AskChoice>,
    /// Every question the prompt asks, each with its options and their
    /// descriptions, for a card that draws them read-only instead; empty
    /// for a permission and for a prompt with no questions.
    pub questions: Vec<AskQuestion>,
    /// The text box a toast draws under the choices for the prompt's
    /// type-your-own answer; read it through [`AskBlock::typed_box`].
    pub typed: Option<AskBox>,
}

impl AskBlock {
    /// The text box to draw under the choices: only while they are drawn,
    /// so a block that offers no buttons offers no box either. This is the
    /// one place that decides it, as a toast takes a block's buttons away
    /// after [`ask_block`] made it.
    #[must_use]
    pub fn typed_box(&self) -> Option<&AskBox> {
        self.typed
            .as_ref()
            .filter(|_| !self.choices.is_empty() && self.since.is_some())
    }
}

/// The text box's placeholder on a question's toast.
pub const TYPE_SOMETHING_PLACEHOLDER: &str = "Type something";
/// The send button's label beside a question's box.
pub const TYPE_SOMETHING_SEND: &str = "Send";
/// The send button's label beside a permission's box.
pub const DENY_WITH_TEXT_SEND: &str = "Deny with text";
/// The agent's name when the session's descriptor is not known.
const GENERIC_AGENT: &str = "the agent";

/// Which typed answer an ask block's text box sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypedAnswer {
    /// A question's "Type something" option.
    TypeSomething,
    /// A permission's denial with a message for the agent.
    DenyWithText,
}

impl TypedAnswer {
    /// The choice that sends `text`; `None` for a blank box, which sends
    /// nothing.
    #[must_use]
    pub fn choice(self, text: &str) -> Option<PromptChoice> {
        if text.trim().is_empty() {
            return None;
        }
        let text = text.to_owned();
        Some(match self {
            Self::TypeSomething => PromptChoice::TypeSomething { text },
            Self::DenyWithText => PromptChoice::DenyWithText { text },
        })
    }
}

/// A text box under an ask block's choices, with the button that sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskBox {
    /// The box's placeholder: `Type something`, `Tell <agent> what to do
    /// instead`.
    pub placeholder: String,
    /// The send button's label: `Send`, `Deny with text`.
    pub send_label: String,
    /// What the box sends.
    pub answer: TypedAnswer,
}

impl AskBox {
    /// A question's box.
    #[must_use]
    pub fn type_something() -> Self {
        Self {
            placeholder: TYPE_SOMETHING_PLACEHOLDER.to_owned(),
            send_label: TYPE_SOMETHING_SEND.to_owned(),
            answer: TypedAnswer::TypeSomething,
        }
    }

    /// A permission's box, naming `agent`.
    fn deny_with_text(agent: &str) -> Self {
        Self {
            placeholder: format!("Tell {agent} what to do instead"),
            send_label: DENY_WITH_TEXT_SEND.to_owned(),
            answer: TypedAnswer::DenyWithText,
        }
    }
}

/// The name people read for `input`'s session's agent: its descriptor's
/// label, else `the agent`.
fn agent_label(input: &RowInput<'_>) -> String {
    let agent = input.session.agent.as_ref();
    input
        .agents
        .iter()
        .find(|descriptor| Some(&descriptor.id) == agent)
        .map_or_else(
            || GENERIC_AGENT.to_owned(),
            |descriptor| descriptor.label.clone(),
        )
}

/// The ask block of a session waiting on a prompt its hooks reported, else
/// `None`. Buttons are offered for a single single-choice question and for
/// a permission, and only while the snapshot carries its status stamp.
pub(crate) fn ask_block(input: &RowInput<'_>) -> Option<AskBlock> {
    let session = input.session;
    if session.status != SessionStatus::AwaitingInput {
        return None;
    }
    let pending = session.pending_input.as_ref()?;
    let questions = match pending {
        PendingInput::Question { questions } => question_list(questions),
        _ => Vec::new(),
    };
    let (label, text, command, choices, typed) = match pending {
        PendingInput::Question { questions } => (
            ASK_QUESTION.to_owned(),
            now_text(input),
            None,
            question_choices(questions),
            (!question_previews(questions)).then(AskBox::type_something),
        ),
        PendingInput::Permission { tool_name, summary } => (
            ASK_PERMISSION.to_owned(),
            permission_text(input, tool_name),
            Some(summary.trim().to_owned()).filter(|command| !command.is_empty()),
            permission_choices(input.prompt),
            Some(AskBox::deny_with_text(&agent_label(input))),
        ),
        PendingInput::PlanApproval { .. } | PendingInput::Other { .. } | PendingInput::Unknown => (
            format!("{} ·", state_word(input)),
            now_text(input),
            None,
            Vec::new(),
            None,
        ),
    };
    // A box rides only with the buttons; `AskBlock::typed_box` decides it.
    let since = session.status_since;
    Some(AskBlock {
        session_id: session.id.clone(),
        label,
        text,
        command,
        since,
        choices: if since.is_some() { choices } else { Vec::new() },
        questions,
        typed,
    })
}

/// A permission's text: `Allow <tool>?`, or the row's asking wording when
/// the tool has no name.
fn permission_text(input: &RowInput<'_>, tool_name: &str) -> String {
    let tool = one_line(tool_name);
    if tool.is_empty() {
        now_text(input)
    } else {
        format!("Allow {tool}?")
    }
}

/// Whether the prompt's single question carries previews, which are drawn in
/// the pane rather than answered from here.
fn question_previews(questions: &[PendingQuestion]) -> bool {
    matches!(questions, [question] if question.preview)
}

/// One button per option of a single single-choice question, hinted `1` to
/// `n`; none for several questions, a multi-select, a preview question or no
/// options.
fn question_choices(questions: &[PendingQuestion]) -> Vec<AskChoice> {
    let [question] = questions else {
        return Vec::new();
    };
    if question.multi_select || question.preview {
        return Vec::new();
    }
    question
        .options
        .iter()
        .enumerate()
        .map_while(|(index, label)| {
            let index = u16::try_from(index).ok()?;
            let description = description_at(&question.option_descriptions, usize::from(index));
            Some(AskChoice {
                label: label.clone(),
                hint: Some((u32::from(index) + 1).to_string()),
                choice: PromptChoice::Option { index },
                description,
            })
        })
        .collect()
}

/// The description `descriptions` gives the option at `index`: none where
/// it is empty or missing.
fn description_at(descriptions: &[String], index: usize) -> Option<String> {
    descriptions
        .get(index)
        .filter(|description| !description.is_empty())
        .cloned()
}

/// Every question `questions` asks, each with its options and their
/// descriptions, for a card that draws them read-only.
fn question_list(questions: &[PendingQuestion]) -> Vec<AskQuestion> {
    questions
        .iter()
        .map(|question| AskQuestion {
            header: question.header.clone(),
            question: question.question.clone(),
            options: question
                .options
                .iter()
                .enumerate()
                .map(|(index, label)| AskOption {
                    label: label.clone(),
                    description: description_at(&question.option_descriptions, index),
                })
                .collect(),
        })
        .collect()
}

/// The option numbers of a permission dialog's Allow, Always allow and
/// Deny, picked as the daemon picks the keys it types for an
/// `AnswerPrompt`: Allow is the option labelled exactly `Yes`, Deny the one
/// labelled exactly `No`, and Always allow another option whose label ends
/// with the rule the screen read (`always_allow_tip`), none without one.
fn permission_options(prompt: &ChatPrompt) -> [(Option<u32>, &'static str, PromptChoice); 3] {
    let labelled = |label: &str| {
        prompt
            .options
            .iter()
            .rev()
            .find(|option| option.label.trim() == label)
            .map(|option| option.number)
    };
    let once = labelled("Yes");
    let always = prompt.always_allow_tip.as_deref().and_then(|rule| {
        prompt
            .options
            .iter()
            .find(|option| Some(option.number) != once && option.label.trim_end().ends_with(rule))
            .map(|option| option.number)
    });
    [
        (once, "Allow", PromptChoice::Allow),
        (always, "Always allow", PromptChoice::AllowAlways),
        (labelled("No"), "Deny", PromptChoice::Deny),
    ]
}

/// A permission's buttons. With the dialog's card held (`prompt`), the
/// choices the daemon would type and their digits (see
/// [`permission_options`]). Without it, Allow and Deny with no hint, since
/// no digit is known.
fn permission_choices(prompt: Option<&ChatPrompt>) -> Vec<AskChoice> {
    let Some(prompt) = prompt.filter(|prompt| prompt.kind == ChatPromptKind::Permission) else {
        return vec![
            permission_choice("Allow", None, PromptChoice::Allow),
            permission_choice("Deny", None, PromptChoice::Deny),
        ];
    };
    permission_options(prompt)
        .into_iter()
        .filter_map(|(number, label, choice)| {
            number.map(|number| permission_choice(label, Some(number), choice))
        })
        .collect()
}

fn permission_choice(label: &str, number: Option<u32>, choice: PromptChoice) -> AskChoice {
    AskChoice {
        label: label.to_owned(),
        hint: number.map(|number| number.to_string()),
        choice,
        description: None,
    }
}

/// The header's day figures, shown only once they are known.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderFigures {
    /// `$4.10`, the day's API-equivalent cost.
    pub cost: String,
    /// `8.6M`, the day's tokens.
    pub tokens: String,
    pub commits: u32,
    /// How many issues the day's sessions finished; `None` while it is zero
    /// and the issue cache never synced.
    pub issues_done: Option<u32>,
    pub releases: Vec<ReleaseFigure>,
    /// `Linear · 1m ago`, once the issue cache has synced.
    pub synced: Option<String>,
}

/// One open release's bar in the header.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseFigure {
    pub name: String,
    pub done: u32,
    pub total: u32,
    /// How much of the bar is filled, 0.0 to 1.0.
    pub share: f64,
}

/// The header's figures from the facts held, or `None` while the totals are
/// all zero and the issue cache never synced.
pub(crate) fn header_figures(store: &FactsStore, now: DateTime<Utc>) -> Option<HeaderFigures> {
    if !store.figures_known() {
        return None;
    }
    let totals = store.totals();
    let synced = store.linear_synced_at();
    Some(HeaderFigures {
        cost: format_cost(Some(totals.cost_usd)),
        tokens: format_tokens(totals.tokens),
        commits: totals.commits,
        // A count above zero was confirmed by Linear when it was recorded, so
        // it shows after the last session naming its issues has gone.
        issues_done: (synced.is_some() || totals.issues_done > 0).then_some(totals.issues_done),
        releases: totals
            .releases
            .iter()
            .map(|release| ReleaseFigure {
                name: release.name.clone(),
                done: release.done,
                total: release.total,
                share: if release.total == 0 {
                    0.0
                } else {
                    (f64::from(release.done) / f64::from(release.total)).min(1.0)
                },
            })
            .collect(),
        synced: synced.map(|at| format!("Linear · {} ago", format_age(at, now))),
    })
}

/// The rows a session's agent tree adds below it, depth first, the tree's
/// roots at depth 0. The main agent is the row itself and gets no row here.
pub(crate) fn nested_rows(agents: &[AgentNode], now: DateTime<Utc>) -> Vec<NestedRow> {
    let mut rows = Vec::new();
    push_nested(agents, 0, now, &mut rows);
    rows
}

fn push_nested(nodes: &[AgentNode], depth: usize, now: DateTime<Utc>, rows: &mut Vec<NestedRow>) {
    for node in nodes {
        rows.push(NestedRow {
            key: node.key.clone(),
            depth,
            state: node.state,
            name: node.name.clone(),
            task: node.task.clone(),
            spawn: spawn_label(node),
            mono: node.task.starts_with("Running"),
            stuck: node
                .stuck
                .and_then(|reason| stuck_flags(&[reason]).into_iter().next()),
            age: format_age(node.started_at, now),
            dimmed: node.state == AgentState::Finished,
            track: None,
        });
        push_nested(&node.children, depth + 1, now, rows);
    }
}

/// A subagent's model and effort, `Opus 5.5 · high`, from whichever of them
/// is known.
fn spawn_label(node: &AgentNode) -> Option<String> {
    let model = node.model.as_deref().filter(|model| !model.is_empty());
    let effort = node.effort.as_deref().filter(|effort| !effort.is_empty());
    match (model, effort) {
        (Some(model), Some(effort)) => Some(format!("{model} · {effort}")),
        (Some(one), None) | (None, Some(one)) => Some(one.to_owned()),
        (None, None) => None,
    }
}

/// One of the header's count pills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeaderPill {
    /// The word after the count: `need you`, `working`, `idle`, `done`.
    pub(crate) label: &'static str,
    pub(crate) count: usize,
}

/// The header's count pills, in group order.
pub(crate) fn header_pills(counts: HeaderCounts) -> [HeaderPill; 4] {
    [
        HeaderPill {
            label: "need you",
            count: counts.need_you,
        },
        HeaderPill {
            label: "working",
            count: counts.working,
        },
        HeaderPill {
            label: "idle",
            count: counts.idle,
        },
        HeaderPill {
            label: "done",
            count: counts.done,
        },
    ]
}

/// The word after a day figure's count: `one` for exactly one of them.
pub(crate) fn count_label(n: u32, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

/// One chip of the queue strip: a session waiting on the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueChip {
    pub session_id: String,
    /// The issue key, else the session's label.
    pub title: String,
    /// The prompt on one line.
    pub prompt: String,
    /// How long it has waited.
    pub age: String,
}

/// The queue strip's accounts chip, after the waits' chips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsChip {
    pub text: String,
    /// Every account is blocked now, rather than running dry later.
    pub blocked: bool,
}

/// The accounts chip for `card`: while the accounts run dry later or are
/// blocked now; none while they last or send no verdict.
pub(crate) fn accounts_chip(card: Option<&FleetCard>) -> Option<AccountsChip> {
    let card = card?;
    Some(AccountsChip {
        text: card.chip.clone()?,
        blocked: card.kind == FleetKind::BlockedNow,
    })
}

/// The queue strip's chips, in the order the waits come: longest wait first.
pub(crate) fn queue_chips(waits: &[RowInput<'_>], now: DateTime<Utc>) -> Vec<QueueChip> {
    waits
        .iter()
        .map(|input| QueueChip {
            session_id: input.session.id.clone(),
            title: {
                let key = issue_key(input.facts);
                if key == DASH {
                    input.row.label.clone()
                } else {
                    key
                }
            },
            prompt: chip_prompt(input),
            age: input
                .session
                .status_since
                .map_or_else(|| DASH.to_owned(), |since| format_age(since, now)),
        })
        .collect()
}

/// A chip's prompt: a permission reads `<tool>: <command>`, anything else as
/// the row's own asking wording.
fn chip_prompt(input: &RowInput<'_>) -> String {
    let Some(PendingInput::Permission { tool_name, summary }) =
        input.session.pending_input.as_ref()
    else {
        return now_text(input);
    };
    let tool = one_line(tool_name);
    let summary = one_line(summary);
    if tool.is_empty() {
        now_text(input)
    } else if summary.is_empty() {
        tool
    } else {
        format!("{tool}: {summary}")
    }
}

/// The columns a view `view_width_px` wide shows: they drop in the order
/// the two-hour track, Summary, Linear, the ten-minute bars, Agents,
/// Context, Cost as the view narrows, so the view never scrolls sideways.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each column is dropped on its own width, so no two of them move together"
)]
pub struct Columns {
    pub summary: bool,
    pub linear: bool,
    pub activity: bool,
    pub agents: bool,
    pub track: bool,
    pub context: bool,
    pub cost: bool,
}

/// Which columns fit a view `view_width_px` wide.
pub(crate) fn visible_columns(view_width_px: f32) -> Columns {
    Columns {
        track: view_width_px >= 1620.0,
        summary: view_width_px >= 1470.0,
        linear: view_width_px >= 1270.0,
        activity: view_width_px >= 1120.0,
        agents: view_width_px >= 1020.0,
        context: view_width_px >= 850.0,
        cost: view_width_px >= 760.0,
    }
}

/// The daemon's own wording of a now-line rule, when it sent one.
fn daemon_line(facts: Option<&SessionFacts>) -> Option<String> {
    facts
        .map(|facts| &facts.now)
        .filter(|now| now.kind != NowKind::Unknown && !now.text.trim().is_empty())
        .map(|now| now.text.clone())
}

/// Whether the daemon holds the session in a gate.
fn in_gate(facts: Option<&SessionFacts>) -> bool {
    facts.is_some_and(|facts| facts.now.kind == NowKind::InGate)
}

/// The newest summary's headline, when it has one.
fn headline(session: &SessionSnapshot) -> Option<String> {
    session
        .summary
        .as_ref()
        .map(|summary| summary.headline.trim())
        .filter(|headline| !headline.is_empty())
        .map(str::to_owned)
}

/// `text` with every run of whitespace as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The drawer's first column's heading.
pub const DRAWER_SUMMARY: &str = "Running summary";
/// The heading over the session's first prompt.
pub const DRAWER_PROMPT: &str = "Prompt";
/// The drawer's second column's heading.
pub const DRAWER_WORK: &str = "Recent work";
/// What an empty column of the drawer reads.
pub const NOTHING_YET: &str = "Nothing yet";
/// What a column reads before the daemon's first answer.
pub const DRAWER_LOADING: &str = "Loading…";
/// The mark on a drawer whose session ended.
pub const DRAWER_ENDED: &str = "Session ended";
/// The drawer's Linear column heading.
pub const DRAWER_LINEAR: &str = "Linear";
/// What the Linear column reads for a session that names no issue.
pub const NO_LINEAR_ISSUE: &str = "No Linear issue";
/// The drawer's button that opens the first changed file's diff.
pub const OPEN_DIFF: &str = "Open diff";
/// What a drawer's error line reads before the daemon's message.
const DRAWER_ERROR: &str = "Couldn't load the session's detail:";
/// The minus sign of a line count, as the design writes it.
const MINUS: char = '−';

/// What the drawer last received for its session: the daemon's
/// `SessionDetail`.
#[derive(Debug, Clone, Default)]
pub(crate) struct DrawerDetail {
    pub lines: Vec<SummaryLine>,
    pub prompt: Option<String>,
    pub work: RecentWork,
    /// When the session started; `None` from a daemon that does not say.
    pub started_at: Option<DateTime<Utc>>,
    /// Each member's worktree path.
    pub worktrees: Vec<String>,
}

/// One line of the drawer's running summary: its window label, its text,
/// then its source and age (`model, 3m ago`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawerLine {
    pub window: &'static str,
    pub text: String,
    pub meta: String,
}

/// Everything one open drawer draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawerCells {
    pub session_id: String,
    /// Whether a `SessionDetail` has been received.
    pub loaded: bool,
    /// The summary ring, newest first.
    pub summary: Vec<DrawerLine>,
    /// The first prompt on one line; `None` when the daemon has none.
    pub prompt: Option<String>,
    /// The Recent work heading's figures; `None` with nothing changed or
    /// landed.
    pub work_header: Option<String>,
    /// Commits, finished issues, uncommitted files and the pull request.
    pub work: Vec<String>,
    /// Whether `Open diff` shows: the session has uncommitted files.
    pub open_diff: bool,
    /// The session ended; what it shows is what it last received.
    pub ended: bool,
    /// The last request's refusal, as the drawer words it.
    pub error: Option<String>,
    /// The Linear column.
    pub linear: DrawerLinear,
}

/// The drawer's Linear column: the session's issue as the host's copy has
/// it, then the session's worktrees, tokens and start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrawerLinear {
    /// The column draws no issue lines at all: Linear is off on the host,
    /// or it offers no Linear links.
    pub issue_hidden: bool,
    /// The session's issue key; `None` when it names none, when the column
    /// reads `No Linear issue` and the drawer offers no `Open {key}`.
    pub key: Option<String>,
    /// The issue's workflow state and its colour as `0xrrggbb`, from the
    /// copy.
    pub state: Option<String>,
    pub state_color: Option<u32>,
    /// The issue's title; `None` with no copy, when the key shows alone.
    pub title: Option<String>,
    /// `{project} · {releases}`, each part left out when the copy has
    /// none; `None` when it has neither.
    pub project: Option<String>,
    /// The Linear column's notice: no key on the host, or its context not
    /// arrived yet.
    pub notice: Option<String>,
    /// The address `Open {key}` opens: the copy's own, else the one the
    /// key was looked up with; `None` when neither is an http(s) address.
    pub open_url: Option<String>,
    /// Each member's worktree path, from the detail.
    pub worktrees: Vec<String>,
    /// `Tokens 3.1M`, the row's input-token figure.
    pub tokens: String,
    /// `Started 14:05` in local time, with the date before the time when
    /// it was not today; `None` until the detail says.
    pub started: Option<String>,
}

impl DrawerLinear {
    /// The drawer's `Open {key}` label; `None` when the session names no
    /// issue or the issue has no address to open.
    #[must_use]
    pub fn open_label(&self) -> Option<String> {
        self.open_url.as_ref()?;
        self.key.as_ref().map(|key| format!("Open {key}"))
    }
}

/// What an open drawer for `session_id` draws at `now` from what it last
/// received (`detail`) and the last refusal's message (`error`).
pub(crate) fn drawer_cells(
    session_id: &str,
    detail: Option<&DrawerDetail>,
    error: Option<&str>,
    ended: bool,
    now: DateTime<Utc>,
) -> DrawerCells {
    let empty = DrawerDetail::default();
    let shown = detail.unwrap_or(&empty);
    DrawerCells {
        session_id: session_id.to_owned(),
        loaded: detail.is_some(),
        summary: shown
            .lines
            .iter()
            .map(|line| drawer_line(line, now))
            .collect(),
        prompt: shown
            .prompt
            .as_deref()
            .map(one_line)
            .filter(|prompt| !prompt.is_empty()),
        work_header: work_header(&shown.work),
        work: work_lines(&shown.work, now),
        open_diff: !shown.work.files.is_empty(),
        ended,
        error: error.map(|message| format!("{DRAWER_ERROR} {message}")),
        linear: DrawerLinear::default(),
    }
}

/// What a host's Linear state lets the drawer's Linear column show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DrawerLinearState {
    /// Linear is on, the host's context arrived and it has a key: the
    /// issue's card.
    Ready,
    /// Linear is on and the context arrived, but the host reports no key.
    NoKey,
    /// Linear is off on the host: no Linear details, as its title chips
    /// show none.
    Off,
    /// The host offers Linear links and its context has not arrived yet.
    Connecting,
    /// The host does not offer Linear links.
    Unsupported,
}

/// The drawer's Linear state on a host that has Linear `enabled`, whose
/// `context_key` is whether its context arrived and says it has a key
/// (`None` when it has not arrived), and that `offers_links` whether it
/// lists `linear_links`.
pub(crate) fn drawer_linear_state(
    enabled: bool,
    context_key: Option<bool>,
    offers_links: bool,
) -> DrawerLinearState {
    match (enabled, context_key, offers_links) {
        (false, _, _) => DrawerLinearState::Off,
        (true, Some(true), _) => DrawerLinearState::Ready,
        (true, Some(false), _) => DrawerLinearState::NoKey,
        (true, None, true) => DrawerLinearState::Connecting,
        (true, None, false) => DrawerLinearState::Unsupported,
    }
}

/// The drawer's Linear column at `now`: the issue from `card`, the
/// host's card for the session's issue (`None` when it names none), the
/// tokens from `facts` and the worktrees and start from `detail`. Only a
/// card made from a copy fills the state, title and project; a card with
/// no key, or one built before the host's context arrived, keeps its
/// notice.
pub(crate) fn drawer_linear(
    card: Option<&Card>,
    facts: Option<&SessionFacts>,
    detail: Option<&DrawerDetail>,
    now: DateTime<Utc>,
) -> DrawerLinear {
    let tokens = facts.map_or_else(|| DASH.to_owned(), |facts| format_tokens(facts.tokens_in));
    let mut column = DrawerLinear {
        worktrees: detail.map_or_default(|detail| detail.worktrees.clone()),
        tokens: format!("Tokens {tokens}"),
        started: detail
            .and_then(|detail| detail.started_at)
            .map(|at| started_line(at, now)),
        ..DrawerLinear::default()
    };
    let Some(card) = card else {
        return column;
    };
    column.key = Some(card.identifier.clone());
    column.open_url = Some(card.open_url.clone()).filter(|url| is_web_address(url));
    column.notice = card
        .notice
        .as_ref()
        .filter(|notice| matches!(notice, Notice::NoKey | Notice::Connecting))
        .map(|notice| notice.text(&card.identifier));
    if card.title.is_none() {
        return column;
    }
    column.state = card.state.as_ref().map(|state| state.name.clone());
    column.state_color = card.state.as_ref().and_then(|state| state.color);
    column.title.clone_from(&card.title);
    column.project = project_line(card);
    column
}

/// Whether `url` is an http(s) address, as an issue's web address is.
fn is_web_address(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// The card's project and releases as `{project} · {releases}`, each left
/// out when the copy has none; `None` when it has neither.
fn project_line(card: &Card) -> Option<String> {
    let parts: Vec<&str> = card
        .fields
        .iter()
        .filter(|(label, value)| matches!(*label, "Project" | "Release") && value != DASH)
        .map(|(_, value)| value.as_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// `Started {HH:MM}` in local time for a start at `at`, with the date
/// (`Nov 27`) before the time when it was not on `now`'s local day.
fn started_line(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    if local.date_naive() == now.with_timezone(&Local).date_naive() {
        format!("Started {}", local.format("%H:%M"))
    } else {
        format!("Started {}", local.format("%b %-d %H:%M"))
    }
}

/// `text` cut to at most `max` characters by putting `…` in place of its
/// middle, so a path keeps its root and its last folder.
pub(crate) fn middle_ellipsis(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_owned();
    }
    let kept = max.saturating_sub(1);
    let head = kept / 2;
    let tail = kept - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// The summary window a line made at `at` falls in at `now`: `now` under
/// five minutes, then `5–15m`, `15–30m` and `30m+`.
pub(crate) fn summary_window(at: DateTime<Utc>, now: DateTime<Utc>) -> &'static str {
    match (now - at).num_minutes() {
        ..5 => "now",
        5..15 => "5–15m",
        15..30 => "15–30m",
        _ => "30m+",
    }
}

/// One summary line as the drawer draws it.
fn drawer_line(line: &SummaryLine, now: DateTime<Utc>) -> DrawerLine {
    let age = format!("{} ago", format_age(line.at, now));
    let meta = match line.source {
        SummarySource::Model => format!("model, {age}"),
        SummarySource::Template => format!("template, {age}"),
        SummarySource::Unknown => age,
    };
    DrawerLine {
        window: summary_window(line.at, now),
        text: line.text.clone(),
        meta,
    }
}

/// The Recent work heading's figures: the changed-file count and the
/// summed lines of the files received (`4 changed +165 −7`), or once the
/// tree is clean what landed (`7 files · +212 −48 landed`).
pub(crate) fn work_header(work: &RecentWork) -> Option<String> {
    if !work.files.is_empty() {
        let added: u64 = work.files.iter().map(|file| u64::from(file.added)).sum();
        let deleted: u64 = work.files.iter().map(|file| u64::from(file.deleted)).sum();
        let total = work
            .files_total
            .max(u32::try_from(work.files.len()).unwrap_or(u32::MAX));
        return Some(format!("{total} changed +{added} {MINUS}{deleted}"));
    }
    work.landed.as_ref().map(|landed| {
        let files = if landed.files == 1 { "file" } else { "files" };
        format!(
            "{} {files} · +{} {MINUS}{} landed",
            landed.files, landed.added, landed.deleted
        )
    })
}

/// The Recent work lines: each commit (`abc1234 subject · 5m ago`), each
/// issue moved to Done (`→ Done · title`), each uncommitted file
/// (`M path +a −d`), then the pull request.
pub(crate) fn work_lines(work: &RecentWork, now: DateTime<Utc>) -> Vec<String> {
    let commits = work.commits.iter().map(|commit| {
        format!(
            "{} {} · {} ago",
            commit.short_sha,
            commit.subject,
            format_age(commit.at, now)
        )
    });
    let issues = work
        .issues_done
        .iter()
        .map(|issue| format!("→ Done · {}", issue.title));
    let files = work.files.iter().map(|file| {
        format!(
            "{} {} +{} {MINUS}{}",
            file.status, file.path, file.added, file.deleted
        )
    });
    commits
        .chain(issues)
        .chain(files)
        .chain(work.pull_request.as_ref().map(pull_request_line))
        .collect()
}

/// The pull-request line: `PR #118 · checks passed`.
fn pull_request_line(pr: &WorkPullRequest) -> String {
    let state = match (pr.state, pr.checks) {
        (PullRequestState::Merged, _) => "merged",
        (PullRequestState::Closed, _) => "closed",
        (_, PullRequestChecks::Passed) => "checks passed",
        (_, PullRequestChecks::Failed) => "checks failed",
        (_, PullRequestChecks::Pending) => "checks running",
        (_, PullRequestChecks::None | PullRequestChecks::Unknown) => "open",
    };
    format!("PR #{} · {state}", pr.number)
}

/// The member a drawer's file `path` lies in and the path inside it: a
/// workspace's files carry their member's repo name before the path, a
/// single repo's do not. `None` when no member matches.
pub(crate) fn diff_target<'a>(
    members: &'a [SessionMember],
    path: &str,
) -> Option<(&'a SessionMember, String)> {
    if let [only] = members {
        return Some((only, path.to_owned()));
    }
    members.iter().find_map(|member| {
        path.strip_prefix(member.repo_name.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            .map(|rest| (member, rest.to_owned()))
    })
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use protocol::{AlertKind, SessionMember, SessionSummary, SummaryLine, SummarySource};
    use serde_json::json;

    const REPO: &str = "r1";

    fn at(minute: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000 + minute * 60, 0).expect("a fixed stamp")
    }

    fn session(id: &str) -> SessionSnapshot {
        serde_json::from_value(json!({
            "id": id,
            "label": id,
            "kind": "single",
            "members": [{
                "repo_id": REPO,
                "repo_name": REPO,
                "branch": "main",
                "worktree_path": "",
            }],
            "status": "idle",
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": {
                "input_tokens": 0,
                "output_tokens": 0,
                "cost_usd": 0.0,
                "last_activity_at": null,
            },
            "recent_actions": [],
            "agent": "claude",
        }))
        .expect("session fixture")
    }

    fn in_status(id: &str, status: SessionStatus) -> SessionSnapshot {
        let mut session = session(id);
        session.status = status;
        session
    }

    fn row(id: &str) -> DashboardRow {
        DashboardRow {
            session_id: id.to_owned(),
            container_name: REPO.to_owned(),
            label: id.to_owned(),
            busy_excluded: false,
        }
    }

    fn input<'a>(
        row: &'a DashboardRow,
        session: &'a SessionSnapshot,
        facts: Option<&'a SessionFacts>,
    ) -> RowInput<'a> {
        RowInput {
            row,
            session,
            facts,
            agents: &[],
            unseen: false,
            prompt: None,
            drawer_open: false,
        }
    }

    fn asking(pending: PendingInput) -> SessionSnapshot {
        let mut session = in_status("s1", SessionStatus::AwaitingInput);
        session.status_since = Some(at(-3));
        session.pending_input = Some(pending);
        session
    }

    fn question(text: &str, options: &[&str], multi_select: bool) -> protocol::PendingQuestion {
        protocol::PendingQuestion {
            question: text.to_owned(),
            header: String::new(),
            options: options.iter().map(|option| (*option).to_owned()).collect(),
            option_descriptions: Vec::new(),
            multi_select,
            preview: false,
        }
    }

    fn bash(command: &str) -> PendingInput {
        PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: command.to_owned(),
        }
    }

    fn permission_card(options: &[(u32, &str)]) -> ChatPrompt {
        ChatPrompt {
            id: "p1".to_owned(),
            kind: ChatPromptKind::Permission,
            subject: "Bash command".to_owned(),
            body: String::new(),
            options: options
                .iter()
                .map(|(number, label)| protocol::ChatOption {
                    number: *number,
                    label: (*label).to_owned(),
                    description: None,
                    selected: false,
                })
                .collect(),
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: None,
            adjust: None,
            preview: None,
        }
    }

    fn block_of(session: &SessionSnapshot, prompt: Option<&ChatPrompt>) -> AskBlock {
        let row = row("s1");
        let mut input = input(&row, session, None);
        input.prompt = prompt;
        ask_block(&input).expect("a waiting session has an ask block")
    }

    fn buttons(block: &AskBlock) -> Vec<(&str, Option<&str>, PromptChoice)> {
        block
            .choices
            .iter()
            .map(|choice| {
                (
                    choice.label.as_str(),
                    choice.hint.as_deref(),
                    choice.choice.clone(),
                )
            })
            .collect()
    }

    /// The block's text box as its placeholder, send label and answer.
    fn typed(block: &AskBlock) -> Option<(&str, &str, TypedAnswer)> {
        block.typed_box().map(|typed| {
            (
                typed.placeholder.as_str(),
                typed.send_label.as_str(),
                typed.answer,
            )
        })
    }

    #[test]
    fn a_single_choice_questions_block_carries_the_type_something_box() {
        let session = asking(PendingInput::Question {
            questions: vec![question("Which branch?", &["main", "dev"], false)],
        });
        let block = block_of(&session, None);
        assert_eq!(
            typed(&block),
            Some(("Type something", "Send", TypedAnswer::TypeSomething))
        );
        assert_eq!(
            TypedAnswer::TypeSomething.choice("use mul"),
            Some(PromptChoice::TypeSomething {
                text: "use mul".to_owned()
            })
        );
        assert_eq!(
            TypedAnswer::TypeSomething.choice("  \t "),
            None,
            "a blank box sends nothing"
        );
    }

    #[test]
    fn a_permissions_block_carries_the_deny_with_text_box() {
        let block = block_of(&asking(bash("ls")), None);
        assert_eq!(
            typed(&block),
            Some((
                "Tell the agent what to do instead",
                "Deny with text",
                TypedAnswer::DenyWithText
            )),
            "with no descriptor known, the agent is named generically"
        );
        assert_eq!(
            TypedAnswer::DenyWithText.choice("use 6*8"),
            Some(PromptChoice::DenyWithText {
                text: "use 6*8".to_owned()
            })
        );

        let agents = agent_registry::descriptors();
        let descriptor = agents.first().expect("a registered agent");
        let mut session = asking(bash("ls"));
        session.agent = Some(descriptor.id.clone());
        let row = row("s1");
        let mut input = input(&row, &session, None);
        input.agents = &agents;
        let block = ask_block(&input).expect("a waiting session has an ask block");
        let wanted = format!("Tell {} what to do instead", descriptor.label);
        assert_eq!(
            typed(&block).map(|(placeholder, ..)| placeholder),
            Some(wanted.as_str()),
            "the session's agent by its descriptor's label"
        );
    }

    #[test]
    fn a_plan_approvals_or_a_multi_selects_block_carries_no_box() {
        let plan = block_of(&asking(PendingInput::PlanApproval { plan: None }), None);
        assert_eq!(typed(&plan), None, "a plan approval");
        let multi = asking(PendingInput::Question {
            questions: vec![question("Which crates?", &["a", "b"], true)],
        });
        assert_eq!(typed(&block_of(&multi, None)), None, "a multi-select");
        let several = asking(PendingInput::Question {
            questions: vec![
                question("First?", &["a", "b"], false),
                question("Second?", &["c"], false),
            ],
        });
        assert_eq!(typed(&block_of(&several, None)), None, "several questions");
        let mut unstamped = asking(bash("ls"));
        unstamped.status_since = None;
        assert_eq!(
            typed(&block_of(&unstamped, None)),
            None,
            "no wait stamp to answer against"
        );
        let mut cleared = block_of(&asking(bash("ls")), None);
        cleared.choices.clear();
        assert_eq!(typed(&cleared), None, "a block whose buttons were taken");
    }

    fn facts(id: &str) -> SessionFacts {
        serde_json::from_value(json!({
            "session_id": id,
            "now": { "kind": "unknown", "text": "" },
        }))
        .expect("facts fixture")
    }

    fn with_now(kind: &str, text: &str) -> SessionFacts {
        serde_json::from_value(json!({
            "session_id": "s1",
            "now": { "kind": kind, "text": text },
        }))
        .expect("facts fixture")
    }

    fn summary(headline: &str, lines: Vec<SummaryLine>) -> SessionSummary {
        SessionSummary {
            kind: None,
            headline: headline.to_owned(),
            lines,
            updated_at: at(0),
            source: SummarySource::Model,
        }
    }

    fn line(text: &str, minute: i64) -> SummaryLine {
        SummaryLine {
            text: text.to_owned(),
            at: at(minute),
            source: SummarySource::Model,
            provisional: false,
        }
    }

    fn node(key: &str, kind: AgentKind, state: AgentState) -> AgentNode {
        AgentNode {
            key: key.to_owned(),
            kind,
            name: key.to_owned(),
            task: String::new(),
            model: None,
            effort: None,
            activity: Vec::new(),
            state,
            started_at: at(0),
            stuck: None,
            children: Vec::new(),
        }
    }

    fn member(branch: &str) -> SessionMember {
        SessionMember {
            repo_id: REPO.to_owned(),
            repo_name: REPO.to_owned(),
            branch: branch.to_owned(),
            worktree_path: String::new(),
            start_sha: None,
        }
    }

    fn assert_heights(actual: &[f32], expected: &[f32], why: &str) {
        assert_eq!(actual.len(), expected.len(), "{why}: {actual:?}");
        for (got, want) in actual.iter().zip(expected) {
            assert!((got - want).abs() < 0.001, "{why}: {got} is not {want}");
        }
    }

    #[test]
    fn asking_row_uses_the_pending_prompt_line() {
        let row = row("s1");
        let mut session = in_status("s1", SessionStatus::AwaitingInput);
        session.pending_input = Some(PendingInput::Question {
            questions: vec![protocol::PendingQuestion {
                question: "Deploy it?".to_owned(),
                header: "Release".to_owned(),
                options: Vec::new(),
                option_descriptions: Vec::new(),
                multi_select: false,
                preview: false,
            }],
        });
        assert_eq!(
            now_text(&input(&row, &session, None)),
            "Release: Deploy it?"
        );
        session.pending_input = Some(PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "cargo build".to_owned(),
        });
        assert_eq!(
            now_text(&input(&row, &session, None)),
            "Allow Bash: cargo build"
        );
        session.pending_input = None;
        assert_eq!(now_text(&input(&row, &session, None)), "Waiting for input");
    }

    #[test]
    fn daemon_worded_rules_pass_through_verbatim() {
        let row = row("s1");
        let session = in_status("s1", SessionStatus::Working);
        for (kind, text) in [
            ("in_gate", "In gate · heavy 1: cargo test"),
            ("queued_for_gate", "Queued for gate · #3"),
            ("waiting_on_subagent", "Waiting on subagent \"look at it\""),
            ("running_tool", "Running Bash · 1m: cargo test"),
            ("waiting_on_background", "Waiting on a background task"),
            ("thinking", "Thinking"),
        ] {
            let facts = with_now(kind, text);
            assert_eq!(
                now_text(&input(&row, &session, Some(&facts))),
                text,
                "{kind}"
            );
        }
    }

    #[test]
    fn idle_unseen_reads_turn_finished_not_looked_at_yet() {
        let row = row("s1");
        let session = session("s1");
        let mut input = input(&row, &session, None);
        input.unseen = true;
        assert_eq!(now_text(&input), "Turn finished · not looked at yet");
        assert_eq!(state_word(&input), "Finished");
    }

    #[test]
    fn an_unseen_answer_rule_row_reads_idle_and_its_headline() {
        let row = row("s1");
        let mut session = session("s1");
        session.status_since = Some(at(0));
        let answer = |headline: &str| {
            let mut summary = summary(headline, Vec::new());
            summary.kind = Some(AlertKind::NeedsAnswer);
            summary.updated_at = at(1);
            summary
        };
        session.summary = Some(answer("Which branch should I rebase onto?"));
        {
            let mut unseen = input(&row, &session, None);
            unseen.unseen = true;
            assert_eq!(
                now_text(&unseen),
                "Which branch should I rebase onto?",
                "the Answer rule outranks the unseen turn and reads the headline"
            );
            assert_eq!(state_word(&unseen), "Idle", "an answer row reads idle");
        }
        session.summary = Some(answer("  "));
        let mut unseen = input(&row, &session, None);
        unseen.unseen = true;
        assert_eq!(
            now_text(&unseen),
            "Idle",
            "an answer row with no headline reads idle"
        );
        assert_eq!(state_word(&unseen), "Idle");
    }

    #[test]
    fn idle_reads_the_summary_headline_else_idle() {
        let row = row("s1");
        let mut session = session("s1");
        assert_eq!(now_text(&input(&row, &session, None)), "Idle");
        session.summary = Some(summary("Refactoring auth", Vec::new()));
        assert_eq!(now_text(&input(&row, &session, None)), "Refactoring auth");
        session.summary = Some(summary("  ", Vec::new()));
        assert_eq!(now_text(&input(&row, &session, None)), "Idle");
    }

    #[test]
    fn ended_reads_session_ended_exit_n() {
        let row = row("s1");
        let mut stopped = in_status("s1", SessionStatus::Stopped);
        stopped.exit_code = Some(3);
        assert_eq!(
            now_text(&input(&row, &stopped, None)),
            "Session ended · exit 3"
        );
        stopped.exit_code = None;
        assert_eq!(now_text(&input(&row, &stopped, None)), "Session ended");
        let error = in_status("s1", SessionStatus::Error);
        assert_eq!(now_text(&input(&row, &error, None)), "Error");
    }

    #[test]
    fn idle_with_background_keeps_the_daemons_background_line() {
        let row = row("s1");
        let mut session = session("s1");
        session.background = true;
        let facts = with_now("waiting_on_background", "Waiting on a background task");
        assert_eq!(
            now_text(&input(&row, &session, Some(&facts))),
            "Waiting on a background task",
            "rule 5 outranks the unseen and summary rules"
        );
        let mut unseen = input(&row, &session, Some(&facts));
        unseen.unseen = true;
        assert_eq!(now_text(&unseen), "Waiting on a background task");
        assert_eq!(
            now_text(&input(&row, &session, None)),
            "Waiting on a background task"
        );
    }

    #[test]
    fn working_without_facts_reads_thinking() {
        let row = row("s1");
        let session = in_status("s1", SessionStatus::Working);
        assert_eq!(now_text(&input(&row, &session, None)), "Thinking");
        let empty = facts("s1");
        assert_eq!(
            now_text(&input(&row, &session, Some(&empty))),
            "Thinking",
            "facts with no daemon rule read as thinking"
        );
    }

    #[test]
    fn spawning_reads_starting() {
        let row = row("s1");
        let session = in_status("s1", SessionStatus::Spawning);
        let input = input(&row, &session, None);
        assert_eq!(now_text(&input), "Starting");
        assert_eq!(state_word(&input), "Starting");
    }

    #[test]
    fn state_word_follows_status_and_prompt_kind() {
        let row = row("s1");
        let mut asking = in_status("s1", SessionStatus::AwaitingInput);
        let cases = [
            (
                Some(PendingInput::Question {
                    questions: Vec::new(),
                }),
                "Question",
            ),
            (
                Some(PendingInput::Permission {
                    tool_name: "Bash".to_owned(),
                    summary: "cargo test".to_owned(),
                }),
                "Permission",
            ),
            (Some(PendingInput::PlanApproval { plan: None }), "Plan"),
            (
                Some(PendingInput::Other {
                    message: "pick one".to_owned(),
                }),
                "Waiting",
            ),
            (None, "Waiting"),
        ];
        for (pending, want) in cases {
            asking.pending_input = pending;
            assert_eq!(state_word(&input(&row, &asking, None)), want);
        }
        let working = in_status("s1", SessionStatus::Working);
        assert_eq!(state_word(&input(&row, &working, None)), "Working");
        let gate = with_now("in_gate", "In gate · heavy 1: cargo test");
        assert_eq!(state_word(&input(&row, &working, Some(&gate))), "In gate");
        let mut background = session("s1");
        background.background = true;
        assert_eq!(state_word(&input(&row, &background, None)), "Working");
        assert_eq!(state_word(&input(&row, &session("s1"), None)), "Idle");
        let mut exited = in_status("s1", SessionStatus::Stopped);
        exited.exit_code = Some(0);
        assert_eq!(state_word(&input(&row, &exited, None)), "Exited 0");
        exited.exit_code = None;
        assert_eq!(state_word(&input(&row, &exited, None)), "Stopped");
        let error = in_status("s1", SessionStatus::Error);
        assert_eq!(state_word(&input(&row, &error, None)), "Error");
    }

    #[test]
    fn stuck_flags_word_failures_and_context_high_and_skip_unknown() {
        let flags = stuck_flags(&[
            StuckReason::ToolFailures { count: 3 },
            StuckReason::ContextHigh,
            StuckReason::Unknown,
        ]);
        assert_eq!(flags, ["⚑ 3 tool calls failed in a row", "⚑ context high"]);
        assert_eq!(stuck_flags(&[]).len(), 0);
    }

    #[test]
    fn agents_summary_counts_subs_live_dispatch_and_bg() {
        let mut running = node("subagent:1", AgentKind::Subagent, AgentState::Running);
        running.children = vec![node(
            "subagent:2",
            AgentKind::Subagent,
            AgentState::Finished,
        )];
        let tree = vec![
            running,
            node("dispatch:1", AgentKind::Dispatch, AgentState::Running),
            node("bg:1", AgentKind::Shell, AgentState::Finished),
            node("bg:2", AgentKind::Monitor, AgentState::Running),
            node("gate:1", AgentKind::Gate, AgentState::Queued),
        ];
        assert_eq!(agents_summary(&tree), "2 sub (1 live) · 1 dispatch · 3 bg");
        assert_eq!(agents_summary(&[]), "—");
        let quiet = vec![node(
            "subagent:1",
            AgentKind::Subagent,
            AgentState::Finished,
        )];
        assert_eq!(agents_summary(&quiet), "1 sub");
    }

    #[test]
    fn context_is_hot_only_above_80_and_none_reads_a_dash() {
        assert_eq!(
            context(None),
            ContextFigure {
                text: "—".to_owned(),
                hot: false
            }
        );
        let at_percent = |percent| context(Some(&with_context(Some(percent))));
        assert_eq!(at_percent(80).text, "80%");
        assert!(!at_percent(80).hot);
        assert_eq!(at_percent(81).text, "81%");
        assert!(at_percent(81).hot);
    }

    fn with_context(percent: Option<u8>) -> SessionFacts {
        SessionFacts {
            context_percent: percent,
            ..facts("s1")
        }
    }

    #[test]
    fn context_label_is_none_without_facts_or_a_figure() {
        assert_eq!(context_label(None), None, "no facts yet");
        assert_eq!(
            context_label(Some(&with_context(None))),
            None,
            "no assistant record yet"
        );
    }

    #[test]
    fn context_label_reads_ctx_and_is_hot_only_above_80() {
        let label = |percent| context_label(Some(&with_context(Some(percent))));
        assert_eq!(
            label(41),
            Some(ContextLabel {
                text: "ctx 41%".to_owned(),
                hot: false
            })
        );
        assert_eq!(label(80).map(|l| l.hot), Some(false));
        assert_eq!(label(81).map(|l| l.hot), Some(true));
        assert_eq!(
            label(120),
            Some(ContextLabel {
                text: "ctx 120%".to_owned(),
                hot: true
            }),
            "a figure over 100 shows as given"
        );
    }

    fn with_context_tokens(percent: Option<u8>, tokens: u64) -> SessionFacts {
        SessionFacts {
            context_tokens: Some(tokens),
            ..with_context(percent)
        }
    }

    #[test]
    fn context_label_without_a_percent_reads_the_tokens_and_is_never_hot() {
        for (tokens, text) in [
            (842, "ctx 842"),
            (52_300, "ctx 52k"),
            (1_200_000, "ctx 1.2M"),
        ] {
            assert_eq!(
                context_label(Some(&with_context_tokens(None, tokens))),
                Some(ContextLabel {
                    text: text.to_owned(),
                    hot: false
                })
            );
        }
    }

    #[test]
    fn context_label_prefers_the_percent_over_the_tokens() {
        assert_eq!(
            context_label(Some(&with_context_tokens(Some(81), 810_000))),
            Some(ContextLabel {
                text: "ctx 81%".to_owned(),
                hot: true
            })
        );
    }

    #[test]
    fn row_cells_draw_a_context_token_figure_without_a_bar() {
        let cells = |facts: &SessionFacts| session_with_drawer_in(GroupKind::Working, facts, false);

        let tokens = cells(&with_context_tokens(None, 52_300));
        assert_eq!(
            (tokens.context.as_str(), tokens.context_hot),
            ("52k", false)
        );
        assert_eq!(tokens.context_percent, None);
        assert!(!tokens.has_context_bar(), "a token figure has no bar");

        let percent = cells(&with_context_tokens(Some(41), 410_000));
        assert_eq!(percent.context, "41%");
        assert!(percent.has_context_bar(), "a percent fills its bar");

        let none = cells(&with_context(None));
        assert_eq!(none.context, "—");
        assert!(none.has_context_bar(), "a dash keeps the empty track");
    }

    #[test]
    fn activity_bar_heights_scale_with_a_floor_of_6_and_min_2px() {
        assert_heights(
            &activity_bars(&[6, 3, 0, 12]).heights,
            &[9.0, 4.5, 2.0, 18.0],
            "scaled to the tallest bar",
        );
        assert_heights(
            &activity_bars(&[1, 3]).heights,
            &[3.0, 9.0],
            "a quiet window still scales to a floor of 6",
        );
    }

    #[test]
    fn quiet_activity_is_flagged() {
        assert!(activity_bars(&[]).quiet);
        assert!(activity_bars(&[0; 10]).quiet);
        assert!(!activity_bars(&[0, 1]).quiet);
        assert_heights(
            &activity_bars(&[0; 10]).heights,
            &[2.0; 10],
            "no bar under 2px",
        );
    }

    #[test]
    fn cost_and_tokens_format() {
        assert_eq!(format_cost(None), "—");
        assert_eq!(format_cost(Some(0.0)), "$0.00", "a known zero is a cost");
        assert_eq!(format_cost(Some(0.46)), "$0.46");
        assert_eq!(format_cost(Some(0.004)), "<$0.01");
        assert_eq!(format_tokens(842), "842");
        assert_eq!(format_tokens(842_000), "842k");
        assert_eq!(format_tokens(3_100_000), "3.1M");
        assert_eq!(format_tokens(3_000_000), "3M");
        let mut facts = facts("s1");
        facts.cost_usd = 0.46;
        facts.tokens_in = 3_100_000;
        assert_eq!(
            cost_and_tokens(Some(&facts)),
            ("$0.46".to_owned(), "3.1M".to_owned())
        );
        assert_eq!(cost_and_tokens(None), ("—".to_owned(), "—".to_owned()));
    }

    #[test]
    fn ages_use_the_daemons_format() {
        assert_eq!(format_age(at(0), at(0)), "<1m");
        assert_eq!(format_age(at(0), at(1)), "1m");
        assert_eq!(format_age(at(0), at(-5)), "<1m", "a future stamp reads <1m");
        assert_eq!(format_age(at(0), at(65)), "1h05m");

        let row = row("s1");
        let mut session = session("s1");
        session.started_at = at(-70);
        let mut facts = facts("s1");
        facts.last_activity_at = Some(at(5));
        let (run, last) = run_and_last(&input(&row, &session, Some(&facts)), at(10));
        assert_eq!(run, "1h20m");
        assert_eq!(last, "5m ago");
        let (_, last) = run_and_last(&input(&row, &session, None), at(10));
        assert_eq!(last, "—", "nothing read yet");
    }

    #[test]
    fn an_ended_sessions_run_time_stops_at_its_end() {
        let row = row("s1");
        let ended = |status: SessionStatus, since: Option<DateTime<Utc>>| {
            let mut session = in_status("s1", status);
            session.started_at = at(-70);
            session.status_since = since;
            session
        };
        let stopped = ended(SessionStatus::Stopped, Some(at(-10)));
        let (run, _) = run_and_last(&input(&row, &stopped, None), at(0));
        assert_eq!(run, "1h00m", "the run stops when the session ended");

        let unstamped = ended(SessionStatus::Stopped, None);
        let (run, _) = run_and_last(&input(&row, &unstamped, None), at(0));
        assert_eq!(run, "1h10m", "with no stamp the run goes to now");

        let throttled = ended(SessionStatus::Error, Some(at(-70)));
        let (run, _) = run_and_last(&input(&row, &throttled, None), at(0));
        assert_eq!(run, "<1m", "an error stamped at its start ran no time");

        let working = ended(SessionStatus::Working, Some(at(-10)));
        let (run, _) = run_and_last(&input(&row, &working, None), at(0));
        assert_eq!(run, "1h10m", "a running session keeps counting to now");
    }

    #[test]
    fn summary_second_line_carries_its_age() {
        let row = row("s1");
        let mut session = session("s1");
        session.summary = Some(summary(
            "Refactoring",
            vec![line("Refactoring auth", 6), line("Read the module", -5)],
        ));
        let (first, second) = summary_lines(&input(&row, &session, None), at(10));
        assert_eq!(first, "Refactoring auth");
        assert_eq!(second, Some("15m · Read the module".to_owned()));
        session.summary = Some(summary("Refactoring", vec![line("Only one", 0)]));
        assert_eq!(
            summary_lines(&input(&row, &session, None), at(10)),
            ("Only one".to_owned(), None)
        );
        session.summary = None;
        assert_eq!(
            summary_lines(&input(&row, &session, None), at(10)),
            ("—".to_owned(), None)
        );
    }

    #[test]
    fn workspace_branch_shows_the_other_member_count() {
        let mut session = session("s1");
        assert_eq!(branch_label(&session), "main");
        session.members = vec![member("feat/x"), member("main")];
        assert_eq!(branch_label(&session), "feat/x +1");
        session.members = vec![member("feat/x"), member("main"), member("other")];
        assert_eq!(branch_label(&session), "feat/x +2");
        session.members.clear();
        assert_eq!(branch_label(&session), "—");
    }

    #[test]
    fn nested_rows_are_depth_first_skip_the_main_agent_and_dim_finished() {
        let mut parent = node("subagent:1", AgentKind::Subagent, AgentState::Running);
        parent.name = "look at the parser".to_owned();
        parent.task = "Running Bash · 1m: cargo test".to_owned();
        parent.stuck = Some(StuckReason::ContextHigh);
        let mut child = node("subagent:2", AgentKind::Subagent, AgentState::Finished);
        child.task = "finished · 2 findings".to_owned();
        parent.children = vec![child];
        let tree = vec![parent, node("bg:1", AgentKind::Shell, AgentState::Finished)];
        let rows = nested_rows(&tree, at(3));
        assert_eq!(rows.len(), 3, "no row for the main agent or the session");
        assert_eq!(
            rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
            ["subagent:1", "subagent:2", "bg:1"]
        );
        assert_eq!(
            rows.iter().map(|row| row.depth).collect::<Vec<_>>(),
            [0, 1, 0]
        );
        assert_eq!(rows[0].name, "look at the parser");
        assert_eq!(rows[0].task, "Running Bash · 1m: cargo test");
        assert!(
            rows[0].mono,
            "a task that runs something now is drawn in mono"
        );
        assert!(!rows[1].mono, "a finished result line is not mono");
        assert!(!rows[2].mono, "a node with no task is not mono");
        assert_eq!(rows[0].stuck, Some("⚑ context high".to_owned()));
        assert_eq!(rows[0].age, "3m");
        assert!(!rows[0].dimmed, "a running node is not dimmed");
        assert!(rows[1].dimmed, "a finished node draws dimmed");
        assert!(rows[2].dimmed);
        assert_eq!(nested_rows(&[], at(0)).len(), 0);
    }

    #[test]
    fn a_nested_row_joins_the_subagents_model_and_effort() {
        let spawn = |model: Option<&str>, effort: Option<&str>| {
            let mut agent = node("subagent:1", AgentKind::Subagent, AgentState::Running);
            agent.model = model.map(str::to_owned);
            agent.effort = effort.map(str::to_owned);
            nested_rows(&[agent], at(0))[0].spawn.clone()
        };
        assert_eq!(
            spawn(Some("Opus 5.5"), Some("high")),
            Some("Opus 5.5 · high".to_owned())
        );
        assert_eq!(spawn(Some("Opus 5.5"), None), Some("Opus 5.5".to_owned()));
        assert_eq!(spawn(None, Some("high")), Some("high".to_owned()));
        assert_eq!(spawn(None, None), None);
        assert_eq!(
            spawn(Some(""), Some("")),
            None,
            "an empty value reads as unknown"
        );
    }

    #[test]
    fn queue_chips_follow_waits_order_and_word_permission_as_tool_colon_command() {
        assert_eq!(QUEUE_HINT, "Oldest first");
        let first_row = row("s1");
        let mut first = in_status("s1", SessionStatus::AwaitingInput);
        first.status_since = Some(at(-5));
        first.pending_input = Some(PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "cargo  build".to_owned(),
        });
        let second_row = row("s2");
        let mut second = in_status("s2", SessionStatus::AwaitingInput);
        second.status_since = Some(at(-62));
        let mut second_facts = facts("s2");
        second_facts.issue = Some("RT-444".to_owned());
        let chips = queue_chips(
            &[
                input(&first_row, &first, None),
                input(&second_row, &second, Some(&second_facts)),
            ],
            at(0),
        );
        assert_eq!(
            chips
                .iter()
                .map(|chip| chip.session_id.as_str())
                .collect::<Vec<_>>(),
            ["s1", "s2"],
            "the waits' own order is kept"
        );
        assert_eq!(chips[0].prompt, "Bash: cargo build");
        assert_eq!(chips[0].title, "s1", "no issue key reads as the label");
        assert_eq!(chips[0].age, "5m");
        assert_eq!(chips[1].title, "RT-444");
        assert_eq!(chips[1].age, "1h02m");
    }

    #[test]
    fn header_pills_count_the_groups_in_order() {
        let pills = header_pills(HeaderCounts {
            need_you: 2,
            working: 3,
            idle: 1,
            done: 4,
        });
        assert_eq!(
            pills.map(|pill| (pill.label, pill.count)),
            [("need you", 2), ("working", 3), ("idle", 1), ("done", 4)]
        );
    }

    #[test]
    fn count_label_is_singular_only_for_one() {
        assert_eq!(count_label(0, "commit", "commits"), "commits");
        assert_eq!(count_label(1, "commit", "commits"), "commit");
        assert_eq!(count_label(2, "commit", "commits"), "commits");
        assert_eq!(count_label(0, "issue Done", "issues Done"), "issues Done");
        assert_eq!(count_label(1, "issue Done", "issues Done"), "issue Done");
        assert_eq!(count_label(2, "issue Done", "issues Done"), "issues Done");
    }

    #[test]
    fn columns_drop_in_order_as_the_view_narrows() {
        let wide = visible_columns(1620.0);
        assert_eq!(
            wide,
            Columns {
                summary: true,
                linear: true,
                activity: true,
                agents: true,
                track: true,
                context: true,
                cost: true
            }
        );
        let trackless = visible_columns(1619.0);
        assert!(!trackless.track);
        assert!(trackless.summary);
        assert!(visible_columns(1470.0).summary);
        let narrow = visible_columns(1469.0);
        assert!(!narrow.track && !narrow.summary);
        assert!(narrow.linear && narrow.activity && narrow.agents);
        assert!(visible_columns(1270.0).linear);
        let narrower = visible_columns(1269.0);
        assert!(!narrower.summary && !narrower.linear);
        assert!(narrower.activity && narrower.agents);
        assert!(visible_columns(1120.0).activity);
        let tight = visible_columns(1119.0);
        assert!(!tight.summary && !tight.linear && !tight.activity);
        assert!(tight.agents);
        assert!(visible_columns(1020.0).agents);
        let minimal = visible_columns(1019.0);
        assert!(!minimal.summary && !minimal.linear && !minimal.activity && !minimal.agents);
        assert!(minimal.context && minimal.cost);
        assert!(visible_columns(850.0).context);
        let contextless = visible_columns(849.0);
        assert!(!contextless.agents && !contextless.context);
        assert!(contextless.cost);
        assert!(visible_columns(760.0).cost);
        let bare = visible_columns(759.0);
        assert!(!bare.context && !bare.cost);
    }

    #[test]
    fn row_cells_fill_every_column_and_nest_under_working_rows_and_open_drawers() {
        let row = row("s1");
        let mut session = in_status("s1", SessionStatus::Working);
        session.started_at = at(-70);
        session.status_since = Some(at(-2));
        let mut facts = with_now("running_tool", "Running Bash · 1m: cargo test");
        facts.context_percent = Some(85);
        facts.cost_usd = 0.46;
        facts.tokens_in = 3_100_000;
        facts.activity = vec![6, 0, 12];
        facts.stuck = vec![StuckReason::ContextHigh];
        facts.issue = Some("RT-444".to_owned());
        facts.last_activity_at = Some(at(-5));
        facts.agents = vec![node("subagent:1", AgentKind::Subagent, AgentState::Running)];
        let cells = row_cells(
            &input(&row, &session, Some(&facts)),
            GroupKind::Working,
            at(0),
        );
        assert_eq!(cells.branch, "main");
        assert_eq!(cells.issue, "RT-444");
        assert_eq!(cells.state_word, "Working");
        assert_eq!(cells.age.as_deref(), Some("2m"));
        assert_eq!(cells.stuck, ["⚑ context high"]);
        assert_eq!(cells.now, "Running Bash · 1m: cargo test");
        assert_eq!(cells.agents, "1 sub (1 live)");
        assert_eq!((cells.context.as_str(), cells.context_hot), ("85%", true));
        assert_eq!(cells.context_percent, Some(85));
        assert_heights(&cells.activity, &[9.0, 2.0, 18.0], "the facts' window");
        assert_eq!(
            (cells.run.as_str(), cells.last.as_str()),
            ("1h10m", "5m ago")
        );
        assert_eq!(
            (cells.cost.as_str(), cells.tokens.as_str()),
            ("$0.46", "3.1M")
        );
        assert!(!cells.asking);
        assert_eq!(cells.nested.len(), 1, "a Working row nests its agents");

        let idle = session_with_facts_in(GroupKind::Idle, &facts);
        assert_eq!(idle.nested.len(), 0, "a closed drawer's row nests nothing");
        let idle_open = session_with_drawer_in(GroupKind::Idle, &facts, true);
        assert_eq!(idle_open.nested.len(), 1, "an open drawer nests its agents");
        let asking = session_with_facts_in(GroupKind::NeedsYou, &facts);
        assert!(asking.asking, "a Needs you row is washed");
    }

    fn session_with_facts_in(kind: GroupKind, facts: &SessionFacts) -> RowCells {
        session_with_drawer_in(kind, facts, false)
    }

    fn session_with_drawer_in(
        kind: GroupKind,
        facts: &SessionFacts,
        drawer_open: bool,
    ) -> RowCells {
        let row = row("s1");
        let session = session("s1");
        row_cells(
            &RowInput {
                drawer_open,
                ..input(&row, &session, Some(facts))
            },
            kind,
            at(0),
        )
    }

    #[test]
    fn row_cells_without_facts_read_dashes_and_quiet_bars() {
        let row = row("s1");
        let session = in_status("s1", SessionStatus::Working);
        let cells = row_cells(&input(&row, &session, None), GroupKind::Working, at(0));
        assert_eq!(cells.context, "—");
        assert_eq!(cells.agents, "—");
        assert_eq!((cells.cost.as_str(), cells.tokens.as_str()), ("—", "—"));
        assert_eq!(cells.issue, "—");
        assert_eq!(cells.age, None);
        assert_eq!(cells.now, "Thinking");
        assert!(cells.activity_quiet);
        assert_heights(&cells.activity, &[2.0; 10], "ten quiet bars");
        assert_eq!(cells.nested.len(), 0);
    }

    #[test]
    fn header_figures_hide_until_known() {
        let mut store = FactsStore::default();
        assert_eq!(header_figures(&store, at(0)), None);
        store.apply(&protocol::DaemonMessage::DashboardFacts {
            facts: Vec::new(),
            totals: protocol::DayTotals {
                cost_usd: 1.5,
                tokens: 1_000,
                ..protocol::DayTotals::default()
            },
            linear_synced_at: None,
        });
        let unsynced = header_figures(&store, at(0)).expect("measured figures are known");
        assert_eq!(
            unsynced.issues_done, None,
            "no count and no Linear sync: the issues figure stays hidden"
        );
        assert_eq!(unsynced.cost, "$1.50");

        store.apply(&protocol::DaemonMessage::DashboardFacts {
            facts: Vec::new(),
            totals: protocol::DayTotals {
                cost_usd: 1.5,
                tokens: 1_000,
                issues_done: 2,
                ..protocol::DayTotals::default()
            },
            linear_synced_at: None,
        });
        let counted = header_figures(&store, at(0)).expect("measured figures are known");
        assert_eq!(
            counted.issues_done,
            Some(2),
            "a count Linear confirmed when it was recorded shows without a sync"
        );

        store.apply(&protocol::DaemonMessage::DashboardFacts {
            facts: Vec::new(),
            totals: protocol::DayTotals {
                cost_usd: 4.1,
                tokens: 8_600_000,
                commits: 14,
                issues_done: 5,
                releases: vec![protocol::ReleaseProgress {
                    name: "vNext".to_owned(),
                    done: 11,
                    total: 22,
                }],
            },
            linear_synced_at: Some(at(-1)),
        });
        let figures = header_figures(&store, at(0)).expect("known figures");
        assert_eq!(figures.cost, "$4.10");
        assert_eq!(figures.tokens, "8.6M");
        assert_eq!(
            (figures.commits, figures.issues_done),
            (14, Some(5)),
            "the issues figure shows once Linear has synced"
        );
        assert_eq!(figures.releases[0].name, "vNext");
        assert!((figures.releases[0].share - 0.5).abs() < 1e-9);
        assert_eq!(figures.synced.as_deref(), Some("Linear · 1m ago"));
    }

    #[test]
    fn agent_glyphs_follow_the_nodes_state() {
        use crate::status_glyph::Shape;
        let shapes = [
            AgentState::Running,
            AgentState::Queued,
            AgentState::Finished,
            AgentState::Failed,
            AgentState::Unknown,
        ]
        .map(|state| agent_glyph(state, &UiTheme::CONTRAST).shape);
        assert_eq!(
            shapes,
            [
                Shape::Working,
                Shape::Spawning,
                Shape::Stopped,
                Shape::Error,
                Shape::Idle
            ]
        );
    }

    #[test]
    fn a_single_question_offers_its_options_hinted_1_to_n() {
        let session = asking(PendingInput::Question {
            questions: vec![question("Which branch?", &["main", "dev"], false)],
        });
        let block = block_of(&session, None);
        assert_eq!(block.label, "Question ·");
        assert_eq!(block.text, "Which branch?");
        assert_eq!(block.command, None);
        assert_eq!(block.since, Some(at(-3)));
        assert_eq!(
            buttons(&block),
            [
                ("main", Some("1"), PromptChoice::Option { index: 0 }),
                ("dev", Some("2"), PromptChoice::Option { index: 1 }),
            ]
        );
    }

    #[test]
    fn an_options_description_rides_on_its_choice() {
        let mut described = question("Which branch?", &["main", "dev"], false);
        described.option_descriptions = vec!["The release branch.".to_owned(), String::new()];
        let session = asking(PendingInput::Question {
            questions: vec![described],
        });
        let block = block_of(&session, None);
        let descriptions: Vec<Option<&str>> = block
            .choices
            .iter()
            .map(|choice| choice.description.as_deref())
            .collect();
        assert_eq!(
            descriptions,
            [Some("The release branch."), None],
            "an empty description is none"
        );
        let permission = block_of(&asking(bash("ls")), None);
        assert!(
            permission
                .choices
                .iter()
                .all(|choice| choice.description.is_none()),
            "a permission's choices carry none: {permission:?}"
        );
    }

    #[test]
    fn a_multi_select_or_several_questions_offer_no_buttons() {
        let multi = asking(PendingInput::Question {
            questions: vec![question("Which crates?", &["a", "b"], true)],
        });
        let block = block_of(&multi, None);
        assert_eq!(block.label, "Question ·");
        assert!(block.choices.is_empty(), "a multi-select: {block:?}");
        let several = asking(PendingInput::Question {
            questions: vec![
                question("First?", &["a", "b"], false),
                question("Second?", &["c"], false),
            ],
        });
        assert_eq!(block_of(&several, None).choices.len(), 0);
        let no_options = asking(PendingInput::Question {
            questions: vec![question("Anything?", &[], false)],
        });
        assert_eq!(block_of(&no_options, None).choices.len(), 0);
    }

    #[test]
    fn a_preview_question_offers_no_buttons_or_typed_box() {
        let preview = asking(PendingInput::Question {
            questions: vec![protocol::PendingQuestion {
                preview: true,
                ..question("Which shape?", &["a", "b"], false)
            }],
        });
        let block = block_of(&preview, None);
        assert_eq!(block.label, "Question ·");
        assert!(block.choices.is_empty(), "a preview question: {block:?}");
        assert_eq!(block.typed, None, "ask_block offers no box at all");
        assert_eq!(typed(&block), None, "and none is drawn");
    }

    #[test]
    fn a_permission_without_a_held_card_offers_allow_and_deny_unhinted() {
        let session = asking(bash("  gh pr merge 118 --squash  "));
        let block = block_of(&session, None);
        assert_eq!(block.label, "Permission ·");
        assert_eq!(block.text, "Allow Bash?");
        assert_eq!(block.command.as_deref(), Some("gh pr merge 118 --squash"));
        assert_eq!(
            buttons(&block),
            [
                ("Allow", None, PromptChoice::Allow),
                ("Deny", None, PromptChoice::Deny),
            ],
            "no Always allow and no key hint without the dialog's card"
        );
        let blank = asking(bash("  "));
        assert_eq!(block_of(&blank, None).command, None);
    }

    #[test]
    fn a_permission_with_a_held_card_follows_the_daemons_rules() {
        let session = asking(bash("cargo build"));
        let mut three = permission_card(&[
            (1, "Yes"),
            (2, "Yes, and don't ask again for cargo build"),
            (3, "No"),
        ]);
        three.always_allow_tip = Some("cargo build".to_owned());
        assert_eq!(
            buttons(&block_of(&session, Some(&three))),
            [
                ("Allow", Some("1"), PromptChoice::Allow),
                ("Always allow", Some("2"), PromptChoice::AllowAlways),
                ("Deny", Some("3"), PromptChoice::Deny),
            ]
        );
        let two = permission_card(&[(1, "Yes"), (2, "No")]);
        assert_eq!(
            buttons(&block_of(&session, Some(&two))),
            [
                ("Allow", Some("1"), PromptChoice::Allow),
                ("Deny", Some("2"), PromptChoice::Deny),
            ],
            "a dialog with no don't-ask-again choice offers no Always allow"
        );
        let mut question_card = permission_card(&[(1, "Yes")]);
        question_card.kind = ChatPromptKind::Question;
        assert_eq!(
            buttons(&block_of(&session, Some(&question_card))),
            [
                ("Allow", None, PromptChoice::Allow),
                ("Deny", None, PromptChoice::Deny),
            ],
            "a held card of another kind counts as none"
        );
    }

    #[test]
    fn always_allow_needs_the_rule_the_screen_reads_as_the_daemon_does() {
        let session = asking(bash("calc.py"));
        let edit = permission_card(&[
            (1, "Yes"),
            (2, "Yes, and switch to accept edits mode"),
            (3, "No"),
        ]);
        assert_eq!(
            buttons(&block_of(&session, Some(&edit))),
            [
                ("Allow", Some("1"), PromptChoice::Allow),
                ("Deny", Some("3"), PromptChoice::Deny),
            ],
            "a \"Yes, and …\" option with no rule read is not Always allow"
        );
        let mut tell = permission_card(&[
            (1, "Yes, and tell Claude what to do next"),
            (2, "Yes, and don\u{2019}t ask again for: python *"),
            (3, "No"),
        ]);
        tell.always_allow_tip = Some("python *".to_owned());
        assert_eq!(
            buttons(&block_of(&session, Some(&tell))),
            [
                ("Always allow", Some("2"), PromptChoice::AllowAlways),
                ("Deny", Some("3"), PromptChoice::Deny),
            ],
            "no plain \"Yes\" offers no Allow, and the rule's option is Always allow"
        );
    }

    #[test]
    fn a_plan_approval_or_other_prompt_shows_its_text_and_go_to_pane_alone() {
        let plan = asking(PendingInput::PlanApproval { plan: None });
        let block = block_of(&plan, None);
        assert_eq!(block.label, "Plan ·");
        assert_eq!(block.choices.len(), 0);
        let other = asking(PendingInput::Other {
            message: "Pick a server".to_owned(),
        });
        let block = block_of(&other, None);
        assert_eq!(block.label, "Waiting ·");
        assert_eq!(block.text, "Pick a server");
        assert_eq!(block.choices.len(), 0);
        assert_eq!(GO_TO_PANE, "Go to pane");
    }

    #[test]
    fn no_ask_block_without_a_prompt_a_wait_or_buttons_without_a_stamp() {
        let row = row("s1");
        let mut waiting = in_status("s1", SessionStatus::AwaitingInput);
        assert_eq!(ask_block(&input(&row, &waiting, None)), None, "no prompt");
        let mut idle = asking(bash("ls"));
        idle.status = SessionStatus::Idle;
        assert_eq!(ask_block(&input(&row, &idle, None)), None, "not waiting");
        waiting.pending_input = Some(bash("ls"));
        let block = ask_block(&input(&row, &waiting, None)).expect("an ask block");
        assert!(
            block.choices.is_empty(),
            "no answer can be sent without the status stamp"
        );
    }

    #[test]
    fn only_a_needs_you_row_carries_its_ask_block() {
        let row = row("s1");
        let session = asking(bash("ls"));
        let waiting = row_cells(&input(&row, &session, None), GroupKind::NeedsYou, at(0));
        assert!(waiting.ask.is_some());
        let elsewhere = row_cells(&input(&row, &session, None), GroupKind::Idle, at(0));
        assert_eq!(elsewhere.ask, None);
    }

    fn work_file(path: &str, status: &str, added: u32, deleted: u32) -> protocol::WorkFile {
        protocol::WorkFile {
            path: path.to_owned(),
            status: status.to_owned(),
            added,
            deleted,
        }
    }

    #[test]
    fn the_work_header_sums_the_files_received_and_counts_them_all() {
        let work = RecentWork {
            files: vec![work_file("a.rs", "M", 160, 7), work_file("b.rs", "A", 5, 0)],
            files_total: 4,
            ..RecentWork::default()
        };
        assert_eq!(work_header(&work).as_deref(), Some("4 changed +165 −7"));
    }

    #[test]
    fn a_clean_tree_heads_its_work_with_what_landed() {
        let mut work = RecentWork {
            landed: Some(protocol::WorkTotals {
                files: 7,
                added: 212,
                deleted: 48,
            }),
            ..RecentWork::default()
        };
        assert_eq!(
            work_header(&work).as_deref(),
            Some("7 files · +212 −48 landed")
        );
        work.landed = Some(protocol::WorkTotals {
            files: 1,
            added: 2,
            deleted: 0,
        });
        assert_eq!(work_header(&work).as_deref(), Some("1 file · +2 −0 landed"));
        assert_eq!(work_header(&RecentWork::default()), None, "nothing yet");
    }

    #[test]
    fn summary_windows_split_at_5_15_and_30_minutes() {
        let now = at(60);
        let windows: Vec<&str> = [60, 56, 55, 46, 45, 31, 30, 0, 61]
            .into_iter()
            .map(|minute| summary_window(at(minute), now))
            .collect();
        assert_eq!(
            windows,
            [
                "now", "now", "5–15m", "5–15m", "15–30m", "15–30m", "30m+", "30m+", "now"
            ]
        );
    }

    #[test]
    fn summary_lines_read_their_window_source_and_age() {
        let mut template = line("Read the design", 40);
        template.source = SummarySource::Template;
        let mut unknown = line("Older", 0);
        unknown.source = SummarySource::Unknown;
        let detail = DrawerDetail {
            lines: vec![line("Wired it", 57), template, unknown],
            prompt: Some("  Build\n the   drawer ".to_owned()),
            work: RecentWork::default(),
            ..DrawerDetail::default()
        };
        let cells = drawer_cells("s1", Some(&detail), None, false, at(60));
        let read: Vec<(&str, &str, &str)> = cells
            .summary
            .iter()
            .map(|line| (line.window, line.text.as_str(), line.meta.as_str()))
            .collect();
        assert_eq!(
            read,
            vec![
                ("now", "Wired it", "model, 3m ago"),
                ("15–30m", "Read the design", "template, 20m ago"),
                ("30m+", "Older", "1h00m ago"),
            ]
        );
        assert_eq!(cells.prompt.as_deref(), Some("Build the drawer"));
        assert!(cells.loaded);
        assert!(!cells.open_diff);
        assert_eq!(cells.work, Vec::<String>::new());
    }

    #[test]
    fn work_lines_list_commits_issues_files_then_the_pull_request() {
        let work = RecentWork {
            commits: vec![protocol::WorkCommit {
                sha: "abc1234567".to_owned(),
                short_sha: "abc1234".to_owned(),
                subject: "Add it".to_owned(),
                at: at(55),
            }],
            issues_done: vec![protocol::WorkIssue {
                key: "RT-1".to_owned(),
                title: "Ship it".to_owned(),
            }],
            files: vec![work_file("src/a.rs", "D", 0, 9)],
            files_total: 1,
            landed: None,
            pull_request: Some(WorkPullRequest {
                number: 118,
                state: PullRequestState::Merged,
                checks: PullRequestChecks::Failed,
            }),
        };
        assert_eq!(
            work_lines(&work, at(60)),
            vec![
                "abc1234 Add it · 5m ago",
                "→ Done · Ship it",
                "D src/a.rs +0 −9",
                "PR #118 · merged",
            ]
        );
        let open = |checks| {
            pull_request_line(&WorkPullRequest {
                number: 7,
                state: PullRequestState::Open,
                checks,
            })
        };
        assert_eq!(open(PullRequestChecks::Passed), "PR #7 · checks passed");
        assert_eq!(open(PullRequestChecks::Failed), "PR #7 · checks failed");
        assert_eq!(open(PullRequestChecks::Pending), "PR #7 · checks running");
        assert_eq!(open(PullRequestChecks::None), "PR #7 · open");
    }

    #[test]
    fn a_drawer_before_its_answer_reads_unloaded_and_words_its_error() {
        let cells = drawer_cells("s1", None, Some("unknown session: s1"), true, at(0));
        assert!(!cells.loaded);
        assert!(cells.ended);
        assert_eq!(cells.summary, Vec::<DrawerLine>::new());
        assert_eq!(
            cells.error.as_deref(),
            Some("Couldn't load the session's detail: unknown session: s1")
        );
    }

    /// The facts of a session naming `issue` with 3.1M input tokens.
    fn issue_facts(issue: Option<&str>) -> SessionFacts {
        serde_json::from_value(json!({
            "session_id": "s1",
            "now": { "kind": "unknown", "text": "" },
            "tokens_in": 3_100_000,
            "issue": issue,
        }))
        .expect("facts fixture")
    }

    /// A detail of a session that started at `started` in one worktree.
    fn started_detail(started: DateTime<Utc>) -> DrawerDetail {
        DrawerDetail {
            started_at: Some(started),
            worktrees: vec!["D:/src/r1.wt/rt-444-settings-height".to_owned()],
            ..DrawerDetail::default()
        }
    }

    /// The card the cache gives RT-444 from `copy`, on a host with a key
    /// when `key_configured`.
    fn rt_444_card(copy: Option<&protocol::LinearIssue>, key_configured: bool) -> Card {
        let lookup = crate::linear_card::Lookup {
            identifier: "RT-444",
            web_url: "https://linear.app/acme/issue/RT-444",
            key_configured,
            in_flight: false,
        };
        crate::linear_card::card(copy, &lookup, at(60))
    }

    /// What `started_line` should read for `at`, in this machine's zone.
    fn local_time(at: DateTime<Utc>, format: &str) -> String {
        format!("Started {}", at.with_timezone(&Local).format(format))
    }

    #[test]
    fn a_drawer_builds_its_linear_column_from_the_cached_issue() {
        let copy: protocol::LinearIssue = serde_json::from_value(json!({
            "identifier": "RT-444",
            "title": "Settings height",
            "url": "https://linear.app/acme/issue/RT-444/settings-height",
            "state": { "name": "In Progress", "kind": "started", "color": "#f2c94c" },
            "project": "Settings",
            "releases": ["v0.20", "v0.21"],
            "fetched_at": at(59),
        }))
        .expect("issue fixture");
        let card = rt_444_card(Some(&copy), true);
        let facts = issue_facts(Some("RT-444"));
        let detail = started_detail(at(0));
        let column = drawer_linear(Some(&card), Some(&facts), Some(&detail), at(60));
        assert_eq!(column.key.as_deref(), Some("RT-444"));
        assert_eq!(column.state.as_deref(), Some("In Progress"));
        assert_eq!(column.state_color, Some(0x00f2_c94c));
        assert_eq!(column.title.as_deref(), Some("Settings height"));
        assert_eq!(column.project.as_deref(), Some("Settings · v0.20, v0.21"));
        assert_eq!(column.notice, None);
        assert_eq!(
            column.open_url.as_deref(),
            Some("https://linear.app/acme/issue/RT-444/settings-height"),
            "the copy's own address"
        );
        assert_eq!(column.open_label().as_deref(), Some("Open RT-444"));
        assert_eq!(
            column.worktrees,
            vec!["D:/src/r1.wt/rt-444-settings-height"]
        );
        assert_eq!(column.tokens, "Tokens 3.1M");
        let expected = if at(0).with_timezone(&Local).date_naive()
            == at(60).with_timezone(&Local).date_naive()
        {
            local_time(at(0), "%H:%M")
        } else {
            local_time(at(0), "%b %-d %H:%M")
        };
        assert_eq!(column.started.as_deref(), Some(expected.as_str()));

        let bare: protocol::LinearIssue = serde_json::from_value(json!({
            "identifier": "RT-444", "title": "Settings height",
            "url": "https://linear.app/acme/issue/RT-444", "fetched_at": at(59),
        }))
        .expect("bare issue fixture");
        let card = rt_444_card(Some(&bare), true);
        let column = drawer_linear(Some(&card), Some(&facts), Some(&detail), at(60));
        assert_eq!(column.project, None, "no project and no release: no line");
        assert_eq!(column.state, None);
    }

    #[test]
    fn a_drawer_without_a_copy_shows_the_bare_key() {
        let card = rt_444_card(None, true);
        let facts = issue_facts(Some("RT-444"));
        let column = drawer_linear(Some(&card), Some(&facts), None, at(60));
        assert_eq!(column.key.as_deref(), Some("RT-444"), "the key alone");
        assert_eq!(
            (column.state, column.title, column.project, column.notice),
            (None, None, None, None),
            "no copy, nothing but the key"
        );
        assert_eq!(
            column.open_url.as_deref(),
            Some("https://linear.app/acme/issue/RT-444"),
            "the address the key was looked up with"
        );
        assert_eq!(column.worktrees, Vec::<String>::new(), "no detail yet");
        assert_eq!(column.started, None, "no detail yet");
    }

    #[test]
    fn a_drawer_without_a_key_shows_the_no_key_notice() {
        let copy = serde_json::from_value::<protocol::LinearIssue>(json!({
            "identifier": "RT-444", "title": "Settings height",
            "url": "https://linear.app/acme/issue/RT-444", "fetched_at": at(59),
        }))
        .expect("issue fixture");
        let card = rt_444_card(Some(&copy), false);
        let facts = issue_facts(Some("RT-444"));
        let column = drawer_linear(Some(&card), Some(&facts), None, at(60));
        assert_eq!(column.key.as_deref(), Some("RT-444"));
        assert_eq!(column.notice.as_deref(), Some(crate::linear_card::NO_KEY));
        assert_eq!(column.title, None, "a host with no key shows no copy");
        assert_eq!(column.open_label().as_deref(), Some("Open RT-444"));
    }

    #[test]
    fn a_host_with_linear_off_draws_no_linear_details() {
        assert_eq!(
            drawer_linear_state(false, Some(false), true),
            DrawerLinearState::Off,
            "a key saved on the host does not matter: its daemon emptied the context"
        );
        assert_eq!(
            drawer_linear_state(false, None, true),
            DrawerLinearState::Off,
            "off before its context arrived"
        );
    }

    #[test]
    fn a_host_whose_context_has_not_arrived_is_connecting() {
        assert_eq!(
            drawer_linear_state(true, None, true),
            DrawerLinearState::Connecting,
            "Linear links offered, the context still to come"
        );
    }

    #[test]
    fn a_host_without_linear_links_draws_nothing() {
        assert_eq!(
            drawer_linear_state(true, None, false),
            DrawerLinearState::Unsupported
        );
    }

    #[test]
    fn a_host_that_reports_no_key_shows_the_no_key_notice() {
        assert_eq!(
            drawer_linear_state(true, Some(false), true),
            DrawerLinearState::NoKey
        );
    }

    #[test]
    fn a_host_with_a_key_is_ready() {
        assert_eq!(
            drawer_linear_state(true, Some(true), true),
            DrawerLinearState::Ready
        );
        assert_eq!(
            drawer_linear_state(true, Some(true), false),
            DrawerLinearState::Ready,
            "an arrived context wins over a connection listing no links"
        );
    }

    #[test]
    fn a_connecting_card_keeps_a_connecting_notice() {
        let lookup = crate::linear_card::Lookup {
            identifier: "RT-444",
            web_url: "",
            key_configured: false,
            in_flight: false,
        };
        let card = crate::linear_card::card(None, &lookup, at(60)).connecting();
        let column = drawer_linear(Some(&card), None, None, at(60));
        assert_eq!(
            column.notice.as_deref(),
            Some(crate::linear_card::CONNECTING)
        );
        assert_eq!(column.key.as_deref(), Some("RT-444"), "the key shows");
        assert_eq!(column.title, None, "no copy yet");
        assert_eq!(column.open_label(), None, "no address to open yet");
    }

    #[test]
    fn a_drawer_without_an_issue_says_no_linear_issue() {
        let facts = issue_facts(None);
        let detail = started_detail(at(0));
        let column = drawer_linear(None, Some(&facts), Some(&detail), at(60 * 48));
        assert_eq!(column.key, None, "no issue");
        assert_eq!(column.open_label(), None, "no Open button");
        assert_eq!(column.open_url, None);
        assert_eq!(
            column.worktrees,
            vec!["D:/src/r1.wt/rt-444-settings-height"]
        );
        assert_eq!(column.tokens, "Tokens 3.1M");
        assert_eq!(
            column.started.as_deref(),
            Some(local_time(at(0), "%b %-d %H:%M").as_str()),
            "two days ago: the date before the time"
        );
        let unknown = drawer_linear(None, None, None, at(0));
        assert_eq!(unknown.tokens, "Tokens —", "no facts: a dash");
        assert_eq!(
            middle_ellipsis("D:/src/rustling-tulip.wt/rt-734-drawer-linear", 20),
            "D:/src/ru…wer-linear"
        );
        assert_eq!(middle_ellipsis("D:/src/r1", 20), "D:/src/r1");
    }

    #[test]
    fn a_workspace_files_diff_target_is_its_member_without_the_prefix() {
        let single = [member("main")];
        let (found, path) = diff_target(&single, "src/a.rs").expect("the one member");
        assert_eq!((found.repo_id.as_str(), path.as_str()), (REPO, "src/a.rs"));

        let mut other = member("dev");
        other.repo_id = "r2".to_owned();
        other.repo_name = "two".to_owned();
        let workspace = [member("main"), other];
        let (found, path) = diff_target(&workspace, "two/src/b.rs").expect("the second member");
        assert_eq!((found.repo_id.as_str(), path.as_str()), ("r2", "src/b.rs"));
        assert!(diff_target(&workspace, "nine/src/c.rs").is_none());
        assert!(diff_target(&[], "src/a.rs").is_none());
    }
}
