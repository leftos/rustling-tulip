//! How the screen rules read a session's terminal, rule by rule.

use serde::{Deserialize, Serialize};

/// How a session's screen rules read its screen, rule by rule: the trace a
/// [`crate::DaemonMessage::ScreenDump`] carries.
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
