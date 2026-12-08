//! The `AskUserQuestion` dialog as Claude Code 2.1.339 draws it: an `Ask`
//! bar with no tab marks, `Type something else`, no `Chat about this`, the
//! `↑/↓ to navigate` footer, and a review of `Header:  answer` rows.

use agent_api::{AnswerRefusal, Key, ScreenExpect};
use protocol::{ChatAnswerKind, ChatPrompt, ChatPromptKind, ChatQuestionTab, ComposerState};

use super::{TYPE_SOMETHING, read, recipe};

const SOLO: &str = include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-solo.txt");
const SOLO_DOWN: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-solo-down.txt");
const SOLO_TYPE_CURSOR: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-solo-type-cursor.txt");
const SOLO_TYPED: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-solo-typed.txt");
const MULTI_Q1: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-multi-q1.txt");
const MULTI_Q2_FIRST: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-multi-q2-first.txt");
const MULTI_Q2_TICKED: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-multi-q2-ticked.txt");
const MULTI_Q2_TYPE_CURSOR: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-multi-q2-type-cursor.txt");
const MULTI_Q2_NEXT: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-multi-q2-next.txt");
const MULTI_Q2_TYPED_NEXT: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-multi-q2-typed-next.txt");
const REVIEW: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-review.txt");
const LONG_QUESTION: &str =
    include_str!("../../../daemon/src/screen/fixtures/claude--v2339-ask-long-question.txt");

/// The prompt a capture shows, the composer reading it as a dialog.
fn prompt_in(text: &str) -> ChatPrompt {
    let rows: Vec<String> = text.lines().map(str::to_owned).collect();
    let screen = read(&rows);
    assert_eq!(screen.composer, ComposerState::Dialog, "{text}");
    let Some(prompt) = screen.prompt else {
        unreachable!("the capture shows no prompt:\n{text}");
    };
    prompt
}

/// The options' labels, in order.
fn labels(prompt: &ChatPrompt) -> Vec<&str> {
    prompt
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect()
}

/// The options' selected flags, in order.
fn selected(prompt: &ChatPrompt) -> Vec<bool> {
    prompt
        .options
        .iter()
        .map(|option| option.selected)
        .collect()
}

fn tab(label: &str, answered: bool, current: bool) -> ChatQuestionTab {
    ChatQuestionTab {
        label: label.to_owned(),
        answered,
        current,
    }
}

fn steps(prompt: &ChatPrompt, answer: &ChatAnswerKind) -> Vec<(Vec<Key>, ScreenExpect)> {
    match recipe(prompt, answer) {
        Ok(recipe) => recipe
            .steps
            .into_iter()
            .map(|step| (step.keys, step.expect))
            .collect(),
        Err(refusal) => unreachable!("{answer:?} refused: {refusal:?}"),
    }
}

#[test]
fn a_single_question_reads_its_header_question_and_options() {
    let prompt = prompt_in(SOLO);
    assert_eq!(prompt.kind, ChatPromptKind::Question);
    assert_eq!(
        prompt.subject,
        "Scenario A: solo question (driven by keys; no need to answer)."
    );
    assert_eq!(prompt.questions, vec![tab("Solo", false, true)]);
    assert_eq!(labels(&prompt), ["OptA", "OptB", "OptC", TYPE_SOMETHING]);
    let descriptions: Vec<Option<&str>> = prompt
        .options
        .iter()
        .map(|option| option.description.as_deref())
        .collect();
    assert_eq!(descriptions, [Some("a"), Some("b"), Some("c"), None]);
    assert!(!prompt.multi);
    assert_eq!(prompt.cursor, Some(1));
    assert_eq!(prompt_in(SOLO_DOWN).cursor, Some(2));
}

#[test]
fn a_single_questions_option_is_picked_by_its_digit() {
    assert_eq!(
        steps(&prompt_in(SOLO), &ChatAnswerKind::Option { number: 2 }),
        [(vec![Key::Digit(2)], ScreenExpect::Any)]
    );
}

