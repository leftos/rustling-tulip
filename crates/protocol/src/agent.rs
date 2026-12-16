//! Agent identity and options, the descriptor an agent plugin publishes (its option fields,
//! choices, rules, capabilities and texts), and the host settings sessions run under: launch
//! command, default shell, keep-awake, subagent listing and user hooks.

use serde::{Deserialize, Serialize};

use crate::SessionMode;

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
/// [`crate::DaemonMessage::ShellChoices`] (`pwsh`, `git-bash`, `custom`, ...) and,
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
/// [`crate::DaemonMessage::AgentUserHooks`] reports it.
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
    /// The id a [`crate::ClientMessage::SetDefaultShell`] carries (`auto`, `pwsh`,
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
