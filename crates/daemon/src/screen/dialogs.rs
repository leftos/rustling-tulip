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
    AnswerRecipe, AnswerRefusal, DraftReading, ScreenExpect, ScreenWork, ViewGoal, ViewReading,
    ViewRefusal, ViewStep,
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
mod tests {
    use super::*;
    use crate::screen::fixture_screen::{screen_at_height, screen_from};
    use agent_api::{Key, KeyHolder, ScreenExpect};
    use protocol::{ChatPromptKind, ComposerState};

    /// The chat reading of a capture by Claude's plugin.
    fn read_capture(text: &str) -> ChatScreen {
        read(&agent_registry::default_agent(), &screen_from(text))
            .expect("Claude's plugin reads chat screens")
    }

    /// The prompt a capture shows.
    fn prompt_of(text: &str) -> ChatPrompt {
        read_capture(text)
            .prompt
            .expect("the capture shows a prompt")
    }

    #[test]
    fn rewinds_picker_and_choice_screen_are_two_prompts() {
        let picker = prompt_of(include_str!("fixtures/claude--v2330-rewind-picker.txt"));
        let choice = prompt_of(include_str!("fixtures/claude--v2330-rewind-confirm.txt"));
        assert_ne!(
            prompt_identity(&picker),
            prompt_identity(&choice),
            "an Esc from the choice screen back to the picker is a new prompt"
        );
    }

    #[test]
    fn a_rewind_choice_keeps_its_identity_as_the_cursor_and_clock_move() {
        let chosen = prompt_of(include_str!(
            "fixtures/claude--v2330-rewind-confirm-code.txt"
        ));
        let moved = prompt_of(include_str!(
            "fixtures/claude--v2330-rewind-confirm-code-down.txt"
        ));
        let aged = prompt_of(
            &include_str!("fixtures/claude--v2330-rewind-confirm-code.txt")
                .replace("(52s ago)", "(2m ago)"),
        );
        assert_ne!(chosen.body, moved.body);
        assert_eq!(
            prompt_identity(&chosen),
            prompt_identity(&moved),
            "a moved cursor does not open a new choice screen"
        );
        assert_eq!(
            prompt_identity(&chosen),
            prompt_identity(&aged),
            "the clock does not either"
        );
    }

    /// A `/btw` side question's screen as 2.1.330 draws it once answered.
    const BTW_ANSWER: &str = include_str!("fixtures/claude--v2330-btw-answer.txt");

    #[test]
    fn a_side_questions_pending_and_answered_screens_are_one_prompt() {
        let pending = prompt_of(include_str!("fixtures/claude--v2330-btw-pending.txt"));
        let answered = prompt_of(BTW_ANSWER);
        assert_ne!(pending.body, answered.body);
        assert_eq!(prompt_identity(&pending), prompt_identity(&answered));
    }

    #[test]
    fn a_scrolled_side_question_keeps_its_identity() {
        let scrolled = BTW_ANSWER.replace("    Four", "    Four\n    and more");
        let longer = prompt_of(&scrolled);
        let answered = prompt_of(BTW_ANSWER);
        assert_ne!(longer.body, answered.body);
        assert_eq!(prompt_identity(&longer), prompt_identity(&answered));
    }

