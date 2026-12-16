//! Answers typed as text, and the rules and footers that bound a dialog.

use agent_api::{AnswerRefusal, Key};
use protocol::{ChatAnswerKind, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState};

use super::support::{ask, labels, permission, question, rows, rule};
use crate::dialogs::{read, recipe};

/// The answers that type `text` into a field: a question's Type
/// something, a plan's feedback and a permission's allow-with-text, each
/// with a prompt it fits.
fn text_answers(text: &str) -> Vec<(&'static str, ChatPrompt, ChatAnswerKind)> {
    let mut plan = rows(&[
        "   Ready to code?",
        "",
        "   Here is Claude's plan:",
        "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        "   Add div to calc.py",
        "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
    ]);
    plan.push(format!("  {}", "─".repeat(90)));
    plan.extend(rows(&[
        "   Claude has written up a plan and is ready to execute. Would you like to proceed?",
        "",
        "   ❯ 1. Yes, and use auto mode",
        "     2. Yes, manually approve edits",
        "     3. Tell Claude what to change",
        "        shift+tab to approve with this feedback",
        "",
        "   ctrl+g to edit in Notepad · ~\\.claude\\plans\\plan.md",
    ]));
    let plan = read(&plan).prompt.expect("a plan prompt");
    let allow = read(&permission(
        &[" ❯ 1. Yes", "   2. No"],
        Some(" Esc to cancel · Tab to amend"),
    ))
    .prompt
    .expect("a permission prompt");
    let type_something = question(&ask(&["❯ 1. sub", "  2. div", "  3. Type something."]));
    let text = text.to_owned();
    vec![
        (
            "type something",
            type_something,
            ChatAnswerKind::TypeSomething { text: text.clone() },
        ),
        (
            "plan feedback",
            plan,
            ChatAnswerKind::TypeSomething { text: text.clone() },
        ),
        (
            "allow with text",
            allow,
            ChatAnswerKind::AllowWithText { text },
        ),
    ]
}

#[test]
fn typed_text_with_a_control_character_is_refused() {
    for text in ["a\x1b[Bb", "a\rb", "a\nb", "a\tb", "a\x7fb", "a\u{9b}b"] {
        for (name, prompt, answer) in text_answers(text) {
            assert_eq!(
                recipe(&prompt, &answer),
                Err(AnswerRefusal::ControlCharacter),
                "{name}: {text:?}"
            );
        }
    }
}

#[test]
fn plain_and_unicode_typed_text_is_typed() {
    for text in ["use 6*8 instead", "café ✓ — ok"] {
        for (name, prompt, answer) in text_answers(text) {
            // The last two steps, last first.
            let typed = recipe(&prompt, &answer).map(|recipe| {
                let steps = recipe.steps.into_iter().rev().take(2);
                steps.map(|step| step.keys).collect::<Vec<_>>()
            });
            assert_eq!(
                typed,
                Ok(vec![vec![Key::Enter], vec![Key::Text(text.to_owned())]]),
                "{name}: {text:?}"
            );
        }
    }
}

/// A two-option permission dialog with its footer, then `under`.
fn permission_over(under: &[String]) -> Vec<String> {
    let mut screen = permission(
        &[" ❯ 1. Yes", "   2. No"],
        Some(" Esc to cancel · Tab to amend"),
    );
    screen.extend(under.iter().cloned());
    screen
}

#[test]
fn a_labelled_rule_under_a_dialog_hides_nothing() {
    let named = format!("{} my-session ─", "─".repeat(28));
    let screen = read(&permission_over(&[named, String::new()]));
    assert_eq!(screen.composer, ComposerState::Dialog);
    assert_eq!(
        screen.prompt.map(|prompt| prompt.subject),
        Some("calc.py".to_owned())
    );
}

#[test]
fn a_box_rule_whose_label_takes_most_of_a_narrow_row_still_bounds_the_box() {
    let width = 59;
    let label = " phone-app-reconnect-spawn-update ─";
    let named = format!("{}{label}", "─".repeat(width - label.chars().count()));
    let screen = vec![
        "● Done.".to_owned(),
        String::new(),
        named,
        "❯ ".to_owned(),
        "─".repeat(width),
        "  ? for shortcuts".to_owned(),
    ];
    assert_eq!(read(&screen).composer, ComposerState::Ready);
}

#[test]
fn an_indented_or_short_labelled_row_is_no_rule() {
    let screen = vec![
        "  ── a heading in the transcript ──────────".to_owned(),
        "── short ─".to_owned(),
        "─".repeat(44),
    ];
    assert_eq!(crate::dialogs::rows::rule_indices(&screen), [2]);
}

#[test]
fn a_bare_rule_under_a_dialog_starts_below_it() {
    let screen = read(&permission_over(&[rule(), String::new()]));
    assert_eq!(screen.prompt, None, "nothing under the last rule");
}

#[test]
fn a_wrapped_option_label_is_joined() {
    let screen = read(&permission(
        &[
            " ❯ 1. Yes",
            "   2. Yes, and switch to accept edits (auto-approve file edits",
            "      and common file commands) for this session (shift+tab)",
            "   3. No",
        ],
        Some(" Esc to cancel · Tab to amend"),
    ));
    assert_eq!(screen.composer, ComposerState::Dialog);
    assert_eq!(
        labels(&screen),
        [
            (1, "Yes".to_owned()),
            (
                2,
                "Yes, and switch to accept edits (auto-approve file edits and common file \
                     commands) for this session (shift+tab)"
                    .to_owned()
            ),
            (3, "No".to_owned()),
        ]
    );
    let prompt = screen.prompt.expect("a prompt");
    assert_eq!(prompt.kind, ChatPromptKind::Permission);
    assert_eq!(prompt.subject, "calc.py");
    assert_eq!(prompt.cursor, Some(1));
    assert!(prompt.can_amend);
    assert_eq!(prompt.always_allow_tip, None);
    assert_eq!(prompt.id, "");
}

#[test]
fn a_dialog_without_its_footer_is_half_drawn() {
    let half = ChatScreen {
        composer: ComposerState::Dialog,
        prompt: None,
    };
    let options = [" ❯ 1. Yes", "   2. No"];
    assert_eq!(read(&permission(&options, None)), half);
    let mut plan = rows(&["   Ready to code?", "   Here is Claude's plan:"]);
    plan.push(rule());
    plan.extend(rows(&[
        "   Claude has written up a plan and is ready to execute. Would you like to proceed?",
        "   ❯ 1. Yes, and use auto mode",
    ]));
    assert_eq!(read(&plan), half);
    let mut trust = vec![rule()];
    trust.extend(rows(&[
        " Accessing workspace:",
        " C:\\proj",
        " ❯ No, exit",
        "   Yes, I trust this folder",
    ]));
    assert_eq!(read(&trust), half);
}
