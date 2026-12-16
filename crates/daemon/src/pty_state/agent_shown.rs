//! What a plain shell's screen says about the agent in it, and the shell's
//! promotion to an agent session.

use super::status::{reads_dialog, shows_agent};
use crate::screen::rules::{self};
use crate::session::{SessionRecord, SessionRegistry, ShownAgent};
use protocol::{AgentId, ComposerState, SessionStatus};
use std::sync::Arc;
use tracing::info;

/// The fields a screen sighting of an agent may change on a shell's record.
#[derive(PartialEq, Eq)]
struct SightingFields {
    agent_in_shell: bool,
    shell_label: Option<String>,
    hook_agent: Option<protocol::AgentId>,
    program_name: Option<String>,
    conversation_id: Option<String>,
    agent_exit_announced: bool,
}

fn sighting_fields(rec: &SessionRecord) -> SightingFields {
    SightingFields {
        agent_in_shell: rec.agent_in_shell,
        shell_label: rec.shell_label.clone(),
        hook_agent: rec.hook_agent.clone(),
        program_name: rec.program_name.clone(),
        conversation_id: rec.conversation_id.clone(),
        agent_exit_announced: rec.agent_exit_announced,
    }
}

/// An agent is running in session `session_id`'s shell: a plain shell is
/// promoted to one running that agent, or a promoted one starts its run
/// again, in one registry update (see
/// [`crate::session::SessionRecord::agent_shown_in_plain_shell`]), and what
/// happened is answered. No conversation is looked for here: the screen path
/// starts its waiter after this, and the hook path needs none, since its
/// `SessionStart` names the conversation.
pub(crate) fn promote_plain_shell(registry: &Arc<SessionRegistry>, session_id: &str) -> ShownAgent {
    let mut shown = ShownAgent::Ignored;
    // A sighting that changes no field (a running agent seen again) is
    // neither broadcast nor written to the sidecar.
    registry.update_if_changed(session_id, |rec| {
        let before = sighting_fields(rec);
        shown = rec.agent_shown_in_plain_shell();
        sighting_fields(rec) != before
    });
    shown
}

/// The screen showed an agent in session `session_id`'s shell for a whole
/// window: a plain shell is promoted to one running that agent, or a promoted
/// one starts its run again, in one registry update (see
/// [`crate::session::SessionRecord::agent_shown_in_plain_shell`]), and its
/// conversation is then looked for from its transcripts. An agent session's
/// record is left to its hooks.
pub(super) fn agent_shown_in_shell(registry: &Arc<SessionRegistry>, session_id: &str) {
    let shown_at = chrono::Utc::now();
    let shown = promote_plain_shell(registry, session_id);
    if shown == ShownAgent::Ignored {
        return;
    }
    info!(
        session_id,
        ?shown,
        "plain shell: the screen shows an agent running in it"
    );
    let previous = match shown {
        ShownAgent::Restarted { previous } => previous,
        _ => None,
    };
    crate::conversations::discovery::watch_promoted_shell(registry, session_id, shown_at, previous);
}

/// How far the agent typed into a session's shell has come, for the chain
/// that holds its first prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentReading {
    /// No screen of the agent's that takes keys yet; `shell_prompt` when the
    /// shell's prompt is on the last row, which is before the agent started
    /// or after it exited.
    Starting { shell_prompt: bool },
    /// A dialog holds the keys: the rules read the screen as waiting for
    /// input, or the composer reads a dialog or an overlay.
    Dialog,
    /// The composer reads ready: the agent's box is empty and takes text.
    Ready,
}

/// How far the agent typed into session `session_id`'s shell has come, read
/// from the record's screen with the screen rules and the composer reading of
/// the record's agent. A record with no screen reads ready once its hooks
/// drive it. A session that is gone, stopped or failed reads as the shell's
/// prompt back, so a chain holding its first prompt drops it.
pub fn agent_reading(registry: &SessionRegistry, session_id: &str) -> AgentReading {
    let ended = AgentReading::Starting { shell_prompt: true };
    let Some(arc) = registry.get(session_id) else {
        return ended;
    };
    let (status, hooks, screen, agent) = {
        let record = crate::sync::lock(&arc);
        (
            record.status,
            record.hook_driven,
            record.screen.clone(),
            record.agent.clone(),
        )
    };
    if matches!(status, SessionStatus::Stopped | SessionStatus::Error) {
        return ended;
    }
    match screen {
        Some(screen) => read_screen(&agent, &crate::sync::lock(&screen)),
        None if hooks => AgentReading::Ready,
        None => AgentReading::Starting {
            shell_prompt: false,
        },
    }
}

/// [`agent_reading`] of `screen`, as `agent`'s plugin reads it.
fn read_screen(agent: &AgentId, screen: &crate::screen::Screen) -> AgentReading {
    if rules::last_row_is_shell_prompt(screen) {
        return AgentReading::Starting { shell_prompt: true };
    }
    let starting = AgentReading::Starting {
        shell_prompt: false,
    };
    let rules = rules::rules_for(agent);
    let reading = rules.read(screen);
    let composer = crate::view_drive::Reading::of(agent, screen)
        .chat
        .map(|chat| chat.composer);
    let dialog_composer = matches!(
        composer,
        Some(ComposerState::Dialog | ComposerState::Overlay { .. })
    );
    if (shows_agent(&reading) && reads_dialog(&reading)) || dialog_composer {
        AgentReading::Dialog
    } else if matches!(
        composer,
        Some(ComposerState::Ready | ComposerState::Suggestion { .. })
    ) {
        AgentReading::Ready
    } else {
        starting
    }
}
