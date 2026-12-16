//! Tests that a prompt keeps its identity across cursor, clock, and side-question changes.

use super::support::{prompt_of, read_capture};
use crate::screen::dialogs::prompt_identity;

#[test]
fn rewinds_picker_and_choice_screen_are_two_prompts() {
    let picker = prompt_of(include_str!(
        "../../fixtures/claude--v2330-rewind-picker.txt"
    ));
    let choice = prompt_of(include_str!(
        "../../fixtures/claude--v2330-rewind-confirm.txt"
    ));
    assert_ne!(
        prompt_identity(&picker),
        prompt_identity(&choice),
        "an Esc from the choice screen back to the picker is a new prompt"
    );
}

#[test]
fn a_rewind_choice_keeps_its_identity_as_the_cursor_and_clock_move() {
    let chosen = prompt_of(include_str!(
        "../../fixtures/claude--v2330-rewind-confirm-code.txt"
    ));
    let moved = prompt_of(include_str!(
        "../../fixtures/claude--v2330-rewind-confirm-code-down.txt"
    ));
    let aged = prompt_of(
        &include_str!("../../fixtures/claude--v2330-rewind-confirm-code.txt")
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
const BTW_ANSWER: &str = include_str!("../../fixtures/claude--v2330-btw-answer.txt");

#[test]
fn a_side_questions_pending_and_answered_screens_are_one_prompt() {
    let pending = prompt_of(include_str!("../../fixtures/claude--v2330-btw-pending.txt"));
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
    let cui = without_descriptions(include_str!("../../fixtures/c31-ask-q1.txt"));
    assert!(cui.prompt.is_some(), "c31-ask-q1 reads a question");
    assert_eq!(
        cui,
        without_descriptions(include_str!("../../fixtures/v31-ask-q1.txt"))
    );
}

#[test]
fn a_prompt_read_twice_has_one_identity() {
    let v21 = include_str!("../../fixtures/v21-perm-bash.txt");
    assert_eq!(
        prompt_identity(&prompt_of(v21)),
        prompt_identity(&prompt_of(v21))
    );
}

#[test]
fn opening_the_amend_field_keeps_the_identity() {
    assert_eq!(
        prompt_identity(&prompt_of(include_str!("../../fixtures/v22-perm-bash.txt"))),
        prompt_identity(&prompt_of(include_str!(
            "../../fixtures/v23-amend-open.txt"
        )))
    );
}

#[test]
fn a_plan_and_a_permission_differ() {
    assert_ne!(
        prompt_identity(&prompt_of(include_str!(
            "../../fixtures/v51-plan-dialog.txt"
        ))),
        prompt_identity(&prompt_of(include_str!("../../fixtures/v21-perm-bash.txt")))
    );
}
