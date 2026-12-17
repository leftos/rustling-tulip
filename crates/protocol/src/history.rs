//! Ended sessions and how they come back: history entries, session ends, conversation
//! candidates and recovery; and the choice that answers a session's prompt.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    AgentId, OptionValues, SessionKind, SessionMember, SessionMode, SpawnConfig, default_true,
};

/// The answer [`crate::ClientMessage::AnswerPrompt`] gives a waiting session.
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
    /// something" option, as [`crate::ChatAnswerKind::TypeSomething`] does.
    TypeSomething { text: String },
    /// Deny a permission request and tell the agent `text` instead, as
    /// [`crate::ChatAnswerKind::DenyWithText`] does.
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
    /// The conversations a background fork copy in `conversation_id` left,
    /// newest first, offered for recovery when `conversation_id` has no
    /// transcript yet. Absent means none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_conversations: Vec<String>,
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
    /// The session's [`crate::SessionSnapshot::busy_excluded`] when it ended, so a
    /// recovered session keeps it. Absent means false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy_excluded: bool,
    /// The agent options an imported session ran with, read from its tracer
    /// log. `None` for a recorded entry: its options are its `spawn_config`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<OptionValues>,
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

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;

    /// An entry written before the fallback list existed loads with none, and
    /// an empty list is left out of what is written.
    #[test]
    fn a_history_entry_without_fallback_conversations_loads_an_empty_list() {
        let older = serde_json::json!({
            "session_id": "s1",
            "label": "s1",
            "kind": SessionKind::Standalone,
            "mode": SessionMode::Interactive,
            "agent": null,
            "members": [],
            "ended_at": "2026-01-01T00:00:00Z",
            "end": { "type": "tracer_lost" },
            "conversation_id": "copy",
            "source": "record",
        });
        let entry: HistoryEntry = serde_json::from_value(older).expect("an older entry loads");
        assert_eq!(entry.conversation_id.as_deref(), Some("copy"));
        assert_eq!(entry.fallback_conversations, Vec::<String>::new());
        let written = serde_json::to_value(&entry).expect("serialize");
        assert!(
            written.get("fallback_conversations").is_none(),
            "an empty list is left out"
        );
        let mut forked = entry;
        forked.fallback_conversations = vec!["orig".to_owned()];
        let back: HistoryEntry =
            serde_json::from_value(serde_json::to_value(&forked).expect("serialize"))
                .expect("deserialize");
        assert_eq!(back, forked);
    }
}
