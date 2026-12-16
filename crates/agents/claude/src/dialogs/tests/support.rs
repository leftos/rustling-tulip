//! Helpers more than one test file uses: rows, captures, and the prompts and
//! answers built from them.

use agent_api::DraftReading;
use protocol::{ChatAnswerKind, ChatPrompt, ChatScreen};

use crate::dialogs::{read, read_draft};

/// The rows of a capture.
pub(super) fn capture(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

/// The prompt a capture shows.
pub(super) fn prompt_in(text: &str) -> ChatPrompt {
    read(&capture(text))
        .prompt
        .expect("the capture shows a prompt")
}

/// The answer that picks option `number`.
pub(super) fn pick(number: u32) -> ChatAnswerKind {
    ChatAnswerKind::Option { number }
}

/// The rows of a screen 40 columns wide.
pub(super) fn rows(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|&line| line.to_owned()).collect()
}

/// A full-width rule.
pub(super) fn rule() -> String {
    "─".repeat(40)
}

/// An input box holding `body`, under `above`.
pub(super) fn boxed(above: &[&str], body: &[&str]) -> Vec<String> {
    let mut screen = rows(above);
    screen.push(rule());
    screen.extend(rows(body));
    screen.push(rule());
    screen.push("  ? for shortcuts".to_owned());
    screen
}

/// `screen` read as a draft with nothing drawn dim.
pub(super) fn draft_of(screen: &[String]) -> Option<DraftReading> {
    read_draft(screen, &vec![String::new(); screen.len()])
}

/// A permission dialog with `options` and `footer` (none for a frame
/// still being drawn).
pub(super) fn permission(options: &[&str], footer: Option<&str>) -> Vec<String> {
    let mut screen = rows(&["● Update(calc.py)"]);
    screen.push(rule());
    screen.extend(rows(&[
        " Edit file",
        " calc.py",
        " Do you want to make this edit to calc.py?",
    ]));
    screen.extend(rows(options));
    screen.extend(footer.map(str::to_owned));
    screen
}

pub(super) fn labels(screen: &ChatScreen) -> Vec<(u32, String)> {
    let prompt = screen.prompt.as_ref().expect("a prompt");
    prompt
        .options
        .iter()
        .map(|option| (option.number, option.label.clone()))
        .collect()
}

/// An `AskUserQuestion` step with `options` under a tab bar of two
/// questions, neither answered, then the rule, `Chat about this` and the
/// footer.
pub(super) fn ask(options: &[&str]) -> Vec<String> {
    let mut screen = vec![rule()];
    screen.extend(rows(&[
        "←  ☐ Next fn  ☐ Tests  ✔ Submit  →",
        "",
        "Which tests?",
        "",
    ]));
    screen.extend(rows(options));
    screen.push(rule());
    screen.extend(rows(&[
        "  9. Chat about this",
        "",
        "Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
    ]));
    screen
}

/// The prompt `screen` shows.
pub(super) fn question(screen: &[String]) -> ChatPrompt {
    read(screen).prompt.expect("a question prompt")
}
