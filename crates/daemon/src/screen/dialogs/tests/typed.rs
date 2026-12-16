//! Tests of typed-answer reading and field expectations.

use agent_api::{Key, ScreenExpect};
use protocol::{ChatAnswerKind, ChatPromptKind, ChatScreen, ComposerState};

use super::support::{holds, prompt_of, read_capture, text};
use crate::screen::dialogs::{expect_holds, prompt_identity, recipe_for};

/// A typed answer's text goes in a step of its own, whose expectation
/// holds once the field shows the text, and the Enter follows in the next
/// step: text and an Enter that reach Claude Code in one input chunk read
/// as a paste, whose Enter is a newline in the field.
#[test]
fn a_typed_answers_enter_waits_for_the_text_in_the_field() {
    let v2333_q1 = include_str!("../../fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
    let v52 = include_str!("../../fixtures/v52-plan-feedback-open.txt");
    let amend = "but print 6*8 instead";
    let feedback = "also test div(6, 3) == 2";
    let cases = [
        (
            "claude--v2333-ask-ts-q1-type-cursor -> q1-typed",
            v2333_q1,
            ChatAnswerKind::TypeSomething { text: text("Teal") },
            "Teal",
            v2333_q1,
            include_str!("../../fixtures/claude--v2333-ask-ts-q1-typed.txt"),
        ),
        (
            "v23-amend-open -> v24-amend-typed",
            include_str!("../../fixtures/v22-perm-bash.txt"),
            ChatAnswerKind::AllowWithText { text: text(amend) },
            amend,
            include_str!("../../fixtures/v23-amend-open.txt"),
            include_str!("../../fixtures/v24-amend-typed.txt"),
        ),
        (
            "v52-plan-feedback-open -> v53-plan-feedback-typed",
            v52,
            ChatAnswerKind::TypeSomething {
                text: text(feedback),
            },
            feedback,
            v52,
            include_str!("../../fixtures/v53-plan-feedback-typed.txt"),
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
    const Q1: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
    const Q1_REVISIT: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q1-revisit-type-cursor.txt");
    const Q2: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q2-type-cursor.txt");
    const Q2_REVISIT: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-revisit-type-cursor.txt");
    const Q2_WRAPPED: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-wrapped-type-cursor.txt");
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
    const Q1: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
    const Q1_TYPED: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q1-typed.txt");
    const Q2_FIRST: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q2-first.txt");
    const Q2: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q2-type-cursor.txt");
    const Q2_TICKED: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q2-typed-ticked.txt");
    const Q2_UNTICKED: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-typed-enter-unticked.txt");
    const Q2_SUBMIT_ROW: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-submit-row.txt");
    const REVIEW: &str = include_str!("../../fixtures/claude--v2333-ask-ts-review.txt");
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
        include_str!("../../fixtures/claude--v2333-ask-ts-q1-revisit-type-cursor.txt");
    const Q2_REVISIT: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-revisit-type-cursor.txt");
    const Q2_WRAPPED: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-wrapped-type-cursor.txt");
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
        include_str!("../../fixtures/claude--v2333-ask-ts-q1-revisit-type-cursor.txt");
    const Q1_EMPTY: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
    const Q2_TICKED: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q2-typed-ticked.txt");
    const Q2_UNTICKED: &str =
        include_str!("../../fixtures/claude--v2333-ask-ts-q2-typed-enter-unticked.txt");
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
    const Q1_EMPTY: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q1-type-cursor.txt");
    const Q2_TICKED: &str = include_str!("../../fixtures/claude--v2333-ask-ts-q2-typed-ticked.txt");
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
