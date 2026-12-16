//! Tests that notice answers and recipe expectations hold on the next screen.

use agent_api::ScreenExpect;
use protocol::{ChatAnswerKind, ChatScreen, ComposerState};

use super::support::{holds, option, read_capture, text, toggle};
use crate::screen::dialogs::recipe_for;

#[test]
fn notice_answered_cases() {
    let with_box = |mut screen: ChatScreen, composer: ComposerState| {
        screen.composer = composer;
        screen
    };
    let digit_in_box = read_capture(include_str!(
        "../../fixtures/claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt"
    ));
    let collapsed = read_capture(include_str!("../../fixtures/v152-heads-up-collapsed.txt"));
    let filled = read_capture(include_str!(
        "../../fixtures/v171-main-chat-in-main-draft-carried.txt"
    ));
    let revealed = read_capture(include_str!(
        "../../fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"
    ));
    let explained = read_capture(include_str!("../../fixtures/v2319-heads-up-explained.txt"));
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
        "../../fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt"
    ));
    let revealed = read_capture(include_str!(
        "../../fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"
    ));
    let question = read_capture(include_str!("../../fixtures/v31-ask-q1.txt"));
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
            include_str!("../../fixtures/v22-perm-bash.txt"),
            include_str!("../../fixtures/v23-amend-open.txt"),
            ChatAnswerKind::AllowWithText {
                text: text("but print 6*8 instead"),
            },
        ),
        (
            "v51-plan-dialog -> v52-plan-feedback-open",
            include_str!("../../fixtures/v51-plan-dialog.txt"),
            include_str!("../../fixtures/v52-plan-feedback-open.txt"),
            ChatAnswerKind::TypeSomething {
                text: text("also test div(6, 3) == 2"),
            },
        ),
        (
            "v52-plan-feedback-open -> v53-plan-feedback-typed",
            include_str!("../../fixtures/v52-plan-feedback-open.txt"),
            include_str!("../../fixtures/v53-plan-feedback-typed.txt"),
            ChatAnswerKind::TypeSomething {
                text: text("also test div(6, 3) == 2"),
            },
        ),
        (
            "v32-ask-q2 -> v33-ask-q2-toggled (1)",
            include_str!("../../fixtures/v32-ask-q2.txt"),
            include_str!("../../fixtures/v33-ask-q2-toggled.txt"),
            toggle(1),
        ),
        (
            "v32-ask-q2 -> v33-ask-q2-toggled (3)",
            include_str!("../../fixtures/v32-ask-q2.txt"),
            include_str!("../../fixtures/v33-ask-q2-toggled.txt"),
            toggle(3),
        ),
        (
            "v31-ask-q1 -> v32-ask-q2",
            include_str!("../../fixtures/v31-ask-q1.txt"),
            include_str!("../../fixtures/v32-ask-q2.txt"),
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
