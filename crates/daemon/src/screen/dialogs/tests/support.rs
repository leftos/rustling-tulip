//! Shared helpers for the screen dialog tests: captures, readings, and prompt builders.

use agent_api::{Key, ScreenExpect, ViewReading};
use protocol::{ChatAnswerKind, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState};

use super::dialog_cases::Expected;
use crate::screen::dialogs::{expect_holds, read, read_view};
use crate::screen::fixture_screen::screen_from;

/// The chat reading of a capture by Claude's plugin.
pub(super) fn read_capture(text: &str) -> ChatScreen {
    read(&agent_registry::default_agent(), &screen_from(text))
        .expect("Claude's plugin reads chat screens")
}

/// The prompt a capture shows.
pub(super) fn prompt_of(text: &str) -> ChatPrompt {
    read_capture(text)
        .prompt
        .expect("the capture shows a prompt")
}

/// A screen with no prompt and the input box in `composer`.
pub(super) fn no_prompt(composer: ComposerState) -> Expected {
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

/// A dialog of `kind` that owns the keyboard.
pub(super) fn dialog(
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
pub(super) fn question(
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

/// The view reading of a capture by Claude's plugin.
pub(super) fn view_of(text: &str) -> ViewReading {
    read_view(&agent_registry::default_agent(), &screen_from(text))
        .expect("Claude's plugin reads views")
}

/// A recipe's steps as `(keys, expect)` pairs.
pub(super) type Steps = Vec<(Vec<Key>, ScreenExpect)>;

pub(super) fn option(number: u32) -> ChatAnswerKind {
    ChatAnswerKind::Option { number }
}

pub(super) fn toggle(number: u32) -> ChatAnswerKind {
    ChatAnswerKind::Toggle { number }
}

pub(super) fn text(value: &str) -> String {
    value.to_owned()
}

/// Whether `after` is the reading `expect` waits for, the step having
/// been typed on `before`.
pub(super) fn holds(expect: &ScreenExpect, before: &ChatScreen, after: &ChatScreen) -> bool {
    expect_holds(expect, Some(before), Some(after))
}
