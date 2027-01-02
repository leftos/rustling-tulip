//! A gate log as an outline and numbered lines: the run's stages, its failures, the programs
//! that used the most CPU, and the lines a person reads.

use serde::{Deserialize, Serialize};

/// What a gate run was doing during a [`GateLogStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateLogStageKind {
    /// Waiting for a builder, a slot or the work folder.
    Waited,
    /// Making a builder ready.
    SetUp,
    /// The command itself.
    Command,
    /// Bringing the builder's results back.
    BroughtBack,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One stage of a gate run, listed once with all its stretches together.
/// Every time is in milliseconds since the run's first line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateLogStage {
    pub kind: GateLogStageKind,
    /// The builder's name for [`GateLogStageKind::SetUp`], else `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The number of the line the stage first began at.
    pub line: u64,
    /// How long its finished stretches took together.
    pub took_ms: u64,
    /// When its present stretch began, for the stage the run is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_since_ms: Option<u64>,
}

/// One failure a gate log shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateLogFailure {
    /// What failed: a test's or a hook's name, or an error's message.
    pub title: String,
    /// The number of the failure's own line.
    pub line: u64,
    /// How many lines its block holds, its own line included.
    pub lines: u32,
    /// When its line was written, in milliseconds since the run's first line.
    pub at_ms: u64,
}

/// The CPU time one program's processes used in a gate run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateLogProgram {
    pub name: String,
    pub cpu_ms: u64,
    /// How many processes of the program ran.
    pub count: u32,
}

/// What wrote a [`GateLogLine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateLogLineKind {
    /// The command.
    Command,
    /// The gate, about the run.
    Note,
    /// The gate, saying how the run ended.
    Verdict,
    /// Forward-compat fallback: a kind the current build doesn't know.
    #[serde(other)]
    Unknown,
}

/// One numbered line of a gate log, without its stamp and tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateLogLine {
    /// When it was written, in milliseconds since the run's first line.
    pub at_ms: u64,
    pub kind: GateLogLineKind,
    pub text: String,
}