#[test]
fn the_type_something_else_field_reads_as_type_something_and_takes_text() {
    let cursor = prompt_in(SOLO_TYPE_CURSOR);
    assert_eq!(cursor.cursor, Some(4));
    assert_eq!(labels(&cursor).last().copied(), Some(TYPE_SOMETHING));
    assert_eq!(
        recipe(&cursor, &ChatAnswerKind::Option { number: 2 }).map(|recipe| recipe.steps),
        Err(AnswerRefusal::NotThisDialog),
        "a digit on the focused field would be typed as text"
    );
    let typed = steps(
        &cursor,
        &ChatAnswerKind::TypeSomething {
            text: "hello".to_owned(),
        },
    );
    assert_eq!(
        typed.last(),
        Some(&(vec![Key::Enter], ScreenExpect::Any)),
        "a single question takes its typed answer with Enter"
    );
    let held = prompt_in(SOLO_TYPED);
    assert_eq!(labels(&held).last().copied(), Some("hello"));
    assert_eq!(held.cursor, Some(4));
}

#[test]
fn a_multi_question_cards_bar_reads_its_tabs() {
    let first = prompt_in(MULTI_Q1);
    assert_eq!(first.subject, "Scenario B q1 (driven by keys).");
    assert_eq!(
        first.questions,
        vec![tab("First", false, true), tab("Second", false, false)]
    );
    assert_eq!(labels(&first), ["X", "Y", TYPE_SOMETHING]);
    assert!(!first.multi);
    let second = prompt_in(MULTI_Q2_FIRST);
    assert_eq!(
        second.questions,
        vec![tab("First", true, false), tab("Second", false, true)]
    );
}

#[test]
fn a_multi_select_question_reads_its_ticks_and_cursor() {
    let first = prompt_in(MULTI_Q2_FIRST);
    assert!(first.multi);
    assert_eq!(labels(&first), ["P", "Q", "R", TYPE_SOMETHING]);
    assert_eq!(selected(&first), [false; 4]);
    assert_eq!(first.cursor, Some(1));
    let ticked = prompt_in(MULTI_Q2_TICKED);
    assert_eq!(selected(&ticked), [true, true, false, false]);
    assert!(ticked.questions.iter().all(|tab| tab.answered));
    let field = prompt_in(MULTI_Q2_TYPE_CURSOR);
    assert_eq!(field.cursor, Some(4));
    let next = prompt_in(MULTI_Q2_NEXT);
    assert_eq!(next.cursor, None, "the cursor is on Next, no option");
    assert_eq!(labels(&next).len(), 4, "Next is no option");
    let typed = prompt_in(MULTI_Q2_TYPED_NEXT);
    assert_eq!(labels(&typed).last().copied(), Some("manually typed"));
    assert_eq!(selected(&typed), [true, false, true, true]);
}

#[test]
fn a_multi_select_question_ticks_by_digit_and_submits_from_next() {
    let prompt = prompt_in(MULTI_Q2_FIRST);
    assert_eq!(
        steps(&prompt, &ChatAnswerKind::Toggle { number: 2 }),
        [(vec![Key::Digit(2)], ScreenExpect::OptionTicked(2, true))]
    );
    assert_eq!(
        steps(&prompt, &ChatAnswerKind::Submit),
        [
            (vec![Key::Down; 4], ScreenExpect::SameDialog),
            (vec![Key::Enter], ScreenExpect::Any),
        ]
    );
    assert_eq!(
        steps(&prompt, &ChatAnswerKind::Back),
        [(vec![Key::Left], ScreenExpect::Any)]
    );
}

#[test]
fn the_review_reads_each_header_and_its_answer() {
    let review = prompt_in(REVIEW);
    assert_eq!(review.kind, ChatPromptKind::Review);
    assert_eq!(review.body, "First -> X\nSecond -> Q, P");
    assert_eq!(labels(&review), ["Submit answers", "Cancel"]);
    assert_eq!(
        review.questions,
        vec![tab("First", true, false), tab("Second", true, false)]
    );
    assert_eq!(
        steps(&review, &ChatAnswerKind::Option { number: 1 }),
        [(vec![Key::Digit(1)], ScreenExpect::DialogGone)]
    );
}

#[test]
fn a_long_question_reads_without_its_gutter() {
    let prompt = prompt_in(LONG_QUESTION);
    assert_eq!(
        prompt.subject,
        "Capture run for the AskUserQuestion fix: I'm recording this dialog's screen. \
         Pick anything here (try the phone/native chat first if you like, then the terminal)."
    );
    assert_eq!(
        prompt.questions,
        vec![
            tab("Capture 1", false, true),
            tab("Capture 2", false, false)
        ]
    );
    assert_eq!(labels(&prompt), ["Alpha", "Beta", TYPE_SOMETHING]);
}
