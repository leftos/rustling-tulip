//! The chat's reading of a session's rendered screen: the input box's state
//! and the prompt a dialog shows, as the session's agent plugin reads them,
//! and the keys that answer that prompt.
//!
//! The plugin parses the rows ([`agent_api::AgentPlugin::read_chat_screen`])
//! and builds the recipes ([`agent_api::AgentPlugin::answer_recipe`]); this
//! module hands it the grid's rows and gives each prompt the identity its id
//! is minted from, so a prompt keeps its id while only its cursor or a typed
//! field changes.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use agent_api::{
    ActivityRow, AnswerRecipe, AnswerRefusal, CompactionRow, DraftReading, QueueReading,
    ScreenExpect, ScreenWork, ViewGoal, ViewReading, ViewRefusal, ViewStep,
};
use protocol::{
    AgentId, ChatAnswerKind, ChatEntry, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState,
};

use super::Screen;
use crate::osc_title::agent_title_text;

/// What `screen` shows the chat, as `agent`'s plugin reads it; `None` for an
/// agent with no registered plugin or one whose screen the chat does not
/// mirror.
#[must_use]
pub fn read(agent: &AgentId, screen: &Screen) -> Option<ChatScreen> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no chat reading",
            agent.0
        );
        return None;
    };
    plugin.read_chat_screen_styled(&screen.rows(), &screen.dim_rows())
}

/// The keys that give `answer` to `prompt`, as `agent`'s plugin types them.
///
/// # Errors
///
/// Why the plugin has no recipe for this answer to this prompt;
/// [`AnswerRefusal::Unsupported`] for an agent with no registered plugin.
pub fn recipe_for(
    agent: &AgentId,
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::warn!(
            "no agent plugin `{}` is registered; refusing the answer",
            agent.0
        );
        return Err(AnswerRefusal::Unsupported);
    };
    plugin.answer_recipe(prompt, answer)
}

/// The keys that clear the prompt box holding `draft`, as `agent`'s plugin
/// types them.
///
/// # Errors
///
/// Why the plugin has no recipe that clears this draft;
/// [`AnswerRefusal::Unsupported`] for an agent with no registered plugin.
pub fn clear_recipe_for(
    agent: &AgentId,
    draft: &DraftReading,
) -> Result<AnswerRecipe, AnswerRefusal> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::warn!(
            "no agent plugin `{}` is registered; refusing the draft's clear",
            agent.0
        );
        return Err(AnswerRefusal::Unsupported);
    };
    plugin.clear_draft_recipe(draft)
}

/// Which conversation `screen` shows and where its keys go, as `agent`'s
/// plugin reads it; `None` for an agent with no registered plugin or one
/// whose views the daemon does not switch. Under a dialog with no agents
/// panel, an agent in view whose label is the session's own name, the one
/// the agent's terminal title shows, is no agent: the main view is.
#[must_use]
pub fn read_view(agent: &AgentId, screen: &Screen) -> Option<ViewReading> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no view reading",
            agent.0
        );
        return None;
    };
    let mut reading = plugin.read_view_styled(&screen.rows(), &screen.dim_rows())?;
    let title = screen.title();
    let session_name = title
        .as_deref()
        .and_then(|title| agent_title_text(title, &plugin.descriptor().title));
    // Only a main-view dialog's rule is read as an agent with no agents
    // panel to say so, the plugin's own test for the session's name there.
    let main_dialog = reading.dialog && reading.panel.is_empty();
    if main_dialog
        && session_name
            .is_some_and(|name| reading.agent_in_view.as_deref().map(str::trim) == Some(name))
    {
        reading.agent_in_view = None;
    }
    Some(reading)
}

/// The draft in `screen`'s prompt box, as `agent`'s plugin reads it; `None`
/// for an agent with no registered plugin, or one whose box holds no draft.
#[must_use]
pub fn read_draft(agent: &AgentId, screen: &Screen) -> Option<DraftReading> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no draft reading",
            agent.0
        );
        return None;
    };
    plugin.read_draft(&screen.rows(), &screen.dim_rows())
}