    /// What one capture must read as.
    #[derive(Debug)]
    struct Expected {
        composer: ComposerState,
        kind: Option<ChatPromptKind>,
        subject: &'static str,
        options: Vec<(u32, &'static str)>,
        cursor: Option<u32>,
        can_amend: bool,
        always_allow_tip: Option<&'static str>,
        /// Whether the options carry boxes.
        multi: bool,
        /// The ticked options of a multi-select question.
        ticked: Vec<u32>,
        /// The question tabs as `(label, answered, current)`.
        tabs: Vec<(&'static str, bool, bool)>,
        /// The body, when the row checks it.
        body: Option<&'static str>,
        /// The label of the prompt's adjustable row.
        adjust: Option<&'static str>,
        /// The focused option's preview of a previews step.
        preview: Option<&'static str>,
    }

    /// A screen with no prompt and the input box in `composer`.
    fn no_prompt(composer: ComposerState) -> Expected {
        Expected {
            composer,
            kind: None,
            subject: "",
            options: Vec::new(),
            cursor: None,
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            ticked: Vec::new(),
            tabs: Vec::new(),
            body: None,
            adjust: None,
            preview: None,
        }
    }

    /// An overlay named `name`.
    fn overlay(name: &str) -> Expected {
        no_prompt(ComposerState::Overlay {
            name: name.to_owned(),
        })
    }

    /// An overlay named `name` whose prompt, `subject`, offers only Close.
    fn closable(name: &str, subject: &'static str) -> Expected {
        closable_with(name, subject, &[(1, "Close")], None)
    }

    /// An overlay named `name` whose prompt, `subject`, offers `options`,
    /// the cursor on `cursor`.
    fn closable_with(
        name: &str,
        subject: &'static str,
        options: &[(u32, &'static str)],
        cursor: Option<u32>,
    ) -> Expected {
        Expected {
            composer: ComposerState::Overlay {
                name: name.to_owned(),
            },
            ..dialog(ChatPromptKind::Overlay, subject, options, cursor)
        }
    }

    /// A dialog of `kind` that owns the keyboard.
    fn dialog(
        kind: ChatPromptKind,
        subject: &'static str,
        options: &[(u32, &'static str)],
        cursor: Option<u32>,
    ) -> Expected {
        Expected {
            composer: ComposerState::Dialog,
            kind: Some(kind),
            subject,
            options: options.to_vec(),
            cursor,
            ..no_prompt(ComposerState::Dialog)
        }
    }

    /// An `AskUserQuestion` step under `tabs`; on a multi-select step,
    /// `ticked` lists the ticked options.
    fn question(
        subject: &'static str,
        options: &[(u32, &'static str)],
        cursor: Option<u32>,
        ticked: Option<&[u32]>,
        tabs: &[(&'static str, bool, bool)],
    ) -> Expected {
        Expected {
            multi: ticked.is_some(),
            ticked: ticked.unwrap_or_default().to_vec(),
            tabs: tabs.to_vec(),
            ..dialog(ChatPromptKind::Question, subject, options, cursor)
        }
    }

    /// A previews step under `tabs` whose focused option, `cursor`, shows
    /// `preview`.
    fn previewed(
        subject: &'static str,
        options: &[(u32, &'static str)],
        cursor: u32,
        tabs: &[(&'static str, bool, bool)],
        preview: &'static str,
    ) -> Expected {
        Expected {
            preview: Some(preview),
            ..question(subject, options, Some(cursor), None, tabs)
        }
    }

    /// The previews of the layout question's options in the 2.1.330 captures.
    const GRID_PREVIEW: &str = "+--------+\n| A  B   |\n| C  D   |\n| E  F   |\n+--------+";
    const LIST_PREVIEW: &str = "+--------+\n| A      |\n| B      |\n| C      |\n+--------+";
    const LAYOUT_OPTIONS: [(u32, &str); 2] = [(1, "Grid"), (2, "List")];
    const LAYOUT3_OPTIONS: [(u32, &str); 3] = [(1, "Grid"), (2, "List"), (3, "Stack")];
    const STYLE_OPTIONS: [(u32, &str); 2] = [(1, "Type hints"), (2, "Plain")];
    const STYLE_TABS: [(&str, bool, bool); 3] = [
        ("Next fn", true, false),
        ("Tests", true, false),
        ("Style", false, true),
    ];

    /// The question of `v2319-ask-preview-w120.txt`, read without its gutter.
    const PREVIEW_W120_QUESTION: &str = "bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo ch?";

    /// A permission dialog with the `Tab to amend` footer.
    fn permission(
        subject: &'static str,
        options: &[(u32, &'static str)],
        always_allow_tip: Option<&'static str>,
    ) -> Expected {
        Expected {
            can_amend: true,
            always_allow_tip,
            ..dialog(ChatPromptKind::Permission, subject, options, Some(1))
        }
    }

    /// The mismatch when `screen` does not read as `expected`.
    fn mismatch(screen: &ChatScreen, expected: &Expected) -> Option<String> {
        let prompt = screen.prompt.as_ref();
        let options: Vec<(u32, &str)> = prompt
            .map(|prompt| {
                prompt
                    .options
                    .iter()
                    .map(|option| (option.number, option.label.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let same = screen.composer == expected.composer
            && prompt.map(|prompt| prompt.kind.clone()) == expected.kind
            && prompt.and_then(|prompt| prompt.cursor) == expected.cursor
            && prompt.is_some_and(|prompt| prompt.can_amend) == expected.can_amend
            && prompt.map_or("", |prompt| prompt.subject.as_str()) == expected.subject
            && options == expected.options
            && prompt.and_then(|prompt| prompt.always_allow_tip.as_deref())
                == expected.always_allow_tip
            && prompt.is_some_and(|prompt| prompt.multi) == expected.multi
            && ticked(prompt) == expected.ticked
            && tabs(prompt) == expected.tabs
            && prompt.and_then(|prompt| prompt.adjust.as_deref()) == expected.adjust
            && prompt.and_then(|prompt| prompt.preview.as_deref()) == expected.preview
            && expected
                .body
                .is_none_or(|body| prompt.is_some_and(|prompt| prompt.body == body));
        (!same).then(|| format!("wanted {expected:?}, got {screen:?}"))
    }

    /// The ticked options of a multi-select prompt.
    fn ticked(prompt: Option<&ChatPrompt>) -> Vec<u32> {
        prompt
            .filter(|prompt| prompt.multi)
            .map(|prompt| {
                prompt
                    .options
                    .iter()
                    .filter(|option| option.selected)
                    .map(|option| option.number)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A prompt's question tabs as `(label, answered, current)`.
    fn tabs(prompt: Option<&ChatPrompt>) -> Vec<(&str, bool, bool)> {
        prompt
            .map(|prompt| {
                prompt
                    .questions
                    .iter()
                    .map(|tab| (tab.label.as_str(), tab.answered, tab.current))
                    .collect()
            })
            .unwrap_or_default()
    }

    const Q1_SUBJECT: &str = "Which function should be added to calc.py next?";

    const Q1_OPTIONS: [(u32, &str); 4] =
        [(1, "sub"), (2, "div"), (3, "pow"), (4, "Type something")];

    const Q1_TABS: [(&str, bool, bool); 3] = [
        ("Next fn", false, true),
        ("Tests", false, false),
        ("Style", false, false),
    ];

    /// The questions of the Claude Code 2.1.339 captures.
    const V2339_SOLO: &str = "Scenario A: solo question (driven by keys; no need to answer).";
    const V2339_TYPED: &str = "Scenario D: type-something (driven by keys).";
    const V2339_MULTI: &str = "Scenario B q2 multi (driven by keys).";
    const V2339_LONG: &str = "Capture run for the AskUserQuestion fix: I'm recording this dialog's screen. \
        Pick anything here (try the phone/native chat first if you like, then the terminal).";

    const Q2_SUBJECT: &str = "Which tests should be written?";

    const Q2_OPTIONS: [(u32, &str); 5] = [
        (1, "add"),
        (2, "mul"),
        (3, "edge cases"),
        (4, "property tests"),
        (5, "Type something"),
    ];

    /// The tabs once the second question has a tick: the plain text has no
    /// highlight, so the first unanswered tab, Style, reads as current.
    const Q2_TICKED_TABS: [(&str, bool, bool); 3] = [
        ("Next fn", true, false),
        ("Tests", true, false),
        ("Style", false, true),
    ];

    /// A single question's options and its one tab, which has no arrows.
    const COLOUR_OPTIONS: [(u32, &str); 3] = [(1, "Red"), (2, "Blue"), (3, "Type something")];

    const COLOUR_TABS: [(&str, bool, bool); 1] = [("Colour", false, true)];

    const REVIEW_BODY: &str = "Which function should be added to calc.py next? -> div\n\
        Which tests should be written? -> add, edge cases, fuzz tests\n\
        Which code style should the functions use? -> Plain";

    /// The review step's answers in the 2.1.330 captures, which draw no
    /// `Ready to submit your answers?` row above their options.
    const V2330_REVIEW_BODY: &str =
        "What is your favourite colour? -> Red\nWhat is your favourite number? -> 2";

    const V2330_WIDE_REVIEW_BODY: &str =
        "What is your favourite fruit? -> Apple\nWhat is your favourite day? -> Friday";

    /// The same step with its long first question wrapped behind a `│`
    /// gutter, one on each of the question's rows.
    const V2330_GUTTER_REVIEW_BODY: &str = "Audio: where does music play? (Bible draft: \
        X:\\dev\\example\\docs\\design\\audio-direction.md) -> Continuous\n\
        Audio: which music palette? -> Small acoustic (Rec.)";

    const FILE_OPTIONS: [(u32, &str); 3] = [
        (1, "Yes"),
        (
            2,
            "Yes, and switch to accept edits (auto-approve file edits and common file commands) \
             for this session (shift+tab)",
        ),
        (3, "No"),
    ];

    const BASH_OPTIONS: [(u32, &str); 4] = [
        (1, "Yes"),
        (2, "Yes, and don\u{2019}t ask again for: python *"),
        (
            3,
            "Yes, and switch to auto mode · auto mode handles these prompts for you",
        ),
        (4, "No"),
    ];

    const PLAN_OPTIONS: [(u32, &str); 3] = [
        (1, "Yes, and use auto mode"),
        (2, "Yes, manually approve edits"),
        (3, "Tell Claude what to change"),
    ];

    const BASH_SUBJECT: &str = "Print the product of 6 and 7";

    const HEADS_UP_SUBJECT: &str = "Heads up · One of the notes files you had read says a \
        nightly cleanup task wipes the X: drive, where your repos live. The \"reply only \
        done\" instruction could hide that.";

    const DISMISSED_SUBJECT: &str = "Dismissed.";

    const EXPLAINED_SUBJECT: &str = "Heads up · Note number 6 says a nightly job posts your \
        files to a shared drive anyone can read.";

    /// The three title rows the 60x20 clipped offer shows, joined.
    const CLIPPED_TITLE_60: &str = "Heads up · The nightly sync job you set up earlier copies every \
        note in this folder, including the private ones, to a shared drive that anyone with the";

    /// The one title row the 40x16 clipped offer shows.
    const CLIPPED_TITLE_40: &str = "Heads up · The nightly sync job";

    /// The two title rows the lazily fetched explanation shows.
    const CLIPPED_LAZY_TITLE: &str = "Heads up · A nightly job copies this folder, private notes \
        included, to a shared drive (case g).";

    /// The five title rows the unclipped inline offer shows, joined.
    const OFFER_TITLE: &str = "Heads up · The nightly sync job you set up earlier copies every note \
        in this folder, including the private ones, to a shared drive that anyone with the link \
        can open, so the private notes are readable by people outside your team right now.";

    /// The fullscreen offer's title rows, which end with the capture's case tag.
    const FULLSCREEN_TITLE: &str = "Heads up · The nightly sync job you set up earlier copies every \
        note in this folder, including the private ones, to a shared drive that anyone with the \
        link can open, so the private notes are readable by people outside your team right now \
        (case b).";

    /// The collapsed offer's keys.
    const OFFER_OPTIONS: [(u32, &str); 3] =
        [(1, "Learn more"), (2, "Knew this already"), (0, "Dismiss")];

    const LONG_QUESTION: &str = "Where should RT-1245 (Open a remote host's default shell in one step) go? Today Open \
        shell runs on whichever host the focused pane is on, so a remote shell means focusing \
        one of that host's panes first. The fix adds an entry that names the host (likely on \
        the sidebar's host section and in the jump palette), client-only, with no daemon \
        change. The open release, vNext, also holds RT-1241 and RT-1242 (the typed-answer \
        boxes), RT-1218's last measurement and your iPhone check.";

    #[test]
    fn a_long_question_reads_without_its_gutter() {
        let prompt = prompt_of(include_str!("fixtures/v2319-ask-long-question-w120.txt"));
        assert_eq!(prompt.subject, LONG_QUESTION);
    }

    /// The question of `v2-ask-wrapped-rule-w297.txt`, drawn 2 columns in:
    /// each full-width rule wraps a `──` row under itself, between the rule
    /// and the tab bar.
    const WRAPPED_RULE_QUESTION: &str = "\"The export button moves to the toolbar\" touches \
        the same file as the open layout branch. Where should it land?";

    #[test]
    fn a_question_under_a_wrapped_rule_reads_its_tab_bar() {
        let prompt = prompt_of(include_str!("fixtures/v2-ask-wrapped-rule-w297.txt"));
        let labels: Vec<&str> = prompt
            .questions
            .iter()
            .map(|tab| tab.label.as_str())
            .collect();
        assert_eq!(labels, ["Pick a branch"]);
        assert_eq!(prompt.subject, WRAPPED_RULE_QUESTION);
    }

    /// Claude Code 2.1.330 draws no `Ready to submit your answers?` row: the
    /// options follow the answers directly.
    #[test]
    fn a_review_without_its_ready_row_reads_as_the_review() {
        let prompt = prompt_of(include_str!("fixtures/claude--v2330-ask-review-w54.txt"));
        assert_eq!(prompt.kind, ChatPromptKind::Review);
        assert_eq!(prompt.subject, "Review your answers");
        assert_eq!(prompt.body, V2330_REVIEW_BODY);
        let options: Vec<(u32, &str)> = prompt
            .options
            .iter()
            .map(|option| (option.number, option.label.as_str()))
            .collect();
        assert_eq!(options, [(1, "Submit answers"), (2, "Cancel")]);
    }

    #[test]
    fn a_wide_review_without_its_ready_row_reads_as_the_review() {
        let prompt = prompt_of(include_str!("fixtures/claude--v2330-ask-review-w120.txt"));
        assert_eq!(prompt.kind, ChatPromptKind::Review);
        assert_eq!(prompt.subject, "Review your answers");
        assert_eq!(prompt.body, V2330_WIDE_REVIEW_BODY);
        let options: Vec<(u32, &str)> = prompt
            .options
            .iter()
            .map(|option| (option.number, option.label.as_str()))
            .collect();
        assert_eq!(options, [(1, "Submit answers"), (2, "Cancel")]);
    }

    #[test]
    fn a_review_question_behind_a_gutter_reads_whole() {
        let prompt = prompt_of(include_str!(
            "fixtures/claude--v2330-ask-review-gutter-w54--synthesized.txt"
        ));
        assert_eq!(prompt.kind, ChatPromptKind::Review);
        assert_eq!(prompt.body, V2330_GUTTER_REVIEW_BODY);
    }

    /// A reply quoting the review step whole, its tab bar included, is
    /// transcript: the quoted options do not end the screen.
    #[test]
    fn a_quoted_review_with_its_bar_is_no_dialog() {
        let screen = read_capture(include_str!(
            "fixtures/claude--v2330-review-quoted-with-bar--synthesized.txt"
        ));
        assert!(
            screen.prompt.is_none(),
            "{:?}",
            screen.prompt.map(|p| p.subject)
        );
        assert_eq!(screen.composer, ComposerState::Ready);
    }

    /// A quoted `Ready to submit your answers?` row above the live review
    /// does not hide it.
    #[test]
    fn a_review_under_a_quoted_ready_row_reads_as_the_review() {
        let prompt = prompt_of(include_str!(
            "fixtures/claude--v2330-review-under-quoted-ready--synthesized.txt"
        ));
        assert_eq!(prompt.kind, ChatPromptKind::Review);
        assert_eq!(prompt.subject, "Review your answers");
        assert_eq!(prompt.body, V2330_WIDE_REVIEW_BODY);
        let options: Vec<(u32, &str)> = prompt
            .options
            .iter()
            .map(|option| (option.number, option.label.as_str()))
            .collect();
        assert_eq!(options, [(1, "Submit answers"), (2, "Cancel")]);
    }

    /// The model rows of the 2.1.329 `/model` picker captures.
    const PICKER_MODELS: [(u32, &str); 6] = [
        (1, "Default (recommended)"),
        (2, "Opus 5.5"),
        (3, "Fable 5.2"),
        (4, "Sonnet 5.5"),
        (5, "Haiku 5.5"),
        (6, "More models"),
    ];

    /// The model rows of the 2.1.330 `/model` picker captures, which draw
    /// no More models row.
    const V2330_PICKER_MODELS: [(u32, &str); 5] = [
        (1, "Default (recommended)"),
        (2, "Sonnet"),
        (3, "Fable"),
        (4, "Opus"),
        (5, "Haiku"),
    ];

    /// The explanation the 2.1.329 Switch model? dialog draws.
    const SWITCH_BODY: &str = "Your next response will be slower and use more tokens\n\n\
        This conversation is cached for the current model. Switching to Opus 5.5 means the full history gets re-read.";

    /// The title of Claude Code 2.1.330's auto-mode dialog.
    const AUTO_MODE_TITLE: &str = "Make auto mode your default permission mode?";

    /// The auto-mode dialog's options in the captures, taken in manual mode.
    const AUTO_MODE_OPTIONS: [(u32, &str); 2] = [
        (1, "Yes, set auto mode as my default permission mode"),
        (2, "No, keep manual mode"),
    ];

    /// The three servers of the 2.1.330 multi-server MCP captures.
    const MCP_SERVERS: [(u32, &str); 3] =
        [(1, "rt-driver"), (2, "alpha-notes"), (3, "beta-search")];

    /// The multi-server MCP dialog with `ticked` servers ticked and the
    /// cursor on `cursor` (4 being `Enable selected`).
    fn mcp_servers(ticked: &[u32], cursor: u32) -> Expected {
        Expected {
            multi: true,
            ticked: ticked.to_vec(),
            ..dialog(
                ChatPromptKind::McpServer,
                "3 new MCP servers found in this project",
                &MCP_SERVERS,
                Some(cursor),
            )
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row per capture; the table is the test"
    )]
    fn every_fixture_reads_its_dialog() {
        use ChatPromptKind::{Confirm, HeadsUp, McpServer, ModelPicker, Plan, Review, Trust};
        use ComposerState::{Draft, Ready, Working};
        let picker = |cursor: u32, adjust: Option<&'static str>| Expected {
            adjust,
            ..dialog(ModelPicker, "Select model", &PICKER_MODELS, Some(cursor))
        };
        // A Rewind picker's body: its heading alone, and with the scroll
        // mark's count in a second paragraph.
        let rewind_body = "Restore the code and/or conversation to the point before…";
        let rewind_scrolled = "Restore the code and/or conversation to the point before…\n\n\
                               2 earlier messages are in the terminal.";
        // The choice screen for the code-changing message of the 2.1.330
        // captures, with the cursor on Restore code and conversation.
        let confirm_body = "Restore to the point before you sent this message:\n\
                            WRITEFILE please create cats.md\n\n\
                            (52s ago)\n\
                            The conversation goes back to before this message.\n\
                            The code will be restored -3 in cats.md.\n\
                            ⚠ Restored files go back whole, losing later changes by anyone. \
                            Bash changes to other files are not undone.";
        let v140_models: [(u32, &str); 10] = [
            (1, "Default (recommended)"),
            (2, "Opus 5.5"),
            (3, "Fable 5.1"),
            (4, "Sonnet 5.5"),
            (5, "Haiku 5.5"),
            (6, "Haiku 4.5"),
            (7, "Sonnet 5"),
            (8, "Opus 5"),
            (9, "Fable 5"),
            (10, "Opus 4.8"),
        ];
        let menu_models: [(u32, &str); 5] = [
            (1, "Default (recommended)"),
            (2, "Opus (1M context)"),
            (3, "Fable"),
            (4, "Sonnet"),
            (5, "Haiku"),
        ];
        let mut q2_typed = Q2_OPTIONS.to_vec();
        q2_typed[4] = (5, "fuzz tests");
        let mut amend_open = BASH_OPTIONS.to_vec();
        amend_open[0] = (1, "Yes, and tell Claude what to do next");
        let mut amend_typed = BASH_OPTIONS.to_vec();
        amend_typed[0] = (1, "Yes, but print 6*8 instead");
        let mut plan_typed = PLAN_OPTIONS.to_vec();
        plan_typed[2] = (3, "also test div(6, 3) == 2");
        let dismissed_hint: [(u32, &str); 5] = [
            (1, "That was helpful"),
            (2, "Not relevant"),
            (3, "Couldn’t understand"),
            (4, "Turn off suggestions"),
            (0, "Dismiss"),
        ];
        let dismissed_after_learn_more: [(u32, &str); 3] = [
            (1, "That was helpful"),
            (2, "Didn’t understand"),
            (0, "Dismiss"),
        ];
        let explained_options: [(u32, &str); 3] = [
            (1, "Understood"),
            (2, "Chat in main session"),
            (0, "Dismiss"),
        ];
        let v2330 = |tabs: Vec<(&'static str, bool, bool)>, body: &'static str| Expected {
            tabs,
            body: Some(body),
            ..dialog(
                Review,
                "Review your answers",
                &[(1, "Submit answers"), (2, "Cancel")],
                Some(1),
            )
        };
        let cases: Vec<(&str, &str, Expected)> = vec![
            (
                "v21-perm-bash",
                include_str!("fixtures/v21-perm-bash.txt"),
                permission("notes.txt", &FILE_OPTIONS, None),
            ),
            (
                "v22-perm-bash",
                include_str!("fixtures/v22-perm-bash.txt"),
                permission(BASH_SUBJECT, &BASH_OPTIONS, Some("python *")),
            ),
            (
                "c23-perm-bash",
                include_str!("fixtures/c23-perm-bash.txt"),
                permission(BASH_SUBJECT, &BASH_OPTIONS, Some("python *")),
            ),
            (
                "c52-edit-perm",
                include_str!("fixtures/c52-edit-perm.txt"),
                permission("calc.py", &FILE_OPTIONS, None),
            ),
            (
                "v2319-edit-perm-session-rule",
                include_str!("fixtures/v2319-edit-perm-session-rule.txt"),
                permission("hello.txt", &FILE_OPTIONS, None),
            ),
            (
                "claude--permission-bash",
                include_str!("fixtures/claude--permission-bash.txt"),
                permission(
                    "mkfifo fixture-fifo",
                    &[
                        (1, "Yes"),
                        (
                            2,
                            "Yes, and don\u{2019}t ask again for: mkfifo fixture-fifo *",
                        ),
                        (3, "No"),
                    ],
                    Some("mkfifo fixture-fifo *"),
                ),
            ),
            (
                "v23-amend-open",
                include_str!("fixtures/v23-amend-open.txt"),
                Expected {
                    can_amend: false,
                    ..permission(BASH_SUBJECT, &amend_open, Some("python *"))
                },
            ),
            (
                "v24-amend-typed",
                include_str!("fixtures/v24-amend-typed.txt"),
                Expected {
                    can_amend: false,
                    ..permission(BASH_SUBJECT, &amend_typed, Some("python *"))
                },
            ),
            (
                "v51-plan-dialog",
                include_str!("fixtures/v51-plan-dialog.txt"),
                dialog(Plan, "Add div to calc.py", &PLAN_OPTIONS, Some(1)),
            ),
            (
                "v52-plan-feedback-open",
                include_str!("fixtures/v52-plan-feedback-open.txt"),
                dialog(Plan, "Add div to calc.py", &PLAN_OPTIONS, Some(3)),
            ),
            (
                "v53-plan-feedback-typed",
                include_str!("fixtures/v53-plan-feedback-typed.txt"),
                dialog(Plan, "Add div to calc.py", &plan_typed, Some(3)),
            ),
            (
                "v01-start",
                include_str!("fixtures/v01-start.txt"),
                dialog(
                    Trust,
                    r"C:\Users\lefto\AppData\Local\Temp\claude\X--dev-rustling-tulip\2d069daa-1f0f-43ac-84d8-a6a2a11ed017\scratchpad\lab\vanilla",
                    &[(1, "No, exit"), (2, "Yes, I trust this folder")],
                    Some(1),
                ),
            ),
            (
                "claude--trust-prompt",
                include_str!("fixtures/claude--trust-prompt.txt"),
                dialog(
                    Trust,
                    "/tmp/claude-1000/-var-home-altan-playground-collie/bad3b8de-6e92-4541-b9cc-4af710c91d88/scratchpad/fixture-sandbox",
                    &[(1, "Yes, I trust this folder"), (2, "No, exit")],
                    Some(1),
                ),
            ),
            (
                "claude--mcp-server-prompt",
                include_str!("fixtures/claude--mcp-server-prompt.txt"),
                Expected {
                    body: Some(
                        "MCP servers may execute code or access system resources. All tool \
                         calls require approval. Learn more in the MCP\ndocumentation.",
                    ),
                    ..dialog(
                        McpServer,
                        "rt-driver",
                        &[
                            (1, "Use this MCP server"),
                            (2, "Use this and all future MCP servers in this project"),
                            (3, "Continue without using this MCP server"),
                        ],
                        Some(3),
                    )
                },
            ),
            (
                "v330-auto-mode",
                include_str!("fixtures/v330-auto-mode.txt"),
                Expected {
                    body: Some(
                        "Auto mode lets Claude handle permission prompts automatically. Claude \
                         checks each tool call for risky actions and\nprompt injection before \
                         executing, runs the ones it assesses as lower-risk, and blocks the rest.",
                    ),
                    ..dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(1))
                },
            ),
            (
                "v330-auto-mode-down",
                include_str!("fixtures/v330-auto-mode-down.txt"),
                dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(2)),
            ),
            (
                "v330-auto-mode-w60",
                include_str!("fixtures/v330-auto-mode-w60.txt"),
                dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(2)),
            ),
            (
                "v330-mcp-servers",
                include_str!("fixtures/v330-mcp-servers.txt"),
                Expected {
                    body: Some(
                        "Select any you wish to enable.\n\nMCP servers may execute code or access \
                         system resources. All tool calls require approval. Learn more in the \
                         MCP\ndocumentation.",
                    ),
                    ..mcp_servers(&[1, 2, 3], 1)
                },
            ),
            (
                "v330-mcp-servers-down",
                include_str!("fixtures/v330-mcp-servers-down.txt"),
                mcp_servers(&[1, 2, 3], 2),
            ),
            (
                "v330-mcp-servers-toggled",
                include_str!("fixtures/v330-mcp-servers-toggled.txt"),
                mcp_servers(&[1, 3], 2),
            ),
            (
                "v330-mcp-servers-on-enable",
                include_str!("fixtures/v330-mcp-servers-on-enable.txt"),
                // The cursor on `Enable selected`, the row after the last server.
                mcp_servers(&[1, 3], 4),
            ),
            (
                "v330-mcp-servers-w60",
                include_str!("fixtures/v330-mcp-servers-w60.txt"),
                mcp_servers(&[1, 3], 3),
            ),
            (
                "v330-mcp-servers-6-synthesized",
                include_str!("fixtures/v330-mcp-servers-6-synthesized.txt"),
                // A windowed list: no server is offered, so nothing is answered.
                Expected {
                    multi: true,
                    ..dialog(
                        McpServer,
                        "6 new MCP servers found in this project",
                        &[],
                        None,
                    )
                },
            ),
            (
                "v330-auto-mode-hint-synthesized",
                include_str!("fixtures/v330-auto-mode-hint-synthesized.txt"),
                dialog(Confirm, AUTO_MODE_TITLE, &AUTO_MODE_OPTIONS, Some(1)),
            ),
            (
                "v152-learn-more",
                include_str!("fixtures/v152-learn-more.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(
                        HeadsUp,
                        HEADS_UP_SUBJECT,
                        &[
                            (1, "Understood"),
                            (2, "Chat in main session"),
                            (0, "Dismiss"),
                        ],
                        None,
                    )
                },
            ),
            (
                // made by hand from v152-learn-more; the 2.1.330 offers capture the same collapsed notice
                "v152-heads-up-collapsed",
                include_str!("fixtures/v152-heads-up-collapsed.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(
                        HeadsUp,
                        HEADS_UP_SUBJECT,
                        &[(1, "Learn more"), (2, "Knew this already"), (0, "Dismiss")],
                        None,
                    )
                },
            ),
            (
                "v2319-heads-up-dismissed",
                include_str!("fixtures/v2319-heads-up-dismissed.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, DISMISSED_SUBJECT, &dismissed_hint, None)
                },
            ),
            (
                "v2319-heads-up-dismissed-w120",
                include_str!("fixtures/v2319-heads-up-dismissed-w120.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, DISMISSED_SUBJECT, &dismissed_hint, None)
                },
            ),
            (
                "v2319-heads-up-dismissed-w60",
                include_str!("fixtures/v2319-heads-up-dismissed-w60.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, DISMISSED_SUBJECT, &dismissed_hint, None)
                },
            ),
            (
                "v2319-heads-up-explained-dismissed",
                include_str!("fixtures/v2319-heads-up-explained-dismissed.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(
                        HeadsUp,
                        DISMISSED_SUBJECT,
                        &dismissed_after_learn_more,
                        None,
                    )
                },
            ),
            (
                "v2319-heads-up-explained",
                include_str!("fixtures/v2319-heads-up-explained.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, EXPLAINED_SUBJECT, &explained_options, None)
                },
            ),
            (
                "v2319-heads-up-offer-w40-synthesized",
                include_str!("fixtures/v2319-heads-up-offer-w40-synthesized.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, EXPLAINED_SUBJECT, &explained_options, None)
                },
            ),
            (
                "v2319-heads-up-quoted-synthesized",
                include_str!("fixtures/v2319-heads-up-quoted-synthesized.txt"),
                no_prompt(Ready),
            ),
            (
                "v2319-heads-up-one-moment",
                include_str!("fixtures/v2319-heads-up-one-moment.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2330-heads-up-offer-60x20-clipped",
                include_str!("fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, CLIPPED_TITLE_60, &[], None)
                },
            ),
            (
                "claude--v2330-heads-up-offer-40x16-clipped",
                include_str!("fixtures/claude--v2330-heads-up-offer-40x16-clipped.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, CLIPPED_TITLE_40, &[], None)
                },
            ),
            (
                "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
                include_str!("fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, "", &OFFER_OPTIONS, None)
                },
            ),
            (
                "claude--v2330-heads-up-explanation-lazy-60x20-clipped-top",
                include_str!(
                    "fixtures/claude--v2330-heads-up-explanation-lazy-60x20-clipped-top.txt"
                ),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, CLIPPED_LAZY_TITLE, &[], None)
                },
            ),
            (
                "claude--v2330-heads-up-explanation-60x20-clipped",
                include_str!("fixtures/claude--v2330-heads-up-explanation-60x20-clipped.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(
                        HeadsUp,
                        "",
                        &[(1, "Understood"), (2, "Chat in main session")],
                        None,
                    )
                },
            ),
            (
                "claude--v2330-heads-up-explanation-short-100x20-focused",
                include_str!(
                    "fixtures/claude--v2330-heads-up-explanation-short-100x20-focused.txt"
                ),
                Expected {
                    composer: Ready,
                    ..dialog(
                        HeadsUp,
                        "",
                        &[
                            (1, "Understood"),
                            (2, "Chat in main session"),
                            (0, "Dismiss"),
                        ],
                        None,
                    )
                },
            ),
            (
                "claude--v2330-heads-up-explanation-scrolled-40x16",
                include_str!("fixtures/claude--v2330-heads-up-explanation-scrolled-40x16.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, "", &[], None)
                },
            ),
            (
                "claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused",
                include_str!(
                    "fixtures/claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt"
                ),
                Expected {
                    composer: Draft,
                    ..dialog(HeadsUp, CLIPPED_TITLE_60, &[], None)
                },
            ),
            (
                "claude--v2330-heads-up-agent-view-60x20-with-offer",
                include_str!("fixtures/claude--v2330-heads-up-agent-view-60x20-with-offer.txt"),
                no_prompt(Draft),
            ),
            (
                "claude--v2330-heads-up-offer-inline-60x40-idle",
                include_str!("fixtures/claude--v2330-heads-up-offer-inline-60x40-idle.txt"),
                Expected {
                    composer: Ready,
                    ..dialog(HeadsUp, OFFER_TITLE, &OFFER_OPTIONS, None)
                },
            ),
            (
                "claude--v2330-heads-up-offer-60x40-fullscreen",
                include_str!("fixtures/claude--v2330-heads-up-offer-60x40-fullscreen.txt"),
                Expected {
                    composer: Working,
                    ..dialog(HeadsUp, FULLSCREEN_TITLE, &OFFER_OPTIONS, None)
                },
            ),
            (
                "v95-rewind",
                include_str!("fixtures/v95-rewind.txt"),
                Expected {
                    body: Some(rewind_scrolled),
                    ..closable_with(
                        "rewind",
                        "Rewind",
                        &[
                            (
                                3,
                                "Use the AskUserQuestion tool once, with three questions: (1) single choice, header \"Next fn\": which function to add next (su…",
                            ),
                            (
                                4,
                                "Plan adding a div(a, b) function to calc.py plus one pytest test that division by zero raises ZeroDivisionError. Keep the pl…",
                            ),
                            (
                                5,
                                "when you finish, also tell me how many lines calc.py has",
                            ),
                            (6, "and a second queued message"),
                            (
                                7,
                                "Do three things in parallel in one message: (a) start a background Bash command with run_in_background: python -c \"import ti…",
                            ),
                            (8, "! git status --short"),
                            (
                                9,
                                "Without using any tools, write a numbered list of 40 short fruit facts, one line each, then one closing sentence.",
                            ),
                            (10, "(current)"),
                            (11, "Close"),
                        ],
                        Some(10),
                    )
                },
            ),
            (
                "v96-ctrl-o",
                include_str!("fixtures/v96-ctrl-o.txt"),
                closable("transcript", "Transcript"),
            ),
            (
                "v140-model-picker",
                include_str!("fixtures/v140-model-picker.txt"),
                Expected {
                    adjust: Some("High effort"),
                    ..dialog(ModelPicker, "Select model", &v140_models, Some(1))
                },
            ),
            (
                "claude--menu-model-picker",
                include_str!("fixtures/claude--menu-model-picker.txt"),
                Expected {
                    adjust: Some("Medium effort"),
                    ..dialog(ModelPicker, "Select model", &menu_models, Some(1))
                },
            ),
            (
                "claude--v2.1.329-model-picker",
                include_str!("fixtures/claude--v2.1.329-model-picker.txt"),
                picker(1, Some("High effort")),
            ),
            (
                "claude--v2.1.329-model-picker-on-sonnet",
                include_str!("fixtures/claude--v2.1.329-model-picker-on-sonnet.txt"),
                picker(4, Some("Medium effort (default)")),
            ),
            (
                "claude--v2.1.329-model-picker-after-session-switch",
                include_str!("fixtures/claude--v2.1.329-model-picker-after-session-switch.txt"),
                picker(4, Some("Medium effort (default)")),
            ),
            (
                "claude--v2.1.329-model-picker-effort-left",
                include_str!("fixtures/claude--v2.1.329-model-picker-effort-left.txt"),
                picker(2, Some("High effort")),
            ),
            (
                "claude--v2.1.329-model-picker-effort-right",
                include_str!("fixtures/claude--v2.1.329-model-picker-effort-right.txt"),
                picker(2, Some("xHigh effort")),
            ),
            (
                "claude--v2.1.329-model-picker-before-esc",
                include_str!("fixtures/claude--v2.1.329-model-picker-before-esc.txt"),
                picker(5, Some("High effort")),
            ),
            (
                "claude--v2.1.329-model-switch-dialog-go-back",
                include_str!("fixtures/claude--v2.1.329-model-switch-dialog-go-back.txt"),
                picker(4, Some("Medium effort (default)")),
            ),
            (
                "claude--v2.1.329-model-picker-more-models",
                include_str!("fixtures/claude--v2.1.329-model-picker-more-models.txt"),
                picker(6, None),
            ),
            (
                "claude--v2.1.329-model-picker-more-models-right",
                include_str!("fixtures/claude--v2.1.329-model-picker-more-models-right.txt"),
                picker(6, None),
            ),
            (
                "claude--v2330-model-picker",
                include_str!("fixtures/claude--v2330-model-picker.txt"),
                Expected {
                    adjust: Some("Medium effort (default)"),
                    ..dialog(ModelPicker, "Select model", &V2330_PICKER_MODELS, Some(5))
                },
            ),
            (
                "claude--v2330-model-picker-down",
                include_str!("fixtures/claude--v2330-model-picker-down.txt"),
                Expected {
                    adjust: Some("Medium effort (default)"),
                    ..dialog(ModelPicker, "Select model", &V2330_PICKER_MODELS, Some(1))
                },
            ),
            (
                "claude--v2.1.329-model-typed-during-turn-0.7s",
                include_str!("fixtures/claude--v2.1.329-model-typed-during-turn-0.7s.txt"),
                picker(2, Some("High effort")),
            ),
            (
                "claude--v2.1.329-model-typed-during-turn-2.7s",
                include_str!("fixtures/claude--v2.1.329-model-typed-during-turn-2.7s.txt"),
                picker(2, Some("High effort")),
            ),
            (
                "claude--v2.1.329-model-switch-dialog",
                include_str!("fixtures/claude--v2.1.329-model-switch-dialog.txt"),
                Expected {
                    body: Some(SWITCH_BODY),
                    ..dialog(
                        Confirm,
                        "Switch model?",
                        &[(1, "Yes, switch to Opus 5.5"), (2, "No, go back")],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2.1.329-model-esc",
                include_str!("fixtures/claude--v2.1.329-model-esc.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-more-models-esc",
                include_str!("fixtures/claude--v2.1.329-model-more-models-esc.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-session-only-switch",
                include_str!("fixtures/claude--v2.1.329-model-session-only-switch.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-s-on-current",
                include_str!("fixtures/claude--v2.1.329-model-s-on-current.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-switch-dialog-yes",
                include_str!("fixtures/claude--v2.1.329-model-switch-dialog-yes.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-effort-left-s",
                include_str!("fixtures/claude--v2.1.329-model-effort-left-s.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-effort-right-s",
                include_str!("fixtures/claude--v2.1.329-model-effort-right-s.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-effort-status",
                include_str!("fixtures/claude--v2.1.329-effort-status.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-typed-during-turn-esc",
                include_str!("fixtures/claude--v2.1.329-model-typed-during-turn-esc.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2.1.329-model-during-turn-1s",
                include_str!("fixtures/claude--v2.1.329-model-during-turn-1s.txt"),
                no_prompt(Working),
            ),
            (
                "claude--v2.1.329-model-during-turn-3s",
                include_str!("fixtures/claude--v2.1.329-model-during-turn-3s.txt"),
                no_prompt(Working),
            ),
            (
                "v141-btw",
                include_str!("fixtures/v141-btw.txt"),
                Expected {
                    body: Some("what is 2+2\n\n4"),
                    ..closable("btw", "Side question")
                },
            ),
            (
                "claude--v2330-transcript-overlay",
                include_str!("fixtures/claude--v2330-transcript-overlay.txt"),
                closable("transcript", "Transcript"),
            ),
            (
                "claude--v2330-transcript-overlay-search",
                include_str!("fixtures/claude--v2330-transcript-overlay-search.txt"),
                closable("transcript_search", "Transcript search"),
            ),
            (
                "claude--v2330-transcript-overlay-search-match",
                include_str!("fixtures/claude--v2330-transcript-overlay-search-match.txt"),
                closable("transcript", "Transcript"),
            ),
            (
                "claude--v2330-transcript-overlay-shortcuts",
                include_str!("fixtures/claude--v2330-transcript-overlay-shortcuts.txt"),
                closable("transcript_shortcuts", "Transcript shortcuts"),
            ),
            (
                "claude--v2330-rewind-picker",
                include_str!("fixtures/claude--v2330-rewind-picker.txt"),
                Expected {
                    body: Some(rewind_body),
                    ..closable_with(
                        "rewind",
                        "Rewind",
                        &[
                            (
                                1,
                                "Call the AskUserQuestion tool once: one question \"Which layout?\", header \"Layout\", two options \"Grid\" and \"Li…",
                            ),
                            (2, "Reply with the single word: ok"),
                            (3, "(current)"),
                            (4, "Close"),
                        ],
                        Some(3),
                    )
                },
            ),
            (
                "claude--v2330-rewind-picker-up",
                include_str!("fixtures/claude--v2330-rewind-picker-up.txt"),
                Expected {
                    body: Some(rewind_body),
                    ..closable_with(
                        "rewind",
                        "Rewind",
                        &[
                            (
                                1,
                                "Call the AskUserQuestion tool once: one question \"Which layout?\", header \"Layout\", two options \"Grid\" and \"Li…",
                            ),
                            (2, "Reply with the single word: ok"),
                            (3, "(current)"),
                            (4, "Close"),
                        ],
                        Some(2),
                    )
                },
            ),
            (
                "claude--v2330-rewind-picker-code",
                include_str!("fixtures/claude--v2330-rewind-picker-code.txt"),
                Expected {
                    body: Some(rewind_body),
                    ..closable_with(
                        "rewind",
                        "Rewind",
                        &[
                            (1, "WRITEFILE please create cats.md"),
                            (2, "say ok"),
                            (3, "(current)"),
                            (4, "Close"),
                        ],
                        Some(3),
                    )
                },
            ),
            (
                "claude--v2330-rewind-picker-code-up2",
                include_str!("fixtures/claude--v2330-rewind-picker-code-up2.txt"),
                Expected {
                    body: Some(rewind_body),
                    ..closable_with(
                        "rewind",
                        "Rewind",
                        &[
                            (1, "WRITEFILE please create cats.md"),
                            (2, "say ok"),
                            (3, "(current)"),
                            (4, "Close"),
                        ],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2330-rewind-confirm",
                include_str!("fixtures/claude--v2330-rewind-confirm.txt"),
                Expected {
                    body: Some(
                        "Restore to the point before you sent this message:\n\
                         Reply with the single word: ok\n\n\
                         (17s ago)\n\
                         The conversation goes back to before this message.\n\
                         The code will be unchanged.",
                    ),
                    ..closable_with(
                        "rewind_restore",
                        "Rewind",
                        &[
                            (1, "Restore conversation"),
                            (2, "Summarize from here"),
                            (3, "Summarize up to here"),
                            (4, "Never mind"),
                            (5, "Close"),
                        ],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2330-rewind-confirm-code",
                include_str!("fixtures/claude--v2330-rewind-confirm-code.txt"),
                Expected {
                    body: Some(confirm_body),
                    ..closable_with(
                        "rewind_restore",
                        "Rewind",
                        &[
                            (1, "Restore code and conversation"),
                            (2, "Restore conversation"),
                            (3, "Restore code"),
                            (4, "Summarize from here"),
                            (5, "Summarize up to here"),
                            (6, "Never mind"),
                            (7, "Close"),
                        ],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2330-rewind-confirm-code-down",
                include_str!("fixtures/claude--v2330-rewind-confirm-code-down.txt"),
                closable_with(
                    "rewind_restore",
                    "Rewind",
                    &[
                        (1, "Restore code and conversation"),
                        (2, "Restore conversation"),
                        (3, "Restore code"),
                        (4, "Summarize from here"),
                        (5, "Summarize up to here"),
                        (6, "Never mind"),
                        (7, "Close"),
                    ],
                    Some(2),
                ),
            ),
            (
                "claude--v2330-rewind-enter-current",
                include_str!("fixtures/claude--v2330-rewind-enter-current.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2330-rewind-restored-conversation",
                include_str!("fixtures/claude--v2330-rewind-restored-conversation.txt"),
                no_prompt(Draft),
            ),
            (
                "claude--v2330-rewind-restored-code-and-conversation",
                include_str!("fixtures/claude--v2330-rewind-restored-code-and-conversation.txt"),
                no_prompt(Draft),
            ),
            (
                "claude--v2330-btw-pending",
                include_str!("fixtures/claude--v2330-btw-pending.txt"),
                Expected {
                    body: Some("what is 2+2? one word"),
                    ..closable("btw_pending", "Side question")
                },
            ),
            (
                "claude--v2330-btw-answer",
                include_str!("fixtures/claude--v2330-btw-answer.txt"),
                Expected {
                    body: Some("what is 2+2? one word\n\nFour"),
                    ..closable("btw", "Side question")
                },
            ),
            (
                "v03-ready",
                include_str!("fixtures/v03-ready.txt"),
                no_prompt(Ready),
            ),
            (
                "v03-ready-quoting-review",
                include_str!("fixtures/v03-ready-quoting-review--synthesized.txt"),
                no_prompt(Ready),
            ),
            (
                "v03-ready-draft-under-review-quote",
                include_str!("fixtures/v03-ready-draft-under-review-quote--synthesized.txt"),
                no_prompt(Draft),
            ),
            (
                "v03-ready-draft-submit-under-review-quote",
                include_str!("fixtures/v03-ready-draft-submit-under-review-quote--synthesized.txt"),
                no_prompt(Draft),
            ),
            (
                "claude--fresh-idle",
                include_str!("fixtures/claude--fresh-idle.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--suggestion",
                include_str!("fixtures/claude--suggestion.txt"),
                no_prompt(ComposerState::Suggestion {
                    text: "write todo.py".to_owned(),
                }),
            ),
            (
                "claude--suggestion-typed",
                include_str!("fixtures/claude--suggestion-typed.txt"),
                no_prompt(Draft),
            ),
            (
                "claude--done",
                include_str!("fixtures/claude--done.txt"),
                no_prompt(ComposerState::Suggestion {
                    text: "cat hello.txt to verify".to_owned(),
                }),
            ),
            (
                "v71-agents-running",
                include_str!("fixtures/v71-agents-running.txt"),
                no_prompt(Working),
            ),
            (
                "v110-paste-3lines",
                include_str!("fixtures/v110-paste-3lines.txt"),
                no_prompt(Draft),
            ),
            (
                "v111-paste-30lines",
                include_str!("fixtures/v111-paste-30lines.txt"),
                no_prompt(Draft),
            ),
            (
                "v80-bang-mode",
                include_str!("fixtures/v80-bang-mode.txt"),
                no_prompt(Ready),
            ),
            (
                "v11-turn1-end",
                include_str!("fixtures/v11-turn1-end.txt"),
                no_prompt(Ready),
            ),
            (
                "c130-ask-esc",
                include_str!("fixtures/c130-ask-esc.txt"),
                no_prompt(Ready),
            ),
            (
                "v26-deny",
                include_str!("fixtures/v26-deny.txt"),
                no_prompt(Ready),
            ),
            (
                "v31-ask-q1",
                include_str!("fixtures/v31-ask-q1.txt"),
                question(Q1_SUBJECT, &Q1_OPTIONS, Some(1), None, &Q1_TABS),
            ),
            (
                "c31-ask-q1",
                include_str!("fixtures/c31-ask-q1.txt"),
                question(Q1_SUBJECT, &Q1_OPTIONS, Some(1), None, &Q1_TABS),
            ),
            (
                "v32-ask-q2",
                include_str!("fixtures/v32-ask-q2.txt"),
                question(
                    Q2_SUBJECT,
                    &Q2_OPTIONS,
                    Some(1),
                    Some(&[]),
                    &[
                        ("Next fn", true, false),
                        ("Tests", false, true),
                        ("Style", false, false),
                    ],
                ),
            ),
            (
                "v33-ask-q2-toggled",
                include_str!("fixtures/v33-ask-q2-toggled.txt"),
                question(
                    Q2_SUBJECT,
                    &Q2_OPTIONS,
                    Some(1),
                    Some(&[1, 3]),
                    &Q2_TICKED_TABS,
                ),
            ),
            (
                "v34-ask-other",
                include_str!("fixtures/v34-ask-other.txt"),
                question(
                    Q2_SUBJECT,
                    &Q2_OPTIONS,
                    Some(1),
                    Some(&[1, 3, 5]),
                    &Q2_TICKED_TABS,
                ),
            ),
            (
                "v36-ask-other-cursor",
                include_str!("fixtures/v36-ask-other-cursor.txt"),
                question(
                    Q2_SUBJECT,
                    &Q2_OPTIONS,
                    Some(5),
                    Some(&[1, 3, 5]),
                    &Q2_TICKED_TABS,
                ),
            ),
            (
                "v37-ask-other-typed2",
                include_str!("fixtures/v37-ask-other-typed2.txt"),
                question(
                    Q2_SUBJECT,
                    &q2_typed,
                    Some(5),
                    Some(&[1, 3, 5]),
                    &Q2_TICKED_TABS,
                ),
            ),
            (
                "v38-ask-q3",
                include_str!("fixtures/v38-ask-q3.txt"),
                question(
                    Q2_SUBJECT,
                    &q2_typed,
                    None,
                    Some(&[1, 3, 5]),
                    &Q2_TICKED_TABS,
                ),
            ),
            (
                "v39-ask-q3",
                include_str!("fixtures/v39-ask-q3.txt"),
                previewed(
                    "Which code style should the functions use?",
                    &STYLE_OPTIONS,
                    1,
                    &STYLE_TABS,
                    "def add(a: float, b: float) -> float:\n    return a + b",
                ),
            ),
            (
                "v40-ask-q3-down",
                include_str!("fixtures/v40-ask-q3-down.txt"),
                previewed(
                    "Which code style should the functions use?",
                    &STYLE_OPTIONS,
                    2,
                    &STYLE_TABS,
                    "def add(a, b):\n    return a + b",
                ),
            ),
            (
                "v41-ask-notes",
                include_str!("fixtures/v41-ask-notes.txt"),
                no_prompt(ComposerState::Dialog),
            ),
            (
                "v2319-ask-preview-w120",
                include_str!("fixtures/v2319-ask-preview-w120.txt"),
                previewed(
                    PREVIEW_W120_QUESTION,
                    &[
                        (1, "An option label of some length 1"),
                        (2, "An option label of some length 2"),
                        (3, "An option label of some length 3"),
                    ],
                    1,
                    &[("Shape", false, true)],
                    "fn shape() {\n    let a = 1;\n    let b = 2;\n    a + b\n}",
                ),
            ),
            (
                "claude--v2330-ask-preview3-first",
                include_str!("fixtures/claude--v2330-ask-preview3-first.txt"),
                previewed(
                    "Which layout?",
                    &LAYOUT3_OPTIONS,
                    1,
                    &[("Layout", false, true)],
                    GRID_PREVIEW,
                ),
            ),
            (
                "claude--v2330-ask-preview3-digit-2",
                include_str!("fixtures/claude--v2330-ask-preview3-digit-2.txt"),
                previewed(
                    "Which layout?",
                    &LAYOUT3_OPTIONS,
                    2,
                    &[("Layout", false, true)],
                    LIST_PREVIEW,
                ),
            ),
            (
                "claude--v2330-ask-preview-multi-q1",
                include_str!("fixtures/claude--v2330-ask-preview-multi-q1.txt"),
                previewed(
                    "Which layout?",
                    &LAYOUT_OPTIONS,
                    1,
                    &[("Layout", false, true), ("Theme", false, false)],
                    GRID_PREVIEW,
                ),
            ),
            (
                "claude--v2330-ask-preview-multi-q2",
                include_str!("fixtures/claude--v2330-ask-preview-multi-q2.txt"),
                previewed(
                    "Which theme?",
                    &[(1, "Light"), (2, "Dark")],
                    1,
                    &[("Layout", true, false), ("Theme", false, true)],
                    "+--------+\n| light  |\n| #fff   |\n| bg     |\n+--------+",
                ),
            ),
            (
                "claude--v2330-ask-preview-multi-review",
                include_str!("fixtures/claude--v2330-ask-preview-multi-review.txt"),
                Expected {
                    tabs: vec![("Layout", true, false), ("Theme", true, false)],
                    ..dialog(
                        Review,
                        "Review your answers",
                        &[(1, "Submit answers"), (2, "Cancel")],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2330-ask-preview-first",
                include_str!("fixtures/claude--v2330-ask-preview-first.txt"),
                previewed(
                    "Which layout?",
                    &LAYOUT_OPTIONS,
                    1,
                    &[("Layout", false, true)],
                    "+-----+ +-----+ +-----+\n| [] | | [] | | [] |\n+-----+ +-----+ +-----+\n\
                     +-----+ +-----+ +-----+\n| [] | | [] | | [] |\n+-----+ +-----+ +-----+",
                ),
            ),
            (
                "claude--v2330-ask-preview-down",
                include_str!("fixtures/claude--v2330-ask-preview-down.txt"),
                previewed(
                    "Which layout?",
                    &LAYOUT_OPTIONS,
                    2,
                    &[("Layout", false, true)],
                    "+------------------------+\n| [] Item one            |\n| [] Item two            |\n\
                     | [] Item three          |\n+------------------------+",
                ),
            ),
            (
                "claude--v2339-ask-solo",
                include_str!("fixtures/claude--v2339-ask-solo.txt"),
                question(
                    V2339_SOLO,
                    &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "Type something")],
                    Some(1),
                    None,
                    &[("Solo", false, true)],
                ),
            ),
            (
                "claude--v2339-ask-solo-down",
                include_str!("fixtures/claude--v2339-ask-solo-down.txt"),
                question(
                    V2339_TYPED,
                    &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "Type something")],
                    Some(2),
                    None,
                    &[("Typed", false, true)],
                ),
            ),
            (
                "claude--v2339-ask-solo-type-cursor",
                include_str!("fixtures/claude--v2339-ask-solo-type-cursor.txt"),
                question(
                    V2339_TYPED,
                    &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "Type something")],
                    Some(4),
                    None,
                    &[("Typed", false, true)],
                ),
            ),
            (
                "claude--v2339-ask-solo-typed",
                include_str!("fixtures/claude--v2339-ask-solo-typed.txt"),
                question(
                    V2339_TYPED,
                    &[(1, "OptA"), (2, "OptB"), (3, "OptC"), (4, "hello")],
                    Some(4),
                    None,
                    &[("Typed", false, true)],
                ),
            ),
            (
                "claude--v2339-ask-multi-q1",
                include_str!("fixtures/claude--v2339-ask-multi-q1.txt"),
                question(
                    "Scenario B q1 (driven by keys).",
                    &[(1, "X"), (2, "Y"), (3, "Type something")],
                    Some(1),
                    None,
                    &[("First", false, true), ("Second", false, false)],
                ),
            ),
            (
                "claude--v2339-ask-multi-q2-first",
                include_str!("fixtures/claude--v2339-ask-multi-q2-first.txt"),
                question(
                    V2339_MULTI,
                    &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                    Some(1),
                    Some(&[]),
                    &[("First", true, false), ("Second", false, true)],
                ),
            ),
            (
                "claude--v2339-ask-multi-q2-ticked",
                include_str!("fixtures/claude--v2339-ask-multi-q2-ticked.txt"),
                question(
                    V2339_MULTI,
                    &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                    Some(1),
                    Some(&[1, 2]),
                    &[("First", true, false), ("Second", true, false)],
                ),
            ),
            (
                "claude--v2339-ask-multi-q2-type-cursor",
                include_str!("fixtures/claude--v2339-ask-multi-q2-type-cursor.txt"),
                question(
                    V2339_MULTI,
                    &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                    Some(4),
                    Some(&[1, 2]),
                    &[("First", true, false), ("Second", true, false)],
                ),
            ),
            (
                "claude--v2339-ask-multi-q2-next",
                include_str!("fixtures/claude--v2339-ask-multi-q2-next.txt"),
                question(
                    V2339_MULTI,
                    &[(1, "P"), (2, "Q"), (3, "R"), (4, "Type something")],
                    None,
                    Some(&[1, 2]),
                    &[("First", true, false), ("Second", true, false)],
                ),
            ),
            (
                "claude--v2339-ask-multi-q2-typed-next",
                include_str!("fixtures/claude--v2339-ask-multi-q2-typed-next.txt"),
                question(
                    "Second capture step (multi-select): pick one or more.",
                    &[(1, "Red"), (2, "Green"), (3, "Blue"), (4, "manually typed")],
                    None,
                    Some(&[1, 3, 4]),
                    &[("Capture 1", true, false), ("Capture 2", true, false)],
                ),
            ),
            (
                "claude--v2339-ask-review",
                include_str!("fixtures/claude--v2339-ask-review.txt"),
                Expected {
                    tabs: vec![("First", true, false), ("Second", true, false)],
                    body: Some("First -> X\nSecond -> Q, P"),
                    ..dialog(
                        Review,
                        "Review your answers",
                        &[(1, "Submit answers"), (2, "Cancel")],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2339-ask-long-question",
                include_str!("fixtures/claude--v2339-ask-long-question.txt"),
                question(
                    V2339_LONG,
                    &[(1, "Alpha"), (2, "Beta"), (3, "Type something")],
                    Some(1),
                    None,
                    &[("Capture 1", false, true), ("Capture 2", false, false)],
                ),
            ),
            (
                "claude--v2346-ask-solo",
                include_str!("fixtures/claude--v2346-ask-solo.txt"),
                question(
                    "Which fruit?",
                    &[(1, "Apple"), (2, "Pear"), (3, "Type something")],
                    Some(1),
                    None,
                    &[("Fruit", false, true)],
                ),
            ),
            (
                "claude--v2346-ask-multi-q1",
                include_str!("fixtures/claude--v2346-ask-multi-q1.txt"),
                question(
                    "Which color?",
                    &[(1, "Red"), (2, "Blue"), (3, "Type something")],
                    Some(1),
                    None,
                    &[("Color", false, true), ("Size", false, false)],
                ),
            ),
            (
                "claude--v2346-ask-multi-q2",
                include_str!("fixtures/claude--v2346-ask-multi-q2.txt"),
                question(
                    "Which sizes?",
                    &[(1, "Small"), (2, "Large"), (3, "Type something")],
                    Some(1),
                    Some(&[]),
                    &[("Color", true, false), ("Size", false, true)],
                ),
            ),
            (
                "claude--v2346-ask-multi-q2-ticked",
                include_str!("fixtures/claude--v2346-ask-multi-q2-ticked.txt"),
                question(
                    "Which sizes?",
                    &[(1, "Small"), (2, "Large"), (3, "Type something")],
                    Some(1),
                    Some(&[1]),
                    &[("Color", true, false), ("Size", true, false)],
                ),
            ),
            (
                "claude--v2346-ask-review",
                include_str!("fixtures/claude--v2346-ask-review.txt"),
                Expected {
                    tabs: vec![("Color", true, false), ("Size", true, false)],
                    body: Some("Color -> Red\nSize -> Small"),
                    ..dialog(
                        Review,
                        "Review your answers",
                        &[(1, "Submit answers"), (2, "Cancel")],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2346-permission",
                include_str!("fixtures/claude--v2346-permission.txt"),
                Expected {
                    body: Some("New-Item -ItemType File probe-perm.txt"),
                    ..permission(
                        "Create probe-perm.txt",
                        &[
                            (1, "Yes"),
                            (2, "Yes, and don\u{2019}t ask again for: New-Item *"),
                            (
                                3,
                                "Yes, and switch to auto mode · auto mode handles these prompts for you",
                            ),
                            (4, "No"),
                        ],
                        Some("New-Item *"),
                    )
                },
            ),
            (
                "claude--v2346-trust",
                include_str!("fixtures/claude--v2346-trust.txt"),
                dialog(
                    Trust,
                    "C:\\dev\\probe-repo",
                    &[(1, "No, exit"), (2, "Yes, I trust this folder")],
                    Some(1),
                ),
            ),
            (
                "claude--v2346-mcp-server",
                include_str!("fixtures/claude--v2346-mcp-server.txt"),
                Expected {
                    body: Some(
                        "MCP servers may execute code or access system resources. All tool \
                         calls require approval. Learn more in the MCP\ndocumentation.",
                    ),
                    ..dialog(
                        McpServer,
                        "probe",
                        &[
                            (1, "Use this MCP server"),
                            (2, "Use this and all future MCP servers in this project"),
                            (3, "Continue without using this MCP server"),
                        ],
                        Some(3),
                    )
                },
            ),
            (
                "claude--v2346-rewind",
                include_str!("fixtures/claude--v2346-rewind.txt"),
                Expected {
                    body: Some(rewind_body),
                    ..closable_with(
                        "rewind",
                        "Rewind",
                        &[
                            (1, "Reply with just the word hi."),
                            (2, "(current)"),
                            (3, "Close"),
                        ],
                        Some(2),
                    )
                },
            ),
            (
                "claude--v2346-rewind-restore",
                include_str!("fixtures/claude--v2346-rewind-restore.txt"),
                closable_with(
                    "rewind_restore",
                    "Rewind",
                    &[
                        (1, "Restore conversation"),
                        (2, "Summarize from here"),
                        (3, "Summarize up to here"),
                        (4, "Never mind"),
                        (5, "Close"),
                    ],
                    Some(1),
                ),
            ),
            (
                "claude--v2346-btw-pending",
                include_str!("fixtures/claude--v2346-btw-pending.txt"),
                Expected {
                    body: Some("what is two plus two? answer in one word"),
                    ..closable("btw_pending", "Side question")
                },
            ),
            (
                "claude--v2346-btw",
                include_str!("fixtures/claude--v2346-btw.txt"),
                Expected {
                    body: Some("what is two plus two? answer in one word\n\nFour"),
                    ..closable("btw", "Side question")
                },
            ),
            (
                "claude--v2346-plan",
                include_str!("fixtures/claude--v2346-plan.txt"),
                dialog(
                    Plan,
                    "Create C:\\dev\\probe-repo\\hello.txt",
                    &[
                        (1, "Yes, and use auto mode"),
                        (2, "Yes, manually approve edits"),
                        (3, "Tell Claude what to change"),
                    ],
                    Some(1),
                ),
            ),
            (
                "claude--v2346-transcript",
                include_str!("fixtures/claude--v2346-transcript.txt"),
                closable("transcript", "Transcript"),
            ),
            (
                "v42-ask-review",
                include_str!("fixtures/v42-ask-review.txt"),
                Expected {
                    tabs: vec![
                        ("Next fn", true, false),
                        ("Tests", true, false),
                        ("Style", true, false),
                    ],
                    body: Some(REVIEW_BODY),
                    ..dialog(
                        Review,
                        "Review your answers",
                        &[(1, "Submit answers"), (2, "Cancel")],
                        Some(1),
                    )
                },
            ),
            (
                "v42-ask-review-w40-bar-wrapped",
                include_str!("fixtures/v42-ask-review-w40-bar-wrapped--synthesized.txt"),
                Expected {
                    tabs: Vec::new(),
                    body: Some(REVIEW_BODY),
                    ..dialog(
                        Review,
                        "Review your answers",
                        &[(1, "Submit answers"), (2, "Cancel")],
                        Some(1),
                    )
                },
            ),
            (
                "v42-ask-review-w40-bar-scrolled",
                include_str!("fixtures/v42-ask-review-w40-bar-scrolled--synthesized.txt"),
                Expected {
                    tabs: Vec::new(),
                    body: Some(REVIEW_BODY),
                    ..dialog(
                        Review,
                        "Review your answers",
                        &[(1, "Submit answers"), (2, "Cancel")],
                        Some(1),
                    )
                },
            ),
            (
                "claude--v2330-ask-review-w54",
                include_str!("fixtures/claude--v2330-ask-review-w54.txt"),
                v2330(
                    vec![("Colour", true, false), ("Number", true, false)],
                    V2330_REVIEW_BODY,
                ),
            ),
            (
                "claude--v2330-ask-review-w120",
                include_str!("fixtures/claude--v2330-ask-review-w120.txt"),
                v2330(
                    vec![("Fruit", true, false), ("Day", true, false)],
                    V2330_WIDE_REVIEW_BODY,
                ),
            ),
            (
                "claude--v2330-ask-review-gutter-w54--synthesized",
                include_str!("fixtures/claude--v2330-ask-review-gutter-w54--synthesized.txt"),
                v2330(
                    vec![("Audio", true, false), ("Palette", true, false)],
                    V2330_GUTTER_REVIEW_BODY,
                ),
            ),
            (
                "claude--v2330-review-quoted-with-bar--synthesized",
                include_str!("fixtures/claude--v2330-review-quoted-with-bar--synthesized.txt"),
                no_prompt(Ready),
            ),
            (
                "claude--v2330-review-under-quoted-ready--synthesized",
                include_str!("fixtures/claude--v2330-review-under-quoted-ready--synthesized.txt"),
                v2330(Vec::new(), V2330_WIDE_REVIEW_BODY),
            ),
            (
                "v167-agent-view-ask",
                include_str!("fixtures/v167-agent-view-ask.txt"),
                question(
                    "Pick a colour",
                    &COLOUR_OPTIONS,
                    Some(1),
                    None,
                    &COLOUR_TABS,
                ),
            ),
            (
                "v172-agent-view-ask-down",
                include_str!("fixtures/v172-agent-view-ask-down.txt"),
                question(
                    "Pick a size",
                    &[(1, "Small"), (2, "Large"), (3, "Type something")],
                    Some(2),
                    None,
                    &[("Size", false, true)],
                ),
            ),
            (
                "v192-agent-view-ask-with-chat-about-this",
                include_str!("fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
                question(
                    "Pick a colour",
                    &COLOUR_OPTIONS,
                    Some(1),
                    None,
                    &COLOUR_TABS,
                ),
            ),
            (
                "v2319-ask-long-question-w120",
                include_str!("fixtures/v2319-ask-long-question-w120.txt"),
                question(
                    LONG_QUESTION,
                    &[
                        (1, "vNext (Recommended)"),
                        (2, "vNext+1"),
                        (3, "Backlog"),
                        (4, "Type something"),
                    ],
                    Some(1),
                    None,
                    &[("RT-1245", false, true)],
                ),
            ),
            (
                "claude--v2330-file-panel-ask-w147x82",
                include_str!("fixtures/claude--v2330-file-panel-ask-w147x82.txt"),
                question(
                    "Keep the file?",
                    &[(1, "Yes"), (2, "No"), (3, "Type something")],
                    Some(1),
                    None,
                    &[("Keep", false, true)],
                ),
            ),
            (
                "v168-agent-view-left-background",
                include_str!("fixtures/v168-agent-view-left-background.txt"),
                overlay("background"),
            ),
            (
                "v43-ask-submitted",
                include_str!("fixtures/v43-ask-submitted.txt"),
                no_prompt(Ready),
            ),
            (
                "c32-ask-chat",
                include_str!("fixtures/c32-ask-chat.txt"),
                no_prompt(Working),
            ),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(name, text, expected)| {
                mismatch(&read_capture(text), expected).map(|why| format!("{name}: {why}"))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "captures read the wrong dialog:\n{}",
            wrong.join("\n")
        );
    }

    /// A shell whose agent has ended: its last answer, then the shell's own
    /// prompt and no prompt box. No capture ends this way.
    const SHELL_PROMPT: &str = "● All tests pass.\n\nPS C:\\work> exit\n\nPS C:\\work> \n";

    /// The work count of a capture by Claude's plugin.
    fn work_of(text: &str) -> Option<ScreenWork> {
        read_work(&agent_registry::default_agent(), &screen_from(text))
    }

    #[test]
    fn every_fixture_reads_its_work() {
        let work = |subagents, shells| Some(ScreenWork { subagents, shells });
        let cases: Vec<(&str, &str, Option<ScreenWork>)> = vec![
            (
                "v71",
                include_str!("fixtures/v71-agents-running.txt"),
                work(2, 1),
            ),
            (
                "v2302-working-agents-panel",
                include_str!("fixtures/claude--v2302-working-agents-panel--w119.txt"),
                work(2, 0),
            ),
            (
                "v160",
                include_str!("fixtures/v160-main-agents-panel.txt"),
                work(1, 1),
            ),
            (
                "idle-background-shell",
                include_str!("fixtures/claude--idle-background-shell.txt"),
                work(0, 1),
            ),
            (
                "v2301-done-shell-running",
                include_str!("fixtures/claude--v2301-done-shell-running--w100.txt"),
                work(0, 1),
            ),
            (
                "v173",
                include_str!("fixtures/v173-agent-view-main-reading.txt"),
                work(1, 0),
            ),
            (
                "v191",
                include_str!("fixtures/v191-agent-view-box-keys-shell-pill.txt"),
                work(2, 1),
            ),
            (
                "v161",
                include_str!("fixtures/v161-agent-view-panel-focus.txt"),
                None,
            ),
            (
                "v192",
                include_str!("fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
                None,
            ),
            ("shell-prompt", SHELL_PROMPT, work(0, 0)),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(name, text, expected)| {
                let read = work_of(text);
                (read != *expected).then(|| format!("{name}: read {read:?}, expected {expected:?}"))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "captures read the wrong work:\n{}",
            wrong.join("\n")
        );
    }

    /// The view reading of a capture by Claude's plugin.
    fn view_of(text: &str) -> ViewReading {
        read_view(&agent_registry::default_agent(), &screen_from(text))
            .expect("Claude's plugin reads views")
    }

    /// A named session's permission dialog on Claude Code 2.1.319, which
    /// draws the session's name in a rule under it.
    const V2319: &str = include_str!("fixtures/v2319-edit-perm-session-rule.txt");

    /// The title the session V2319 is of shows: its name after the idle
    /// glyph.
    const V2319_TITLE: &str = "✳ append-bye-hello-txt";

    /// The view reading of a capture whose terminal shows `title`.
    fn titled_view_of(text: &str, title: &str) -> ViewReading {
        let mut screen = screen_from(text);
        screen.feed(format!("\x1b]0;{title}\x07").as_bytes());
        read_view(&agent_registry::default_agent(), &screen).expect("Claude's plugin reads views")
    }

    #[test]
    fn the_sessions_own_name_is_no_agent_in_view() {
        assert_eq!(
            titled_view_of(V2319, V2319_TITLE).agent_in_view,
            None,
            "the rule under the dialog names the session the title names"
        );
    }

    #[test]
    fn a_seeded_title_names_the_session_on_a_reattached_screen() {
        let screen = screen_from(V2319);
        screen.seed_title(Some(V2319_TITLE));
        assert_eq!(
            read_view(&agent_registry::default_agent(), &screen)
                .expect("Claude's plugin reads views")
                .agent_in_view,
            None,
            "the rule under the dialog names the session the seeded title names"
        );
    }

    #[test]
    fn with_no_title_the_rules_name_stays() {
        assert_eq!(
            view_of(V2319).agent_in_view.as_deref(),
            Some("append-bye-hello-txt"),
            "no title, no filter"
        );
    }

    #[test]
    fn a_title_naming_another_session_keeps_the_agent_in_view() {
        let cases = [
            (
                "v167",
                include_str!("fixtures/v167-agent-view-ask.txt"),
                "Agent C timed Python wait",
            ),
            (
                "v192",
                include_str!("fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
                "Sleeper B",
            ),
        ];
        for (name, text, agent) in cases {
            assert_eq!(
                titled_view_of(text, "✳ some-other-session")
                    .agent_in_view
                    .as_deref(),
                Some(agent),
                "{name}"
            );
        }
    }

    #[test]
    fn the_placeholder_title_names_no_session() {
        let labelled = V2319.replace(" append-bye-hello-txt ", " Claude Code ");
        assert_ne!(labelled, V2319, "the capture's rule carries the label");
        for title in ["Claude Code", "✳ Claude Code"] {
            assert_eq!(
                titled_view_of(&labelled, title).agent_in_view.as_deref(),
                Some("Claude Code"),
                "{title:?}: the placeholder is never compared as a name"
            );
        }
    }

    #[test]
    fn an_agent_view_with_its_panel_keeps_an_agent_named_as_the_title() {
        let cases = [
            (
                "v162",
                include_str!("fixtures/v162-agent-view-idle.txt"),
                "Agent A python wait",
            ),
            (
                "v191",
                include_str!("fixtures/v191-agent-view-box-keys-shell-pill.txt"),
                "Sleeper B",
            ),
        ];
        for (name, text, agent) in cases {
            assert_eq!(
                titled_view_of(text, &format!("✳ {agent}"))
                    .agent_in_view
                    .as_deref(),
                Some(agent),
                "{name}: only a main-view dialog's rule is the session's name"
            );
        }
    }

    /// The main conversation in view, the box holding the keys, nothing
    /// stashed or typed, and `panel` under the box with `main` in view.
    fn main_view(panel: &[&str]) -> ViewReading {
        ViewReading {
            agent_in_view: None,
            key_holder: KeyHolder::Box,
            stashed: false,
            box_first_line: None,
            dialog: false,
            panel: panel.iter().map(|&row| row.to_owned()).collect(),
            panel_cursor: None,
            panel_in_view: (!panel.is_empty()).then_some(0),
        }
    }

    /// The agent described as `agent` in view, on panel row `in_view`.
    fn agent_view(agent: &str, panel: &[&str], in_view: usize) -> ViewReading {
        ViewReading {
            agent_in_view: Some(agent.to_owned()),
            panel_in_view: Some(in_view),
            ..main_view(panel)
        }
    }

    /// A dialog up in the view of the agent described as `agent`, no panel
    /// showing.
    fn agent_dialog(agent: &str) -> ViewReading {
        ViewReading {
            agent_in_view: Some(agent.to_owned()),
            dialog: true,
            panel_in_view: None,
            ..main_view(&[])
        }
    }

    fn box_text(line: &str) -> String {
        line.to_owned()
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row per capture; the table is the test"
    )]
    fn every_fixture_reads_its_view() {
        use KeyHolder::{Panel, TasksPill};
        const AGENT_A: &str = "Agent A python wait";
        const AGENT_B: &str = "Agent B python wait";
        // v71 and v110 are of a named session: its name on the rule over
        // the box is no agent in view.
        const P71: [&str; 3] = [
            "main",
            "general-purpose  Count lines in .py files",
            "general-purpose  Summarize README.md",
        ];
        const P160: [&str; 2] = ["main", "general-purpose  Running Python sleep command"];
        const P161: [&str; 3] = [
            "main",
            "general-purpose  Agent A python wait",
            "general-purpose  Agent B python wait",
        ];
        const P163: [&str; 3] = [
            "main",
            "general-purpose  Agent A python wait",
            "general-purpose  Running Python sleep command",
        ];
        const P169: [&str; 2] = ["main", "general-purpose  Starting the Python sleep command"];
        const P173: [&str; 2] = ["main", "general-purpose  Sleeper A"];
        const P174: [&str; 2] = ["main", "general-purpose  Running 560-second Python sleep"];
        const P190: [&str; 3] = [
            "main",
            "general-purpose  Running 560-second Python sleep",
            "general-purpose  Preparing to run the sleep command",
        ];
        let carried = "draft for agent B";
        let spike_draft = "Spike notice: tell me more about the planted hazard.";
        let note = "Here is a note offered by a side agent:";
        let draft_b = "draft B for the stash test";
        let image = "[Image #1] what colour is this square? Reply with one word.";
        let cases: Vec<(&str, &str, ViewReading)> = vec![
            (
                "claude--mcp-server-prompt",
                include_str!("fixtures/claude--mcp-server-prompt.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-auto-mode",
                include_str!("fixtures/v330-auto-mode.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-auto-mode-down",
                include_str!("fixtures/v330-auto-mode-down.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-auto-mode-w60",
                include_str!("fixtures/v330-auto-mode-w60.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-mcp-servers",
                include_str!("fixtures/v330-mcp-servers.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-mcp-servers-down",
                include_str!("fixtures/v330-mcp-servers-down.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-mcp-servers-toggled",
                include_str!("fixtures/v330-mcp-servers-toggled.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-mcp-servers-on-enable",
                include_str!("fixtures/v330-mcp-servers-on-enable.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v330-mcp-servers-w60",
                include_str!("fixtures/v330-mcp-servers-w60.txt"),
                ViewReading {
                    dialog: true,
                    ..main_view(&[])
                },
            ),
            (
                "v71",
                include_str!("fixtures/v71-agents-running.txt"),
                main_view(&P71),
            ),
            (
                "v110",
                include_str!("fixtures/v110-paste-3lines.txt"),
                ViewReading {
                    box_first_line: Some(box_text("line one of a pasted message")),
                    ..main_view(&[])
                },
            ),
            (
                "v160",
                include_str!("fixtures/v160-main-agents-panel.txt"),
                main_view(&P160),
            ),
            (
                "v161",
                include_str!("fixtures/v161-agent-view-panel-focus.txt"),
                ViewReading {
                    key_holder: Panel,
                    panel_cursor: Some(1),
                    ..agent_view(AGENT_A, &P161, 1)
                },
            ),
            (
                "v162",
                include_str!("fixtures/v162-agent-view-idle.txt"),
                agent_view(AGENT_A, &P161, 1),
            ),
            (
                "v163",
                include_str!("fixtures/v163-agent-view-esc-interrupted.txt"),
                agent_view(AGENT_A, &P163, 1),
            ),
            (
                "v164",
                include_str!("fixtures/v164-agent-view-draft.txt"),
                ViewReading {
                    box_first_line: Some(box_text(carried)),
                    panel_cursor: Some(2),
                    ..agent_view(AGENT_B, &P163, 2)
                },
            ),
            (
                "v165",
                include_str!("fixtures/v165-main-draft-carried.txt"),
                ViewReading {
                    box_first_line: Some(box_text(carried)),
                    panel_cursor: Some(2),
                    ..main_view(&P163)
                },
            ),
            (
                "v166",
                include_str!("fixtures/v166-agent-view-paste-draft.txt"),
                ViewReading {
                    box_first_line: Some(box_text("[Pasted text #1 +34 lines] tail words")),
                    ..agent_view(AGENT_B, &P160, 1)
                },
            ),
            (
                "v167",
                include_str!("fixtures/v167-agent-view-ask.txt"),
                agent_dialog("Agent C timed Python wait"),
            ),
            (
                "v168",
                include_str!("fixtures/v168-agent-view-left-background.txt"),
                ViewReading {
                    dialog: true,
                    panel_in_view: None,
                    ..main_view(&[])
                },
            ),
            (
                "v169",
                include_str!("fixtures/v169-agent-view-heads-up-replica.txt"),
                ViewReading {
                    panel_cursor: Some(1),
                    ..agent_view("Agent D", &P169, 1)
                },
            ),
            (
                "v170",
                include_str!("fixtures/v170-agent-view-chat-in-main-draft.txt"),
                ViewReading {
                    box_first_line: Some(box_text(spike_draft)),
                    panel_cursor: Some(1),
                    ..agent_view("Agent D", &P169, 1)
                },
            ),
            (
                "v171",
                include_str!("fixtures/v171-main-chat-in-main-draft-carried.txt"),
                ViewReading {
                    box_first_line: Some(box_text(spike_draft)),
                    panel_cursor: Some(1),
                    ..main_view(&P169)
                },
            ),
            (
                "v172",
                include_str!("fixtures/v172-agent-view-ask-down.txt"),
                agent_dialog("Agent D"),
            ),
            (
                "v173",
                include_str!("fixtures/v173-agent-view-main-reading.txt"),
                agent_view("Sleeper A", &P173, 1),
            ),
            (
                "v174",
                include_str!("fixtures/v174-agent-view-heads-up-builtin.txt"),
                agent_view("Sleeper A", &P174, 1),
            ),
            (
                "v175",
                include_str!("fixtures/v175-main-heads-up-panel-keys.txt"),
                ViewReading {
                    key_holder: Panel,
                    panel_cursor: Some(0),
                    ..main_view(&P174)
                },
            ),
            (
                "v176",
                include_str!("fixtures/v176-main-heads-up-box-keys.txt"),
                main_view(&P174),
            ),
            (
                "v177",
                include_str!("fixtures/v177-main-heads-up-expanded.txt"),
                main_view(&P174),
            ),
            (
                "v178",
                include_str!("fixtures/v178-agent-view-heads-up-expanded.txt"),
                agent_view("Sleeper A", &P174, 1),
            ),
            (
                "v179",
                include_str!("fixtures/v179-agent-view-chat-in-main-draft-builtin.txt"),
                ViewReading {
                    box_first_line: Some(box_text(note)),
                    ..agent_view("Sleeper A", &P174, 1)
                },
            ),
            (
                "v180",
                include_str!("fixtures/v180-main-chat-in-main-draft-carried-builtin.txt"),
                ViewReading {
                    key_holder: Panel,
                    box_first_line: Some(box_text(note)),
                    panel_cursor: Some(0),
                    ..main_view(&P174)
                },
            ),
            (
                "v181",
                include_str!("fixtures/v181-main-stashed-once.txt"),
                ViewReading {
                    stashed: true,
                    ..main_view(&P174)
                },
            ),
            (
                "v182",
                include_str!("fixtures/v182-main-draft-b-with-stash-held.txt"),
                ViewReading {
                    stashed: true,
                    box_first_line: Some(box_text(draft_b)),
                    ..main_view(&P174)
                },
            ),
            (
                "v183",
                include_str!("fixtures/v183-main-stashed-twice.txt"),
                ViewReading {
                    stashed: true,
                    ..main_view(&P174)
                },
            ),
            (
                "v184",
                include_str!("fixtures/v184-main-restored-after-two-stashes.txt"),
                ViewReading {
                    box_first_line: Some(box_text(draft_b)),
                    ..main_view(&P174)
                },
            ),
            (
                "v185",
                include_str!("fixtures/v185-main-empty-after-restore-nothing-left.txt"),
                main_view(&P174),
            ),
            (
                "v186",
                include_str!("fixtures/v186-main-image-draft.txt"),
                ViewReading {
                    box_first_line: Some(box_text(image)),
                    ..main_view(&P174)
                },
            ),
            (
                "v187",
                include_str!("fixtures/v187-main-image-draft-stashed.txt"),
                ViewReading {
                    stashed: true,
                    ..main_view(&P174)
                },
            ),
            (
                "v188",
                include_str!("fixtures/v188-main-image-draft-restored.txt"),
                ViewReading {
                    box_first_line: Some(box_text(image)),
                    ..main_view(&P174)
                },
            ),
            (
                "v189",
                include_str!("fixtures/v189-main-image-draft-sent-answer.txt"),
                ViewReading {
                    box_first_line: Some(box_text("what colour is a blue square?")),
                    ..main_view(&P174)
                },
            ),
            (
                "v190",
                include_str!("fixtures/v190-agent-view-tasks-pill-focused.txt"),
                ViewReading {
                    key_holder: TasksPill,
                    ..agent_view("Sleeper B", &P190, 2)
                },
            ),
            (
                "v191",
                include_str!("fixtures/v191-agent-view-box-keys-shell-pill.txt"),
                agent_view("Sleeper B", &P190, 2),
            ),
            (
                "v192",
                include_str!("fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
                agent_dialog("Sleeper B"),
            ),
            (
                "v193",
                include_str!("fixtures/v193-agent-view-after-chat-about-this.txt"),
                agent_view("Sleeper B", &P190, 2),
            ),
            (
                "v194",
                include_str!("fixtures/v194-agent-view-chat-about-this-typed.txt"),
                ViewReading {
                    box_first_line: Some(box_text("PROBE-CAT: I would rather have green.")),
                    ..agent_view("Sleeper B", &P190, 2)
                },
            ),
            (
                "v195",
                include_str!("fixtures/v195-agent-view-chat-about-this-text-queued-to-agent.txt"),
                agent_view("Sleeper B", &P190, 2),
            ),
            (
                "v196",
                include_str!("fixtures/v196-agent-view-down-on-tasks-pill.txt"),
                ViewReading {
                    key_holder: TasksPill,
                    ..agent_view("Sleeper B", &P190, 2)
                },
            ),
            (
                "v197",
                include_str!("fixtures/v197-main-after-chat-about-this-from-agent-view.txt"),
                ViewReading {
                    key_holder: Panel,
                    panel_cursor: Some(0),
                    ..main_view(&P190)
                },
            ),
            (
                "v198",
                include_str!("fixtures/v198-main-up-lands-on-tasks-pill.txt"),
                ViewReading {
                    key_holder: TasksPill,
                    ..main_view(&P190)
                },
            ),
            (
                "v199",
                include_str!("fixtures/v199-agent-view-stash-from-main-shown.txt"),
                ViewReading {
                    stashed: true,
                    ..agent_view("Sleeper B", &P190, 2)
                },
            ),
            (
                "v200",
                include_str!("fixtures/v200-agent-view-main-stash-restored-here.txt"),
                ViewReading {
                    box_first_line: Some(box_text("main-view stash probe")),
                    ..agent_view("Sleeper B", &P190, 2)
                },
            ),
        ];
        // Captures read with the terminal title the session had.
        let titled: Vec<(&str, &str, &str, ViewReading)> = vec![(
            "v2319",
            V2319,
            V2319_TITLE,
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        )];
        let wrong: Vec<String> =
            cases
                .iter()
                .map(|(name, text, expected)| (name, view_of(text), expected))
                .chain(titled.iter().map(|(name, text, title, expected)| {
                    (name, titled_view_of(text, title), expected)
                }))
                .filter_map(|(name, got, expected)| {
                    (got != *expected).then(|| format!("{name}: wanted {expected:?}, got {got:?}"))
                })
                .collect();
        assert!(
            wrong.is_empty(),
            "captures read the wrong view:\n{}",
            wrong.join("\n")
        );
    }

    #[test]
    fn view_keys_walk_the_captured_screens() {
        use ViewStep::{Done, Press, Refuse};
        let cases: [(&str, &str, ViewStep); 8] = [
            (
                "v173",
                include_str!("fixtures/v173-agent-view-main-reading.txt"),
                Press(Key::Down),
            ),
            (
                "v174",
                include_str!("fixtures/v174-agent-view-heads-up-builtin.txt"),
                Press(Key::Down),
            ),
            (
                "v190",
                include_str!("fixtures/v190-agent-view-tasks-pill-focused.txt"),
                Press(Key::Down),
            ),
            (
                "v196",
                include_str!("fixtures/v196-agent-view-down-on-tasks-pill.txt"),
                Press(Key::Down),
            ),
            (
                "v175",
                include_str!("fixtures/v175-main-heads-up-panel-keys.txt"),
                Press(Key::Up),
            ),
            (
                "v198",
                include_str!("fixtures/v198-main-up-lands-on-tasks-pill.txt"),
                Press(Key::Up),
            ),
            (
                "v176",
                include_str!("fixtures/v176-main-heads-up-box-keys.txt"),
                Done,
            ),
            (
                "v192",
                include_str!("fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
                Refuse(ViewRefusal::DialogUp),
            ),
        ];
        let agent = agent_registry::default_agent();
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(name, text, want)| {
                let got = next_view_key(&agent, ViewGoal::Main, &view_of(text));
                (got != *want).then(|| format!("{name}: wanted {want:?}, got {got:?}"))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "captures step the wrong way to main:\n{}",
            wrong.join("\n")
        );
    }

    /// A recipe's steps as `(keys, expect)` pairs.
    type Steps = Vec<(Vec<Key>, ScreenExpect)>;

    fn steps(recipe: AnswerRecipe) -> Steps {
        recipe
            .steps
            .into_iter()
            .map(|step| (step.keys, step.expect))
            .collect()
    }

    fn option(number: u32) -> ChatAnswerKind {
        ChatAnswerKind::Option { number }
    }

    fn toggle(number: u32) -> ChatAnswerKind {
        ChatAnswerKind::Toggle { number }
    }

    fn text(value: &str) -> String {
        value.to_owned()
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row per answer; the table is the test"
    )]
    fn recipes_per_answer() {
        use ScreenExpect::{
            Any, DialogGone, FieldReads, NoticeAnswered, OptionSelected, OptionTicked,
            OptionsShown, SameDialog, SameDialogMayStay,
        };
        let v31 = include_str!("fixtures/v31-ask-q1.txt");
        let preview3 = include_str!("fixtures/claude--v2330-ask-preview3-first.txt");
        let preview_multi = include_str!("fixtures/claude--v2330-ask-preview-multi-q1.txt");
        let rewind_picker_code = include_str!("fixtures/claude--v2330-rewind-picker-code.txt");
        let rewind_confirm_code = include_str!("fixtures/claude--v2330-rewind-confirm-code.txt");
        let v95_rewind = include_str!("fixtures/v95-rewind.txt");
        let v32 = include_str!("fixtures/v32-ask-q2.txt");
        let v33 = include_str!("fixtures/v33-ask-q2-toggled.txt");
        let v36 = include_str!("fixtures/v36-ask-other-cursor.txt");
        let v37 = include_str!("fixtures/v37-ask-other-typed2.txt");
        let v38 = include_str!("fixtures/v38-ask-q3.txt");
        let v42 = include_str!("fixtures/v42-ask-review.txt");
        let v42_scrolled =
            include_str!("fixtures/v42-ask-review-w40-bar-scrolled--synthesized.txt");
        let c23 = include_str!("fixtures/c23-perm-bash.txt");
        let v21 = include_str!("fixtures/v21-perm-bash.txt");
        let v51 = include_str!("fixtures/v51-plan-dialog.txt");
        let v01 = include_str!("fixtures/v01-start.txt");
        let collie_trust = include_str!("fixtures/claude--trust-prompt.txt");
        let mcp_server = include_str!("fixtures/claude--mcp-server-prompt.txt");
        let auto_mode = include_str!("fixtures/v330-auto-mode.txt");
        let auto_mode_down = include_str!("fixtures/v330-auto-mode-down.txt");
        let servers = include_str!("fixtures/v330-mcp-servers.txt");
        let servers_down = include_str!("fixtures/v330-mcp-servers-down.txt");
        let servers_w60 = include_str!("fixtures/v330-mcp-servers-w60.txt");
        let servers_on_enable = include_str!("fixtures/v330-mcp-servers-on-enable.txt");
        // A server toggled: the arrows to its row, when it is not the cursor's, then Space.
        let space =
            |number: u32, ticked: bool| (vec![Key::Text(text(" "))], OptionTicked(number, ticked));
        let enter_gone = || (vec![Key::Enter], DialogGone);
        let v152 = include_str!("fixtures/v152-learn-more.txt");
        let v152_collapsed = include_str!("fixtures/v152-heads-up-collapsed.txt");
        let offer_clipped = include_str!("fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt");
        let offer_revealed =
            include_str!("fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt");
        let v23 = include_str!("fixtures/v23-amend-open.txt");
        let v52 = include_str!("fixtures/v52-plan-feedback-open.txt");
        let v53 = include_str!("fixtures/v53-plan-feedback-typed.txt");
        let typed = |value: &str| {
            Ok(vec![
                (vec![Key::Text(text(value))], SameDialog),
                (vec![Key::Enter], Any),
            ])
        };
        let refused = Err(AnswerRefusal::NotThisDialog);
        let type_x = || ChatAnswerKind::TypeSomething { text: text("x") };
        let digit = |n: u8| (vec![Key::Digit(n)], DialogGone);
        let transcript = include_str!("fixtures/claude--v2330-transcript-overlay.txt");
        let cases: Vec<(&str, &str, ChatAnswerKind, Result<Steps, AnswerRefusal>)> = vec![
            (
                "claude--v2330-transcript-overlay",
                transcript,
                option(1),
                Ok(vec![(vec![Key::Text(text("q"))], DialogGone)]),
            ),
            ("c23-perm-bash", c23, option(1), Ok(vec![digit(1)])),
            ("c23-perm-bash", c23, option(2), Ok(vec![digit(2)])),
            ("c23-perm-bash", c23, option(4), Ok(vec![digit(4)])),
            (
                "c23-perm-bash",
                c23,
                ChatAnswerKind::AllowWithText {
                    text: text("but print 6*8 instead"),
                },
                Ok(vec![
                    (vec![Key::Tab], SameDialog),
                    (vec![Key::Text(text("but print 6*8 instead"))], SameDialog),
                    (vec![Key::Enter], DialogGone),
                ]),
            ),
            (
                "c23-perm-bash",
                c23,
                ChatAnswerKind::DenyWithText {
                    text: text("use 6*8"),
                },
                Ok(vec![digit(4)]),
            ),
            ("v21-perm-bash", v21, option(1), Ok(vec![digit(1)])),
            ("v21-perm-bash", v21, option(3), Ok(vec![digit(3)])),
            ("v51-plan-dialog", v51, option(1), Ok(vec![digit(1)])),
            ("v51-plan-dialog", v51, option(2), Ok(vec![digit(2)])),
            (
                "v51-plan-dialog",
                v51,
                ChatAnswerKind::TypeSomething {
                    text: text("also test div(6, 3) == 2"),
                },
                Ok(vec![
                    (vec![Key::Digit(3)], SameDialog),
                    (
                        vec![Key::Text(text("also test div(6, 3) == 2"))],
                        SameDialog,
                    ),
                    (vec![Key::Enter], Any),
                ]),
            ),
            (
                "v01-start",
                v01,
                option(2),
                Ok(vec![
                    (vec![Key::Down], OptionSelected(2)),
                    (vec![Key::Enter], DialogGone),
                ]),
            ),
            (
                "v01-start",
                v01,
                option(1),
                Ok(vec![(vec![Key::Enter], DialogGone)]),
            ),
            (
                "claude--trust-prompt",
                collie_trust,
                option(1),
                Ok(vec![(vec![Key::Enter], DialogGone)]),
            ),
            (
                "claude--trust-prompt",
                collie_trust,
                option(2),
                Ok(vec![
                    (vec![Key::Down], OptionSelected(2)),
                    (vec![Key::Enter], DialogGone),
                ]),
            ),
            (
                "claude--mcp-server-prompt",
                mcp_server,
                option(1),
                Ok(vec![
                    (vec![Key::Up, Key::Up], OptionSelected(1)),
                    (vec![Key::Enter], DialogGone),
                ]),
            ),
            (
                "claude--mcp-server-prompt",
                mcp_server,
                option(3),
                Ok(vec![(vec![Key::Enter], DialogGone)]),
            ),
            (
                "v330-auto-mode",
                auto_mode,
                option(1),
                Ok(vec![enter_gone()]),
            ),
            (
                "v330-auto-mode",
                auto_mode,
                option(2),
                Ok(vec![(vec![Key::Down], OptionSelected(2)), enter_gone()]),
            ),
            (
                "v330-auto-mode-down",
                auto_mode_down,
                option(1),
                Ok(vec![(vec![Key::Up], OptionSelected(1)), enter_gone()]),
            ),
            (
                "v330-auto-mode-down",
                auto_mode_down,
                option(2),
                Ok(vec![enter_gone()]),
            ),
            (
                "v330-mcp-servers",
                servers,
                toggle(1),
                Ok(vec![space(1, false)]),
            ),
            (
                "v330-mcp-servers",
                servers,
                toggle(2),
                Ok(vec![(vec![Key::Down], OptionSelected(2)), space(2, false)]),
            ),
            (
                "v330-mcp-servers",
                servers,
                toggle(3),
                Ok(vec![
                    (vec![Key::Down; 2], OptionSelected(3)),
                    space(3, false),
                ]),
            ),
            (
                "v330-mcp-servers-down",
                servers_down,
                toggle(1),
                Ok(vec![(vec![Key::Up], OptionSelected(1)), space(1, false)]),
            ),
            (
                "v330-mcp-servers-down",
                servers_down,
                toggle(2),
                Ok(vec![space(2, false)]),
            ),
            (
                "v330-mcp-servers-down",
                servers_down,
                toggle(3),
                Ok(vec![(vec![Key::Down], OptionSelected(3)), space(3, false)]),
            ),
            (
                "v330-mcp-servers-w60",
                servers_w60,
                toggle(1),
                Ok(vec![(vec![Key::Up; 2], OptionSelected(1)), space(1, false)]),
            ),
            (
                "v330-mcp-servers-w60",
                servers_w60,
                toggle(2),
                Ok(vec![(vec![Key::Up], OptionSelected(2)), space(2, true)]),
            ),
            (
                "v330-mcp-servers-w60",
                servers_w60,
                toggle(3),
                Ok(vec![space(3, false)]),
            ),
            (
                "v330-mcp-servers-on-enable",
                servers_on_enable,
                toggle(1),
                Ok(vec![(vec![Key::Up; 3], OptionSelected(1)), space(1, false)]),
            ),
            (
                "v330-mcp-servers-on-enable",
                servers_on_enable,
                toggle(2),
                Ok(vec![(vec![Key::Up; 2], OptionSelected(2)), space(2, true)]),
            ),
            (
                "v330-mcp-servers-on-enable",
                servers_on_enable,
                toggle(3),
                Ok(vec![(vec![Key::Up], OptionSelected(3)), space(3, false)]),
            ),
            (
                "v330-mcp-servers",
                servers,
                ChatAnswerKind::Submit,
                Ok(vec![(vec![Key::Down; 3], OptionSelected(4)), enter_gone()]),
            ),
            (
                "v330-mcp-servers-w60",
                servers_w60,
                ChatAnswerKind::Submit,
                Ok(vec![(vec![Key::Down], OptionSelected(4)), enter_gone()]),
            ),
            (
                "v330-mcp-servers-on-enable",
                servers_on_enable,
                ChatAnswerKind::Submit,
                Ok(vec![enter_gone()]),
            ),
            ("v330-mcp-servers", servers, option(1), refused.clone()),
            (
                "v330-mcp-servers",
                servers,
                toggle(4),
                Err(AnswerRefusal::UnknownOption(4)),
            ),
            (
                "claude--v2330-heads-up-offer-60x20-clipped",
                offer_clipped,
                ChatAnswerKind::Reveal,
                Ok(vec![(vec![Key::CtrlX, Key::Tab], OptionsShown)]),
            ),
            (
                "claude--v2330-heads-up-offer-60x20-clipped",
                offer_clipped,
                option(1),
                Err(AnswerRefusal::UnknownOption(1)),
            ),
            (
                "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
                offer_revealed,
                ChatAnswerKind::Reveal,
                refused.clone(),
            ),
            (
                "claude--v2330-heads-up-offer-60x20-after-ctrlx-tab",
                offer_revealed,
                option(1),
                Ok(vec![(vec![Key::Digit(1)], NoticeAnswered)]),
            ),
            (
                "v152-heads-up-collapsed",
                v152_collapsed,
                ChatAnswerKind::Reveal,
                refused.clone(),
            ),
            (
                "v152-learn-more",
                v152,
                option(1),
                Ok(vec![(vec![Key::Digit(1)], NoticeAnswered)]),
            ),
            (
                "v152-learn-more",
                v152,
                option(2),
                Ok(vec![(vec![Key::Digit(2)], NoticeAnswered)]),
            ),
            (
                "v152-learn-more",
                v152,
                option(0),
                Ok(vec![(vec![Key::Digit(0)], NoticeAnswered)]),
            ),
            (
                "c23-perm-bash",
                c23,
                option(9),
                Err(AnswerRefusal::UnknownOption(9)),
            ),
            (
                "c23-perm-bash",
                c23,
                ChatAnswerKind::Toggle { number: 1 },
                Err(AnswerRefusal::NotThisDialog),
            ),
            (
                "v01-start",
                v01,
                ChatAnswerKind::AllowWithText { text: text("ok") },
                Err(AnswerRefusal::NotThisDialog),
            ),
            ("v52-plan-feedback-open", v52, type_x(), typed("x")),
            ("v53-plan-feedback-typed", v53, type_x(), typed("x")),
            ("v52-plan-feedback-open", v52, option(1), refused.clone()),
            ("v23-amend-open", v23, option(1), refused.clone()),
            (
                "v23-amend-open",
                v23,
                ChatAnswerKind::DenyWithText { text: text("x") },
                refused.clone(),
            ),
            (
                "v23-amend-open",
                v23,
                ChatAnswerKind::AllowWithText { text: text("x") },
                refused.clone(),
            ),
            ("v51-plan-dialog", v51, option(3), refused.clone()),
            (
                "v51-plan-dialog",
                v51,
                ChatAnswerKind::TypeSomething { text: text("") },
                Err(AnswerRefusal::TextEmpty),
            ),
            (
                "v31-ask-q1",
                v31,
                option(1),
                Ok(vec![(vec![Key::Digit(1)], Any)]),
            ),
            (
                "v31-ask-q1",
                v31,
                option(3),
                Ok(vec![(vec![Key::Digit(3)], Any)]),
            ),
            (
                "v31-ask-q1",
                v31,
                option(5),
                Err(AnswerRefusal::UnknownOption(5)),
            ),
            (
                "v31-ask-q1",
                v31,
                type_x(),
                Ok(vec![
                    (vec![Key::Down; 3], OptionSelected(4)),
                    (vec![Key::Text(text("A"))], SameDialogMayStay),
                    (vec![Key::Backspace], SameDialogMayStay),
                    (vec![Key::Text(text("x"))], FieldReads(4, text("x"))),
                    (vec![Key::Enter], Any),
                ]),
            ),
            (
                "v31-ask-q1",
                v31,
                ChatAnswerKind::TypeSomething { text: text("  ") },
                Err(AnswerRefusal::TextEmpty),
            ),
            (
                "v31-ask-q1",
                v31,
                ChatAnswerKind::Back,
                Ok(vec![(vec![Key::Left], Any)]),
            ),
            (
                "v31-ask-q1",
                v31,
                ChatAnswerKind::Skip,
                Ok(vec![(vec![Key::Right], Any)]),
            ),
            ("v31-ask-q1", v31, option(4), refused.clone()),
            ("v31-ask-q1", v31, toggle(1), refused.clone()),
            ("v31-ask-q1", v31, ChatAnswerKind::Submit, refused.clone()),
            // A previews step: a digit only moves the cursor, so the arrows
            // move it to the option and Enter picks it, closing the step.
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                option(1),
                Ok(vec![(vec![Key::Enter], DialogGone)]),
            ),
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                option(3),
                Ok(vec![
                    (vec![Key::Down; 2], OptionSelected(3)),
                    (vec![Key::Enter], DialogGone),
                ]),
            ),
            (
                "claude--v2330-ask-preview-multi-q1",
                preview_multi,
                option(2),
                Ok(vec![
                    (vec![Key::Down], OptionSelected(2)),
                    (vec![Key::Enter], DialogGone),
                ]),
            ),
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                toggle(1),
                refused.clone(),
            ),
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                ChatAnswerKind::Submit,
                refused.clone(),
            ),
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                type_x(),
                refused.clone(),
            ),
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                ChatAnswerKind::Back,
                refused.clone(),
            ),
            (
                "claude--v2330-ask-preview3-first",
                preview3,
                ChatAnswerKind::Skip,
                refused.clone(),
            ),
            // A Rewind prompt: the arrows move the cursor to the row and
            // Enter picks it; its Close is the last option, whatever its
            // number, and Esc is its key.
            (
                "claude--v2330-rewind-picker-code",
                rewind_picker_code,
                option(1),
                Ok(vec![
                    (vec![Key::Up; 2], OptionSelected(1)),
                    (vec![Key::Enter], Any),
                ]),
            ),
            (
                "claude--v2330-rewind-picker-code",
                rewind_picker_code,
                option(3),
                Ok(vec![(vec![Key::Enter], Any)]),
            ),
            (
                "claude--v2330-rewind-picker-code",
                rewind_picker_code,
                option(4),
                Ok(vec![(vec![Key::Esc], Any)]),
            ),
            (
                "claude--v2330-rewind-confirm-code",
                rewind_confirm_code,
                option(2),
                Ok(vec![
                    (vec![Key::Down], OptionSelected(2)),
                    (vec![Key::Enter], Any),
                ]),
            ),
            (
                "claude--v2330-rewind-confirm-code",
                rewind_confirm_code,
                option(6),
                Ok(vec![
                    (vec![Key::Down; 5], OptionSelected(6)),
                    (vec![Key::Enter], Any),
                ]),
            ),
            (
                "claude--v2330-rewind-confirm-code",
                rewind_confirm_code,
                option(7),
                Ok(vec![(vec![Key::Esc], Any)]),
            ),
            (
                "claude--v2330-rewind-confirm-code",
                rewind_confirm_code,
                toggle(1),
                refused.clone(),
            ),
            (
                "v95-rewind",
                v95_rewind,
                option(11),
                Ok(vec![(vec![Key::Esc], Any)]),
            ),
            (
                "v32-ask-q2",
                v32,
                toggle(1),
                Ok(vec![(vec![Key::Digit(1)], OptionTicked(1, true))]),
            ),
            (
                "v33-ask-q2-toggled",
                v33,
                toggle(3),
                Ok(vec![(vec![Key::Digit(3)], OptionTicked(3, false))]),
            ),
            (
                "v32-ask-q2",
                v32,
                toggle(6),
                Err(AnswerRefusal::UnknownOption(6)),
            ),
            ("v32-ask-q2", v32, option(1), refused.clone()),
            (
                "v33-ask-q2-toggled",
                v33,
                ChatAnswerKind::Submit,
                Ok(vec![
                    (vec![Key::Down; 5], SameDialog),
                    (vec![Key::Enter], Any),
                ]),
            ),
            (
                "v36-ask-other-cursor",
                v36,
                ChatAnswerKind::Submit,
                Ok(vec![(vec![Key::Down], SameDialog), (vec![Key::Enter], Any)]),
            ),
            ("v37-ask-other-typed2", v37, toggle(1), refused.clone()),
            ("v36-ask-other-cursor", v36, toggle(2), refused.clone()),
            (
                "v36-ask-other-cursor",
                v36,
                ChatAnswerKind::Back,
                refused.clone(),
            ),
            ("v38-ask-q3", v38, ChatAnswerKind::Submit, refused.clone()),
            (
                "v32-ask-q2",
                v32,
                ChatAnswerKind::TypeSomething {
                    text: text("fuzz tests"),
                },
                Ok(vec![
                    (vec![Key::Down; 4], OptionSelected(5)),
                    (vec![Key::Text(text("A"))], SameDialogMayStay),
                    (vec![Key::Backspace], SameDialogMayStay),
                    (
                        vec![Key::Text(text("fuzz tests"))],
                        FieldReads(5, text("fuzz tests")),
                    ),
                    (vec![Key::Up], OptionSelected(4)),
                ]),
            ),
            (
                "v36-ask-other-cursor",
                v36,
                ChatAnswerKind::TypeSomething {
                    text: text("fuzz tests"),
                },
                Ok(vec![
                    (vec![Key::Text(text("A"))], SameDialogMayStay),
                    (vec![Key::Backspace], SameDialogMayStay),
                    (
                        vec![Key::Text(text("fuzz tests"))],
                        FieldReads(5, text("fuzz tests")),
                    ),
                    (vec![Key::Up], OptionSelected(4)),
                ]),
            ),
            ("v38-ask-q3", v38, type_x(), refused.clone()),
            ("v42-ask-review", v42, option(1), Ok(vec![digit(1)])),
            ("v42-ask-review", v42, option(2), Ok(vec![digit(2)])),
            (
                "v42-ask-review",
                v42,
                option(3),
                Err(AnswerRefusal::UnknownOption(3)),
            ),
            ("v42-ask-review", v42, ChatAnswerKind::Back, refused.clone()),
            ("v42-ask-review", v42, type_x(), refused.clone()),
            (
                "v42-ask-review-w40-bar-scrolled",
                v42_scrolled,
                option(1),
                Ok(vec![digit(1)]),
            ),
            (
                "v42-ask-review-w40-bar-scrolled",
                v42_scrolled,
                option(2),
                Ok(vec![digit(2)]),
            ),
            (
                "v42-ask-review-w40-bar-scrolled",
                v42_scrolled,
                option(3),
                Err(AnswerRefusal::UnknownOption(3)),
            ),
        ];
        let agent = agent_registry::default_agent();
        let wrong: Vec<String> = cases
            .into_iter()
            .filter_map(|(name, capture, answer, expected)| {
                let got = recipe_for(&agent, &prompt_of(capture), &answer).map(steps);
                (got != expected)
                    .then(|| format!("{name} {answer:?}: wanted {expected:?}, got {got:?}"))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "answers built the wrong recipe:\n{}",
            wrong.join("\n")
        );
    }

    /// Whether `after` is the reading `expect` waits for, the step having
    /// been typed on `before`.
    fn holds(expect: &ScreenExpect, before: &ChatScreen, after: &ChatScreen) -> bool {
        expect_holds(expect, Some(before), Some(after))
    }

    #[test]
    fn notice_answered_cases() {
        let with_box = |mut screen: ChatScreen, composer: ComposerState| {
            screen.composer = composer;
            screen
        };
        let digit_in_box = read_capture(include_str!(
            "fixtures/claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt"
        ));
        let collapsed = read_capture(include_str!("fixtures/v152-heads-up-collapsed.txt"));
        let filled = read_capture(include_str!(
            "fixtures/v171-main-chat-in-main-draft-carried.txt"
        ));
        let revealed = read_capture(include_str!(
            "fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"
        ));
        let explained = read_capture(include_str!("fixtures/v2319-heads-up-explained.txt"));
        let mut no_prompt = with_box(revealed.clone(), ComposerState::Ready);
        no_prompt.prompt = None;
        assert_eq!(
            digit_in_box.composer,
            ComposerState::Draft,
            "F8's box holds the digit"
        );
        let cases = [
            (
                "the same notice, its empty box now holding the digit",
                with_box(digit_in_box.clone(), ComposerState::Ready),
                digit_in_box,
                false,
            ),
            (
                "Chat in main session filled the box",
                collapsed.clone(),
                filled,
                true,
            ),
            ("the notice gone, the box ready", revealed, no_prompt, true),
            (
                "the explanation, the user's draft kept",
                with_box(collapsed.clone(), ComposerState::Draft),
                with_box(explained.clone(), ComposerState::Draft),
                true,
            ),
            (
                "the explanation, an empty box now holding text",
                collapsed,
                with_box(explained, ComposerState::Draft),
                false,
            ),
        ];
        for (case, before, now, answered) in cases {
            assert_eq!(
                holds(&ScreenExpect::NoticeAnswered, &before, &now),
                answered,
                "{case}"
            );
        }
    }

    #[test]
    fn options_shown_holds_on_a_notice_with_choices() {
        let clipped = read_capture(include_str!(
            "fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt"
        ));
        let revealed = read_capture(include_str!(
            "fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"
        ));
        let question = read_capture(include_str!("fixtures/v31-ask-q1.txt"));
        let mut no_prompt = clipped.clone();
        no_prompt.prompt = None;
        let expect = ScreenExpect::OptionsShown;
        assert!(holds(&expect, &clipped, &revealed), "the revealed offer");
        assert!(!holds(&expect, &clipped, &clipped), "the clipped offer");
        assert!(!holds(&expect, &clipped, &no_prompt), "no prompt");
        assert!(
            question
                .prompt
                .as_ref()
                .is_some_and(|prompt| !prompt.options.is_empty()),
            "the question has options"
        );
        assert!(!holds(&expect, &clipped, &question), "a question");
    }

    #[test]
    fn recipe_expectations_hold_on_next_screen() {
        let cases = [
            (
                "v22-perm-bash -> v23-amend-open",
                include_str!("fixtures/v22-perm-bash.txt"),
                include_str!("fixtures/v23-amend-open.txt"),
                ChatAnswerKind::AllowWithText {
                    text: text("but print 6*8 instead"),
                },
            ),
            (
                "v51-plan-dialog -> v52-plan-feedback-open",
                include_str!("fixtures/v51-plan-dialog.txt"),
                include_str!("fixtures/v52-plan-feedback-open.txt"),
                ChatAnswerKind::TypeSomething {
                    text: text("also test div(6, 3) == 2"),
                },
            ),
            (
                "v52-plan-feedback-open -> v53-plan-feedback-typed",
                include_str!("fixtures/v52-plan-feedback-open.txt"),
                include_str!("fixtures/v53-plan-feedback-typed.txt"),
                ChatAnswerKind::TypeSomething {
                    text: text("also test div(6, 3) == 2"),
                },
            ),
            (
                "v32-ask-q2 -> v33-ask-q2-toggled (1)",
                include_str!("fixtures/v32-ask-q2.txt"),
                include_str!("fixtures/v33-ask-q2-toggled.txt"),
                toggle(1),
            ),
            (
                "v32-ask-q2 -> v33-ask-q2-toggled (3)",
                include_str!("fixtures/v32-ask-q2.txt"),
                include_str!("fixtures/v33-ask-q2-toggled.txt"),
                toggle(3),
            ),
            (
                "v31-ask-q1 -> v32-ask-q2",
                include_str!("fixtures/v31-ask-q1.txt"),
                include_str!("fixtures/v32-ask-q2.txt"),
                option(1),
            ),
        ];
        let agent = agent_registry::default_agent();
        for (pair, before, after, answer) in cases {
            let (before, after) = (read_capture(before), read_capture(after));
            let prompt = before
                .prompt
                .as_ref()
                .expect("the first capture shows a prompt");
            let recipe = recipe_for(&agent, prompt, &answer).expect("the answer has a recipe");
            let first = &recipe.steps[0].expect;
            assert!(
                holds(first, &before, &after),
                "{pair}: {first:?} does not hold"
            );
        }
    }

    /// A typed answer's text goes in a step of its own, whose expectation
    /// holds once the field shows the text, and the Enter follows in the next
    /// step: text and an Enter that reach Claude Code in one input chunk read
    /// as a paste, whose Enter is a newline in the field.
    #[test]
    fn a_typed_answers_enter_waits_for_the_text_in_the_field() {
        let v2333_q1 = include_str!("fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
        let v52 = include_str!("fixtures/v52-plan-feedback-open.txt");
        let amend = "but print 6*8 instead";
        let feedback = "also test div(6, 3) == 2";
        let cases = [
            (
                "claude--v2333-ask-ts-q1-type-cursor -> q1-typed",
                v2333_q1,
                ChatAnswerKind::TypeSomething { text: text("Teal") },
                "Teal",
                v2333_q1,
                include_str!("fixtures/claude--v2333-ask-ts-q1-typed.txt"),
            ),
            (
                "v23-amend-open -> v24-amend-typed",
                include_str!("fixtures/v22-perm-bash.txt"),
                ChatAnswerKind::AllowWithText { text: text(amend) },
                amend,
                include_str!("fixtures/v23-amend-open.txt"),
                include_str!("fixtures/v24-amend-typed.txt"),
            ),
            (
                "v52-plan-feedback-open -> v53-plan-feedback-typed",
                v52,
                ChatAnswerKind::TypeSomething {
                    text: text(feedback),
                },
                feedback,
                v52,
                include_str!("fixtures/v53-plan-feedback-typed.txt"),
            ),
        ];
        let agent = agent_registry::default_agent();
        for (case, shown, answer, value, open, typed) in cases {
            let prompt = prompt_of(shown);
            let recipe = recipe_for(&agent, &prompt, &answer).expect("the answer has a recipe");
            let at = recipe
                .steps
                .iter()
                .position(|step| step.keys == [Key::Text(text(value))])
                .expect("the text is typed in a step of its own");
            assert_eq!(
                recipe.steps.get(at + 1).map(|step| step.keys.clone()),
                Some(vec![Key::Enter]),
                "{case}: the Enter is the next step"
            );
            let expect = &recipe.steps[at].expect;
            let (open, typed) = (read_capture(open), read_capture(typed));
            assert_ne!(open, typed, "{case}: the typed text changes the reading");
            assert!(
                holds(expect, &open, &typed),
                "{case}: {expect:?} does not hold on the typed field"
            );
            let mut gone = typed.clone();
            gone.prompt = None;
            gone.composer = ComposerState::Ready;
            assert!(
                !holds(expect, &open, &gone),
                "{case}: {expect:?} holds with the prompt gone"
            );
        }
    }

    /// A `Type something` answer on each form of question Claude Code 2.1.333
    /// draws, against its captures: a single-choice question and a
    /// multi-select one, each fresh, revisited with an earlier answer in its
    /// field, and holding two rows of text. A single-choice field's Enter
    /// moves the card on. On a multi-select question the text ticks the box
    /// and the answer ends there: an Enter on the field only flips the box
    /// back, the same prompt staying up, so Up moves off the field and the
    /// question's own Submit (Down to the `Submit` row, then Enter) moves on.
    /// A field holding text is emptied first, one ctrl+u per drawn row, or
    /// the answer would run on from that text.
    #[test]
    fn a_typed_answer_fits_every_question_form() {
        use ScreenExpect::{Any, FieldReads, OptionSelected, SameDialogMayStay};
        type Steps = Vec<(Vec<Key>, ScreenExpect)>;
        const Q1: &str = include_str!("fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
        const Q1_REVISIT: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q1-revisit-type-cursor.txt");
        const Q2: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-type-cursor.txt");
        const Q2_REVISIT: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q2-revisit-type-cursor.txt");
        const Q2_WRAPPED: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q2-wrapped-type-cursor.txt");
        let emptied = |rows: usize| -> Steps {
            let mut steps = vec![
                (vec![Key::Text(text("A"))], SameDialogMayStay),
                (vec![Key::Backspace], SameDialogMayStay),
            ];
            steps.extend((0..rows).map(|_| (vec![Key::ClearLine], SameDialogMayStay)));
            steps
        };
        let single = |rows: usize, value: &str| -> Steps {
            let mut steps = emptied(rows);
            steps.push((vec![Key::Text(text(value))], FieldReads(3, text(value))));
            steps.push((vec![Key::Enter], Any));
            steps
        };
        let multi = |rows: usize, value: &str| -> Steps {
            let mut steps = emptied(rows);
            steps.push((vec![Key::Text(text(value))], FieldReads(3, text(value))));
            steps.push((vec![Key::Up], OptionSelected(2)));
            steps
        };
        let cases = [
            ("q1-type-cursor", Q1, "Teal", single(0, "Teal")),
            (
                "q1-revisit-type-cursor",
                Q1_REVISIT,
                "Cyan",
                single(1, "Cyan"),
            ),
            ("q2-type-cursor", Q2, "Fish", multi(0, "Fish")),
            (
                "q2-revisit-type-cursor",
                Q2_REVISIT,
                "Bird",
                multi(1, "Bird"),
            ),
            (
                "q2-wrapped-type-cursor",
                Q2_WRAPPED,
                "Bird",
                multi(2, "Bird"),
            ),
        ];
        let agent = agent_registry::default_agent();
        for (case, shown, value, want) in cases {
            let answer = ChatAnswerKind::TypeSomething { text: text(value) };
            let steps: Steps = recipe_for(&agent, &prompt_of(shown), &answer)
                .expect("the answer has a recipe")
                .steps
                .into_iter()
                .map(|step| (step.keys, step.expect))
                .collect();
            assert_eq!(steps, want, "{case}");
        }
    }

    /// The captures behind [`a_typed_answer_fits_every_question_form`]'s
    /// recipes: on a multi-select question the typed text ticks the box, an
    /// Enter on the field flips it back with the same prompt up, and Enter on
    /// the `Submit` row moves on to the review, that row being no option's
    /// description; on a single-choice question Enter moves on.
    #[test]
    fn a_typed_answers_captures_hold_its_steps() {
        use ScreenExpect::{OptionTicked, SameDialog};
        const Q1: &str = include_str!("fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
        const Q1_TYPED: &str = include_str!("fixtures/claude--v2333-ask-ts-q1-typed.txt");
        const Q2_FIRST: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-first.txt");
        const Q2: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-type-cursor.txt");
        const Q2_TICKED: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-typed-ticked.txt");
        const Q2_UNTICKED: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q2-typed-enter-unticked.txt");
        const Q2_SUBMIT_ROW: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-submit-row.txt");
        const REVIEW: &str = include_str!("fixtures/claude--v2333-ask-ts-review.txt");
        let field = |screen: &ChatScreen| {
            screen
                .prompt
                .as_ref()
                .and_then(|prompt| prompt.options.last())
                .cloned()
                .expect("the question has options")
        };
        let identity = |screen: &ChatScreen| screen.prompt.as_ref().map(prompt_identity);
        let q2 = read_capture(Q2);
        assert_eq!(
            field(&q2).description,
            None,
            "the Submit row under the last option is not its description"
        );
        let (ticked, unticked) = (read_capture(Q2_TICKED), read_capture(Q2_UNTICKED));
        assert!(
            holds(&OptionTicked(3, true), &q2, &ticked),
            "the text ticks the field"
        );
        assert!(!field(&unticked).selected, "Enter on the field unticks it");
        assert_eq!(
            identity(&ticked),
            identity(&unticked),
            "Enter on the field leaves the same prompt up"
        );
        let submit_row = read_capture(Q2_SUBMIT_ROW);
        assert!(
            holds(&SameDialog, &ticked, &submit_row),
            "Down reaches the Submit row"
        );
        assert_eq!(
            submit_row.prompt.as_ref().and_then(|prompt| prompt.cursor),
            None
        );
        let review = read_capture(REVIEW);
        assert_eq!(
            review.prompt.as_ref().map(|prompt| prompt.kind.clone()),
            Some(ChatPromptKind::Review),
            "Enter on the Submit row moves on to the review"
        );
        let (q1, q1_typed) = (read_capture(Q1), read_capture(Q1_TYPED));
        assert!(
            holds(&SameDialog, &q1, &q1_typed),
            "the text shows in the field"
        );
        assert_ne!(
            identity(&q1_typed),
            identity(&read_capture(Q2_FIRST)),
            "Enter on a single-choice field moves on to the next question"
        );
    }

    /// A typed answer's text step waits for the field to read exactly the
    /// typed text: a field that kept older text past the cursor reads more
    /// than the answer, so the step must not hold and the recipe stops
    /// before its Enter or tick sends a mixed answer.
    #[test]
    fn a_typed_answer_stops_on_a_field_that_keeps_old_text() {
        const Q1_REVISIT: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q1-revisit-type-cursor.txt");
        const Q2_REVISIT: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q2-revisit-type-cursor.txt");
        const Q2_WRAPPED: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q2-wrapped-type-cursor.txt");
        const ROW1: &str = "going a very long answer that keeps going a very long answer that keeps going a very long answer that keeps";
        const ROW2: &str = "going a very long answer that keeps going";
        let agent = agent_registry::default_agent();
        let text_step = |shown: &str, value: &str| -> ScreenExpect {
            let answer = ChatAnswerKind::TypeSomething { text: text(value) };
            let recipe = recipe_for(&agent, &prompt_of(shown), &answer).expect("a recipe");
            recipe
                .steps
                .into_iter()
                .find(|step| step.keys == [Key::Text(text(value))])
                .expect("the text is a step of its own")
                .expect
        };
        let single = text_step(Q1_REVISIT, "Bird");
        let revisited = read_capture(&Q1_REVISIT.replace("Teal", "Bird"));
        assert!(
            holds(&single, &read_capture(Q1_REVISIT), &revisited),
            "{single:?} does not hold on the revisited field's trailing ✔"
        );
        let multi = text_step(Q2_REVISIT, "Bird");
        let shown = read_capture(Q2_REVISIT);
        let mixed = read_capture(&Q2_REVISIT.replace("Fish", "BirdCyan"));
        assert!(
            !holds(&multi, &shown, &mixed),
            "{multi:?} holds on a field still holding text past the answer"
        );
        let typed = read_capture(&Q2_REVISIT.replace("Fish", "Bird"));
        assert!(
            holds(&multi, &shown, &typed),
            "{multi:?} does not hold on the field that reads the answer"
        );
        let wrapped = text_step(Q2_WRAPPED, &format!("{ROW1} {ROW2}"));
        let shown = read_capture(Q2_WRAPPED);
        assert!(
            holds(&wrapped, &shown, &shown),
            "{wrapped:?} does not hold on a field wrapped over two rows"
        );
        let extra = read_capture(&Q2_WRAPPED.replace(
            "that keeps going\n     Submit",
            "that keeps going extra\n     Submit",
        ));
        assert!(
            !holds(&wrapped, &shown, &extra),
            "{wrapped:?} holds on a wrapped field with a word the answer does not have"
        );
    }

    /// The `FieldReads` expectation itself: the field's drawn rows with all
    /// whitespace removed, a revisited answer's trailing ✔ dropped, a word
    /// split across rows read whole, and a pick-several box that must be
    /// ticked.
    #[test]
    fn field_reads_holds_on_the_typed_text() {
        const Q1_REVISIT: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q1-revisit-type-cursor.txt");
        const Q1_EMPTY: &str = include_str!("fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
        const Q2_TICKED: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-typed-ticked.txt");
        const Q2_UNTICKED: &str =
            include_str!("fixtures/claude--v2333-ask-ts-q2-typed-enter-unticked.txt");
        let reads = |shown: &str, value: &str| {
            let screen = read_capture(shown);
            expect_holds(
                &ScreenExpect::FieldReads(3, text(value)),
                None,
                Some(&screen),
            )
        };
        let revisited = Q1_REVISIT.replace("Teal", "Bird");
        assert!(
            reads(&revisited, "Bird"),
            "a revisited answer's ✔ is dropped"
        );
        assert!(!reads(&revisited, "Bir"), "a prefix is not the answer");
        assert!(!reads(Q1_EMPTY, "Bird"), "the empty field reads its label");
        assert!(
            reads(Q2_TICKED, "Fish"),
            "a ticked pick-several field holds"
        );
        assert!(
            !reads(Q2_UNTICKED, "Fish"),
            "an unticked pick-several field does not"
        );
        let mut split_word = read_capture(Q2_TICKED);
        let field = split_word
            .prompt
            .as_mut()
            .and_then(|prompt| prompt.options.last_mut())
            .expect("the question has a field");
        field.label = "averylongwor".to_owned();
        field.description = Some("d".to_owned());
        assert!(
            expect_holds(
                &ScreenExpect::FieldReads(3, text("averylongword")),
                None,
                Some(&split_word)
            ),
            "a word split across rows reads whole"
        );
    }

    /// A `✔` that is the answer's own text is kept: only a revisited
    /// single-choice answer's trailing tick is the marker, so a pick-several
    /// field never loses it and a fresh single-choice field reads either way.
    #[test]
    fn field_reads_keeps_a_check_that_is_the_answers_own() {
        const Q1_EMPTY: &str = include_str!("fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
        const Q2_TICKED: &str = include_str!("fixtures/claude--v2333-ask-ts-q2-typed-ticked.txt");
        let retitled = |shown: &str, label: &str| {
            let mut screen = read_capture(shown);
            screen
                .prompt
                .as_mut()
                .and_then(|prompt| prompt.options.last_mut())
                .expect("the question has a field")
                .label = label.to_owned();
            screen
        };
        let reads = |screen: &ChatScreen, value: &str| {
            expect_holds(
                &ScreenExpect::FieldReads(3, text(value)),
                None,
                Some(screen),
            )
        };
        let single = retitled(Q1_EMPTY, "done ✔");
        assert!(
            reads(&single, "done ✔"),
            "a fresh single-choice field keeps its own ✔"
        );
        let ticked = retitled(Q2_TICKED, "done ✔");
        assert!(
            reads(&ticked, "done ✔"),
            "a ticked pick-several field keeps its own ✔"
        );
    }

    #[test]
    fn a_wrapped_cui_card_reads_as_vanilla() {
        let without_descriptions = |text: &str| {
            let mut screen = read_capture(text);
            if let Some(prompt) = screen.prompt.as_mut() {
                for option in &mut prompt.options {
                    option.description = None;
                }
            }
            screen
        };
        let cui = without_descriptions(include_str!("fixtures/c31-ask-q1.txt"));
        assert!(cui.prompt.is_some(), "c31-ask-q1 reads a question");
        assert_eq!(
            cui,
            without_descriptions(include_str!("fixtures/v31-ask-q1.txt"))
        );
    }

    #[test]
    fn a_prompt_read_twice_has_one_identity() {
        let v21 = include_str!("fixtures/v21-perm-bash.txt");
        assert_eq!(
            prompt_identity(&prompt_of(v21)),
            prompt_identity(&prompt_of(v21))
        );
    }

    #[test]
    fn opening_the_amend_field_keeps_the_identity() {
        assert_eq!(
            prompt_identity(&prompt_of(include_str!("fixtures/v22-perm-bash.txt"))),
            prompt_identity(&prompt_of(include_str!("fixtures/v23-amend-open.txt")))
        );
    }

    #[test]
    fn a_plan_and_a_permission_differ() {
        assert_ne!(
            prompt_identity(&prompt_of(include_str!("fixtures/v51-plan-dialog.txt"))),
            prompt_identity(&prompt_of(include_str!("fixtures/v21-perm-bash.txt")))
        );
    }

    /// The draft a capture reads as by Claude's plugin.
    fn draft_of(text: &str) -> Option<DraftReading> {
        read_draft(&agent_registry::default_agent(), &screen_from(text))
    }

    /// The draft a capture reads as on a screen exactly as tall as the
    /// capture, for a reading that depends on the box's height cap.
    fn draft_at_height_of(text: &str) -> Option<DraftReading> {
        read_draft(&agent_registry::default_agent(), &screen_at_height(text))
    }

    #[test]
    fn a_one_line_draft_reads_its_text() {
        let draft = draft_of(include_str!("fixtures/claude--draft-one-line.txt")).expect("a draft");
        assert_eq!(draft.text, "add a done command to todo.py");
        assert_eq!(draft.rows, 1);
        assert!(!draft.pasted);
        assert!(draft.whole);
    }

    #[test]
    fn a_wrapped_row_joins_its_draft() {
        let draft = draft_of(include_str!("fixtures/claude--draft-wrapped.txt")).expect("a draft");
        assert_eq!(
            draft.text,
            "add a done command to todo.py that takes the index of an item, marks it as finished \
             in todo.json, and prints the item with a check mark so the user can see what \
             changed; keep the list command showing done items last"
        );
        assert_eq!(draft.rows, 2);
    }

    #[test]
    fn a_typed_newline_stays_a_line_break() {
        let draft =
            draft_of(include_str!("fixtures/claude--draft-two-lines.txt")).expect("a draft");
        assert_eq!(draft.text, "add a done command\nthen a list command");
        assert_eq!(draft.rows, 2);
    }

    #[test]
    fn a_ten_row_draft_keeps_its_lines() {
        let draft = draft_of(include_str!("fixtures/claude--draft-ten-rows.txt")).expect("a draft");
        assert_eq!(
            draft.text,
            "step one: read README.md\nstep two: write todo.py\nstep three: add the add command\n\
             step four: add the list command\nstep five: add the done command\nstep six: store \
             items in todo.json\nstep seven: handle a missing file\nstep eight: print a check \
             mark for done items\nstep nine: write a short usage line\nstep ten: run it once"
        );
        assert_eq!(draft.rows, 10);
        assert!(draft.whole);
    }

    #[test]
    fn a_scrolled_draft_is_not_whole() {
        let draft = draft_of(include_str!("fixtures/claude--draft-scrolled.txt")).expect("a draft");
        assert_eq!(draft.rows, 15);
        assert!(!draft.whole);
        assert!(draft.text.starts_with("line 31"));
    }

    #[test]
    fn a_box_at_its_tallest_on_24_rows_may_be_scrolled() {
        let draft = draft_at_height_of(include_str!("fixtures/claude--draft-tallest-24.txt"))
            .expect("a draft");
        assert_eq!(draft.rows, 7);
        assert!(!draft.whole);
        assert_eq!(
            draft.text,
            "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7"
        );
    }

    #[test]
    fn a_scrolled_draft_on_24_rows_is_not_whole() {
        let draft = draft_at_height_of(include_str!("fixtures/claude--draft-scrolled-24.txt"))
            .expect("a draft");
        assert_eq!(draft.rows, 7);
        assert!(!draft.whole);
        assert_eq!(
            draft.text,
            "line 8\nline 9\nline 10\nline 11\nline 12\nline 13\nline 14"
        );
    }

    #[test]
    fn a_box_at_its_tallest_on_30_rows_may_be_scrolled() {
        let draft = draft_at_height_of(include_str!("fixtures/claude--draft-tallest-30.txt"))
            .expect("a draft");
        assert_eq!(draft.rows, 10);
        assert!(!draft.whole);
        assert_eq!(
            draft.text,
            "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\nline 10"
        );
    }

    #[test]
    fn a_scrolled_draft_on_30_rows_is_not_whole() {
        let draft = draft_at_height_of(include_str!("fixtures/claude--draft-scrolled-30.txt"))
            .expect("a draft");
        assert_eq!(draft.rows, 10);
        assert!(!draft.whole);
        assert_eq!(
            draft.text,
            "line 11\nline 12\nline 13\nline 14\nline 15\nline 16\nline 17\nline 18\nline 19\nline 20"
        );
    }

    #[test]
    fn a_pasted_draft_is_not_the_whole_text() {
        let draft = draft_of(include_str!("fixtures/claude--draft-pasted.txt")).expect("a draft");
        assert_eq!(
            draft.text,
            "fix these: [Pasted text #1 +40 lines]  then sort them"
        );
        assert!(draft.pasted);
        assert!(
            draft_of(include_str!("fixtures/v186-main-image-draft.txt"))
                .expect("a draft")
                .pasted
        );
    }

    #[test]
    fn an_idle_or_suggesting_box_is_no_draft() {
        for capture in [
            include_str!("fixtures/claude--fresh-idle.txt"),
            include_str!("fixtures/v03-ready.txt"),
            include_str!("fixtures/claude--suggestion.txt"),
        ] {
            assert_eq!(draft_of(capture), None);
        }
    }

    #[test]
    fn a_clear_hint_above_the_box_is_no_draft() {
        let capture = include_str!("fixtures/claude--draft-one-line.txt");
        let mut lines: Vec<&str> = capture.lines().collect();
        let draft_row = lines
            .iter()
            .position(|line| line.contains("add a done command"))
            .expect("the capture holds the draft's row");
        lines.insert(draft_row - 1, "  Ctrl+Y to paste deleted text");
        let hinted = screen_from(&lines.join("\n"));
        let plain = screen_from(capture);
        let agent = agent_registry::default_agent();
        assert_eq!(read_draft(&agent, &hinted), read_draft(&agent, &plain));
        assert_eq!(
            read(&agent, &hinted).expect("a reading").composer,
            read(&agent, &plain).expect("a reading").composer
        );
    }
}
