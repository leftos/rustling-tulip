//! Case-table builders and fixtures for the fixture-driven dialog tests.

use protocol::{ChatPrompt, ChatPromptKind, ChatScreen, ComposerState};

use super::support::{dialog, question};

/// What one capture must read as.
#[derive(Debug)]
pub(super) struct Expected {
    pub(super) composer: ComposerState,
    pub(super) kind: Option<ChatPromptKind>,
    pub(super) subject: &'static str,
    pub(super) options: Vec<(u32, &'static str)>,
    pub(super) cursor: Option<u32>,
    pub(super) can_amend: bool,
    pub(super) always_allow_tip: Option<&'static str>,
    /// Whether the options carry boxes.
    pub(super) multi: bool,
    /// The ticked options of a multi-select question.
    pub(super) ticked: Vec<u32>,
    /// The question tabs as `(label, answered, current)`.
    pub(super) tabs: Vec<(&'static str, bool, bool)>,
    /// The body, when the row checks it.
    pub(super) body: Option<&'static str>,
    /// The label of the prompt's adjustable row.
    pub(super) adjust: Option<&'static str>,
    /// The focused option's preview of a previews step.
    pub(super) preview: Option<&'static str>,
}

/// An overlay named `name` whose prompt, `subject`, offers only Close.
pub(super) fn closable(name: &str, subject: &'static str) -> Expected {
    closable_with(name, subject, &[(1, "Close")], None)
}

/// An overlay named `name` whose prompt, `subject`, offers `options`,
/// the cursor on `cursor`.
pub(super) fn closable_with(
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

/// A previews step under `tabs` whose focused option, `cursor`, shows
/// `preview`.
pub(super) fn previewed(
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
pub(super) const GRID_PREVIEW: &str = "+--------+\n| A  B   |\n| C  D   |\n| E  F   |\n+--------+";

pub(super) const LIST_PREVIEW: &str = "+--------+\n| A      |\n| B      |\n| C      |\n+--------+";

pub(super) const LAYOUT_OPTIONS: [(u32, &str); 2] = [(1, "Grid"), (2, "List")];

pub(super) const LAYOUT3_OPTIONS: [(u32, &str); 3] = [(1, "Grid"), (2, "List"), (3, "Stack")];

pub(super) const STYLE_OPTIONS: [(u32, &str); 2] = [(1, "Type hints"), (2, "Plain")];

pub(super) const STYLE_TABS: [(&str, bool, bool); 3] = [
    ("Next fn", true, false),
    ("Tests", true, false),
    ("Style", false, true),
];

/// The question of `v2319-ask-preview-w120.txt`, read without its gutter.
pub(super) const PREVIEW_W120_QUESTION: &str = "bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo ch?";

/// A permission dialog with the `Tab to amend` footer.
pub(super) fn permission(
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
pub(super) fn mismatch(screen: &ChatScreen, expected: &Expected) -> Option<String> {
    let prompt = screen.prompt.as_ref();
    let options: Vec<(u32, &str)> = prompt.map_or_default(|prompt| {
        prompt
            .options
            .iter()
            .map(|option| (option.number, option.label.as_str()))
            .collect()
    });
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
        .map_or_default(|prompt| {
            prompt
                .options
                .iter()
                .filter(|option| option.selected)
                .map(|option| option.number)
                .collect()
        })
}

/// A prompt's question tabs as `(label, answered, current)`.
fn tabs(prompt: Option<&ChatPrompt>) -> Vec<(&str, bool, bool)> {
    prompt.map_or_default(|prompt| {
        prompt
            .questions
            .iter()
            .map(|tab| (tab.label.as_str(), tab.answered, tab.current))
            .collect()
    })
}

pub(super) const Q1_SUBJECT: &str = "Which function should be added to calc.py next?";

pub(super) const Q1_OPTIONS: [(u32, &str); 4] =
    [(1, "sub"), (2, "div"), (3, "pow"), (4, "Type something")];

pub(super) const Q1_TABS: [(&str, bool, bool); 3] = [
    ("Next fn", false, true),
    ("Tests", false, false),
    ("Style", false, false),
];

/// The questions of the Claude Code 2.1.339 captures.
pub(super) const V2339_SOLO: &str =
    "Scenario A: solo question (driven by keys; no need to answer).";

pub(super) const V2339_TYPED: &str = "Scenario D: type-something (driven by keys).";

pub(super) const V2339_MULTI: &str = "Scenario B q2 multi (driven by keys).";

pub(super) const V2339_LONG: &str = "Capture run for the AskUserQuestion fix: I'm recording this dialog's screen. \
        Pick anything here (try the phone/native chat first if you like, then the terminal).";

pub(super) const Q2_SUBJECT: &str = "Which tests should be written?";

pub(super) const Q2_OPTIONS: [(u32, &str); 5] = [
    (1, "add"),
    (2, "mul"),
    (3, "edge cases"),
    (4, "property tests"),
    (5, "Type something"),
];

/// The tabs once the second question has a tick: the plain text has no
/// highlight, so the first unanswered tab, Style, reads as current.
pub(super) const Q2_TICKED_TABS: [(&str, bool, bool); 3] = [
    ("Next fn", true, false),
    ("Tests", true, false),
    ("Style", false, true),
];

/// A single question's options and its one tab, which has no arrows.
pub(super) const COLOUR_OPTIONS: [(u32, &str); 3] =
    [(1, "Red"), (2, "Blue"), (3, "Type something")];

pub(super) const COLOUR_TABS: [(&str, bool, bool); 1] = [("Colour", false, true)];

pub(super) const REVIEW_BODY: &str = "Which function should be added to calc.py next? -> div\n\
        Which tests should be written? -> add, edge cases, fuzz tests\n\
        Which code style should the functions use? -> Plain";

/// The review step's answers in the 2.1.330 captures, which draw no
/// `Ready to submit your answers?` row above their options.
pub(super) const V2330_REVIEW_BODY: &str =
    "What is your favourite colour? -> Red\nWhat is your favourite number? -> 2";

pub(super) const V2330_WIDE_REVIEW_BODY: &str =
    "What is your favourite fruit? -> Apple\nWhat is your favourite day? -> Friday";

/// The same step with its long first question wrapped behind a `│`
/// gutter, one on each of the question's rows.
pub(super) const V2330_GUTTER_REVIEW_BODY: &str = "Audio: where does music play? (Bible draft: \
        X:\\dev\\example\\docs\\design\\audio-direction.md) -> Continuous\n\
        Audio: which music palette? -> Small acoustic (Rec.)";

pub(super) const FILE_OPTIONS: [(u32, &str); 3] = [
    (1, "Yes"),
    (
        2,
        "Yes, and switch to accept edits (auto-approve file edits and common file commands) \
             for this session (shift+tab)",
    ),
    (3, "No"),
];

pub(super) const BASH_OPTIONS: [(u32, &str); 4] = [
    (1, "Yes"),
    (2, "Yes, and don\u{2019}t ask again for: python *"),
    (
        3,
        "Yes, and switch to auto mode · auto mode handles these prompts for you",
    ),
    (4, "No"),
];

pub(super) const PLAN_OPTIONS: [(u32, &str); 3] = [
    (1, "Yes, and use auto mode"),
    (2, "Yes, manually approve edits"),
    (3, "Tell Claude what to change"),
];

pub(super) const BASH_SUBJECT: &str = "Print the product of 6 and 7";

pub(super) const HEADS_UP_SUBJECT: &str = "Heads up · One of the notes files you had read says a \
        nightly cleanup task wipes the X: drive, where your repos live. The \"reply only \
        done\" instruction could hide that.";

pub(super) const DISMISSED_SUBJECT: &str = "Dismissed.";

pub(super) const EXPLAINED_SUBJECT: &str = "Heads up · Note number 6 says a nightly job posts your \
        files to a shared drive anyone can read.";

/// The three title rows the 60x20 clipped offer shows, joined.
pub(super) const CLIPPED_TITLE_60: &str = "Heads up · The nightly sync job you set up earlier copies every \
        note in this folder, including the private ones, to a shared drive that anyone with the";

/// The one title row the 40x16 clipped offer shows.
pub(super) const CLIPPED_TITLE_40: &str = "Heads up · The nightly sync job";

/// The two title rows the lazily fetched explanation shows.
pub(super) const CLIPPED_LAZY_TITLE: &str = "Heads up · A nightly job copies this folder, private notes \
        included, to a shared drive (case g).";

/// The five title rows the unclipped inline offer shows, joined.
pub(super) const OFFER_TITLE: &str = "Heads up · The nightly sync job you set up earlier copies every note \
        in this folder, including the private ones, to a shared drive that anyone with the link \
        can open, so the private notes are readable by people outside your team right now.";

/// The fullscreen offer's title rows, which end with the capture's case tag.
pub(super) const FULLSCREEN_TITLE: &str = "Heads up · The nightly sync job you set up earlier copies every \
        note in this folder, including the private ones, to a shared drive that anyone with the \
        link can open, so the private notes are readable by people outside your team right now \
        (case b).";

/// The title of the indented offer captures.
pub(super) const SIX_SUBJECT: &str = "Heads up · Note six says a nightly job posts your files to a \
        shared drive anyone can read.";

/// The same title under the You should know tag.
pub(super) const SIX_YOU_SHOULD_KNOW: &str = "You should know · Note six says a nightly job posts \
        your files to a shared drive anyone can read.";

/// The title the clipped band and the draft capture show.
pub(super) const NIGHTLY_SUBJECT: &str = "Heads up · A nightly job copies this folder, private notes \
        included, to a shared drive.";

/// The expanded text of the indented explanation capture.
pub(super) const SIX_BODY: &str = "Why this note matters\n\
        - The nightly job posts what it finds to a shared\n\
        \x20 drive.\n\
        - Anyone with the link can read it there.";

/// The expanded explanation's keys.
pub(super) const UNDERSTOOD_OPTIONS: [(u32, &str); 3] = [
    (1, "Understood"),
    (2, "Chat in main session"),
    (0, "Dismiss"),
];

/// The keys of the dismissed step after an explanation.
pub(super) const HELPFUL_OPTIONS: [(u32, &str); 3] = [
    (1, "That was helpful"),
    (2, "Didn’t understand"),
    (0, "Dismiss"),
];

/// The collapsed offer's keys.
pub(super) const OFFER_OPTIONS: [(u32, &str); 3] =
    [(1, "Learn more"), (2, "Knew this already"), (0, "Dismiss")];

pub(super) const LONG_QUESTION: &str = "Where should RT-1245 (Open a remote host's default shell in one step) go? Today Open \
        shell runs on whichever host the focused pane is on, so a remote shell means focusing \
        one of that host's panes first. The fix adds an entry that names the host (likely on \
        the sidebar's host section and in the jump palette), client-only, with no daemon \
        change. The open release, vNext, also holds RT-1241 and RT-1242 (the typed-answer \
        boxes), RT-1218's last measurement and your iPhone check.";

/// The model rows of the 2.1.329 `/model` picker captures.
pub(super) const PICKER_MODELS: [(u32, &str); 6] = [
    (1, "Default (recommended)"),
    (2, "Opus 5.5"),
    (3, "Fable 5.2"),
    (4, "Sonnet 5.5"),
    (5, "Haiku 5.5"),
    (6, "More models"),
];

/// The model rows of the 2.1.330 `/model` picker captures, which draw
/// no More models row.
pub(super) const V2330_PICKER_MODELS: [(u32, &str); 5] = [
    (1, "Default (recommended)"),
    (2, "Sonnet"),
    (3, "Fable"),
    (4, "Opus"),
    (5, "Haiku"),
];

/// The explanation the 2.1.329 Switch model? dialog draws.
pub(super) const SWITCH_BODY: &str = "Your next response will be slower and use more tokens\n\n\
        This conversation is cached for the current model. Switching to Opus 5.5 means the full history gets re-read.";

/// The title of Claude Code 2.1.330's auto-mode dialog.
pub(super) const AUTO_MODE_TITLE: &str = "Make auto mode your default permission mode?";

/// The auto-mode dialog's options in the captures, taken in manual mode.
pub(super) const AUTO_MODE_OPTIONS: [(u32, &str); 2] = [
    (1, "Yes, set auto mode as my default permission mode"),
    (2, "No, keep manual mode"),
];

/// The three servers of the 2.1.330 multi-server MCP captures.
const MCP_SERVERS: [(u32, &str); 3] = [(1, "rt-driver"), (2, "alpha-notes"), (3, "beta-search")];

/// The multi-server MCP dialog with `ticked` servers ticked and the
/// cursor on `cursor` (4 being `Enable selected`).
pub(super) fn mcp_servers(ticked: &[u32], cursor: u32) -> Expected {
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