/// The running work `screen` counts, as `agent`'s plugin reads it; `None`
/// for an agent with no registered plugin, one whose screen is not counted,
/// or a frame that shows no count.
#[must_use]
pub fn read_work(agent: &AgentId, screen: &Screen) -> Option<ScreenWork> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no work count",
            agent.0
        );
        return None;
    };
    plugin.read_work(&screen.rows())
}

/// What `screen` says of a running compaction, as `agent`'s plugin reads
/// it; `None` for an agent with no registered plugin, one whose screen does
/// not tell, or a frame that does not say.
#[must_use]
pub fn read_compaction(agent: &AgentId, screen: &Screen) -> Option<CompactionRow> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen tells no compaction",
            agent.0
        );
        return None;
    };
    plugin.read_compaction(&screen.rows())
}

/// What `screen` says the agent is doing, as `agent`'s plugin reads it;
/// `None` for an agent with no registered plugin, one whose screen does not
/// tell, or a frame that does not say.
#[must_use]
pub fn read_activity(agent: &AgentId, screen: &Screen) -> Option<ActivityRow> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen tells no activity",
            agent.0
        );
        return None;
    };
    plugin.read_activity(&screen.rows())
}

/// Whether `text`, sent to `agent`, is the command that has it compact the
/// conversation, as its plugin says; false for an agent with no registered
/// plugin.
#[must_use]
pub fn is_compaction_command(agent: &AgentId, text: &str) -> bool {
    agent_registry::plugin(agent).is_some_and(|plugin| plugin.is_compaction_command(text))
}

/// The command that started the compaction `screen` shows running, as
/// `agent`'s plugin reads it; `None` for an agent with no registered plugin,
/// one whose screen does not tell, or a compaction no command started.
#[must_use]
pub fn read_compaction_command(agent: &AgentId, screen: &Screen) -> Option<String> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen tells no compaction's command",
            agent.0
        );
        return None;
    };
    plugin.read_compaction_command(&screen.rows(), &screen.filled_rows())
}

/// The queue of messages waiting for the agent that `screen` shows, as
/// `agent`'s plugin reads it; `None` for an agent with no registered plugin,
/// one whose screen shows no queue, or a frame that cannot say.
#[must_use]
pub fn read_queue(agent: &AgentId, screen: &Screen) -> Option<QueueReading> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no queue reading",
            agent.0
        );
        return None;
    };
    plugin.read_queue(&screen.rows(), &screen.dim_rows(), &screen.filled_rows())
}

/// The cards for work `screen` shows running before the transcript holds
/// it, as `agent`'s plugin reads them, in screen order; none for an agent
/// with no registered plugin or one whose screen shows no such work.
#[must_use]
pub fn read_live_cards(agent: &AgentId, screen: &Screen) -> Vec<ChatEntry> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no live cards",
            agent.0
        );
        return Vec::new();
    };
    plugin.read_live_cards(&screen.rows())
}

/// The text of the lowest reply `screen` shows whole that the agent sends no
/// live line for, as `agent`'s plugin reads it; `None` for an agent with no
/// registered plugin or a screen that shows none.
#[must_use]
pub fn read_narrated_reply(agent: &AgentId, screen: &Screen) -> Option<String> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::debug!(
            "no agent plugin `{}` is registered; its screen has no narrated reply",
            agent.0
        );
        return None;
    };
    plugin.read_narrated_reply(&screen.rows())
}

/// The one key that moves `agent`'s screen, read as `reading`, towards
/// `goal`; [`ViewRefusal::Unsupported`] for an agent with no registered
/// plugin.
#[must_use]
pub fn next_view_key(agent: &AgentId, goal: ViewGoal, reading: &ViewReading) -> ViewStep {
    let Some(plugin) = agent_registry::plugin(agent) else {
        tracing::warn!(
            "no agent plugin `{}` is registered; refusing the view switch",
            agent.0
        );
        return ViewStep::Refuse(ViewRefusal::Unsupported);
    };
    plugin.next_view_key(goal, reading)
}

/// What makes `prompt` the same prompt across readings: its kind, subject,
/// body, its options' numbers in order and its question tabs' labels. The
/// cursor, which option is selected, the options' labels (a field being
/// typed into) and the id are left out. An overlay's body counts only up to
/// its first blank line, so a side question keeps one identity while its
/// answer arrives, scrolls or re-wraps. Stable within one process only.
#[must_use]
pub fn prompt_identity(prompt: &ChatPrompt) -> u64 {
    let mut hasher = DefaultHasher::new();
    std::mem::discriminant(&prompt.kind).hash(&mut hasher);
    prompt.subject.hash(&mut hasher);
    let body = if prompt.kind == ChatPromptKind::Overlay {
        prompt
            .body
            .split_once("\n\n")
            .map_or(prompt.body.as_str(), |(first, _)| first)
    } else {
        prompt.body.as_str()
    };
    body.hash(&mut hasher);
    for option in &prompt.options {
        option.number.hash(&mut hasher);
    }
    for tab in &prompt.questions {
        tab.label.hash(&mut hasher);
    }
    hasher.finish()
}

/// Whether `now` is the reading `expect` waits for, the step having been
/// typed on `before`. With no chat reading of the screen now, only
/// [`ScreenExpect::Any`] holds.
#[must_use]
pub fn expect_holds(
    expect: &ScreenExpect,
    before: Option<&ChatScreen>,
    now: Option<&ChatScreen>,
) -> bool {
    let identity = |screen: Option<&ChatScreen>| {
        screen
            .and_then(|screen| screen.prompt.as_ref())
            .map(prompt_identity)
    };
    let Some(after) = now else {
        return *expect == ScreenExpect::Any;
    };
    match expect {
        ScreenExpect::DialogGone => {
            after.prompt.is_none() && after.composer != ComposerState::Dialog
        }
        ScreenExpect::SameDialog | ScreenExpect::SameDialogMayStay => {
            identity(before).is_some() && identity(before) == identity(now)
        }
        ScreenExpect::NextPrompt(kind) => {
            after
                .prompt
                .as_ref()
                .is_some_and(|prompt| &prompt.kind == kind)
                && identity(before) != identity(now)
        }
        ScreenExpect::ComposerReady => {
            matches!(
                after.composer,
                ComposerState::Ready | ComposerState::Working | ComposerState::Suggestion { .. }
            )
        }
        ScreenExpect::OptionSelected(number) => after
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.cursor == Some(*number)),
        ScreenExpect::OptionTicked(number, ticked) => after.prompt.as_ref().is_some_and(|prompt| {
            prompt.multi
                && prompt
                    .options
                    .iter()
                    .any(|option| option.number == *number && option.selected == *ticked)
        }),
        ScreenExpect::FieldReads(number, text) => field_reads(after, *number, text),
        ScreenExpect::NoticeAnswered => {
            let notice_holds_text = after.composer == ComposerState::Draft
                && after
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.kind == ChatPromptKind::HeadsUp);
            let held_text = before.is_some_and(|screen| screen.composer == ComposerState::Draft);
            !notice_holds_text || held_text
        }
        ScreenExpect::OptionsShown => after.prompt.as_ref().is_some_and(|prompt| {
            prompt.kind == ChatPromptKind::HeadsUp && !prompt.options.is_empty()
        }),
        ScreenExpect::Any => true,
    }
}

/// Whether the field at `number` reads `text`: the option's label and the
/// rows it wraps onto, with all whitespace removed; on a pick-several
/// question it must be ticked too. A single-choice answer shown again
/// carries a trailing `✔`, so there the text without it reads too. A field
/// that kept older text reads more than the answer, and a field the reader
/// clipped reads less, so neither holds.
fn field_reads(after: &ChatScreen, number: u32, text: &str) -> bool {
    let Some(prompt) = after.prompt.as_ref() else {
        return false;
    };
    let Some(option) = prompt.options.iter().find(|option| option.number == number) else {
        return false;
    };
    if prompt.multi && !option.selected {
        return false;
    }
    let drawn = |label: &str| -> String {
        std::iter::once(label)
            .chain(option.description.as_deref())
            .flat_map(str::chars)
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let typed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let reads = |label: &str| drawn(label) == typed;
    if prompt.multi {
        return reads(&option.label);
    }
    reads(&option.label) || option.label.strip_suffix('✔').is_some_and(reads)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests;
