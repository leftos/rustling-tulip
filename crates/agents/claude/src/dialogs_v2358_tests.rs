//! Question cards as Claude Code 2.1.358 draws them in a narrow terminal:
//! whole key hints dropped from the front of the footer, and the `Ask` bar
//! wrapped between its tabs onto further rows.

use protocol::{ChatAnswerKind, ChatPrompt, ComposerState};

use super::{read, recipe};

macro_rules! capture {
    ($name:literal) => {
        include_str!(concat!(
            "../../../daemon/src/screen/fixtures/claude--v2358-ask-",
            $name,
            ".txt"
        ))
    };
}

/// Each case's capture at 90 columns, and at its narrower widths.
const CASES: [(&str, &str, &[&str]); 12] = [
    (
        "three-q1",
        capture!("three-q1-w90"),
        &[capture!("three-q1-w50"), capture!("three-q1-w59")],
    ),
    (
        "three-q2-after-answer",
        capture!("three-q2-after-answer-w90"),
        &[
            capture!("three-q2-after-answer-w45"),
            capture!("three-q2-after-answer-w59"),
        ],
    ),
    (
        "three-q2-type-empty",
        capture!("three-q2-type-empty-w90"),
        &[capture!("three-q2-type-empty-w59")],
    ),
    (
        "three-q2-type-text",
        capture!("three-q2-type-text-w90"),
        &[
            capture!("three-q2-type-text-w45"),
            capture!("three-q2-type-text-w59"),
        ],
    ),
    (
        "three-review",
        capture!("three-review-w90"),
        &[capture!("three-review-w50"), capture!("three-review-w59")],
    ),
    ("single", capture!("single-w90"), &[capture!("single-w50")]),
    (
        "single-type-text",
        capture!("single-type-text-w90"),
        &[capture!("single-type-text-w59")],
    ),
    ("multi", capture!("multi-w90"), &[capture!("multi-w50")]),
    (
        "multi-type-text",
        capture!("multi-type-text-w90"),
        &[capture!("multi-type-text-w59")],
    ),
    (
        "multi-on-submit",
        capture!("multi-on-submit-w90"),
        &[capture!("multi-on-submit-w50")],
    ),
    (
        "mixed-q2-multi",
        capture!("mixed-q2-multi-w90"),
        &[
            capture!("mixed-q2-multi-w50"),
            capture!("mixed-q2-multi-w59"),
        ],
    ),
    (
        "mixed-q2-multi-on-next",
        capture!("mixed-q2-multi-on-next-w90"),
        &[capture!("mixed-q2-multi-on-next-w50")],
    ),
];

fn rows(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

/// The prompt a capture shows, the composer reading it as a dialog.
fn prompt_in(text: &str) -> ChatPrompt {
    let screen = read(&rows(text));
    assert_eq!(screen.composer, ComposerState::Dialog, "{text}");
    let Some(prompt) = screen.prompt else {
        unreachable!("the capture shows no prompt:\n{text}");
    };
    prompt
}

/// What a prompt says, apart from what depends on the terminal's width.
fn content(prompt: &ChatPrompt) -> impl PartialEq + std::fmt::Debug + '_ {
    (
        &prompt.kind,
        &prompt.subject,
        &prompt.body,
        &prompt.questions,
        &prompt.options,
        prompt.multi,
        prompt.cursor,
    )
}

#[test]
fn a_narrow_card_reads_as_the_same_card_at_ninety_columns() {
    let mut differing = Vec::new();
    for (name, wide, narrow) in CASES {
        let wide = prompt_in(wide);
        for (index, text) in narrow.iter().enumerate() {
            let screen = read(&rows(text));
            let same = screen.composer == ComposerState::Dialog
                && screen
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| content(prompt) == content(&wide));
            if !same {
                differing.push(format!("{name}[{index}]: {:?}", screen.prompt));
            }
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

#[test]
fn a_narrow_card_is_answered_with_the_same_steps() {
    let wide = prompt_in(capture!("three-q1-w90"));
    let narrow = prompt_in(capture!("three-q1-w59"));
    let answers = [
        ChatAnswerKind::Option { number: 2 },
        ChatAnswerKind::TypeSomething {
            text: "my own answer".to_owned(),
        },
    ];
    for answer in answers {
        let steps = |prompt| match recipe(prompt, &answer) {
            Ok(recipe) => recipe
                .steps
                .into_iter()
                .map(|step| (step.keys, step.expect))
                .collect::<Vec<_>>(),
            Err(refusal) => unreachable!("{answer:?} refused: {refusal:?}"),
        };
        assert_eq!(steps(&narrow), steps(&wide), "{answer:?}");
    }
}

/// A rule, then `below`: a card drawn under it.
fn card(below: &[&str]) -> Vec<String> {
    std::iter::once("─".repeat(50))
        .chain(below.iter().map(|&row| row.to_owned()))
        .collect()
}

/// A four-question card's capture, its bar wrapped at 50 and at 59 columns,
/// and the number of questions it shows answered.
const FOUR: [(&str, &str, usize); 2] = [
    (capture!("four-q1-w50"), capture!("four-q1-w59"), 0),
    (
        capture!("four-q3-after-two-w50"),
        capture!("four-q3-after-two-w59"),
        2,
    ),
];

#[test]
fn a_bar_wrapped_onto_a_second_row_reads_every_tab() {
    for (at_50, at_59, answered) in FOUR {
        let prompt = prompt_in(at_50);
        let at_59 = prompt_in(at_59);
        assert_eq!(content(&prompt), content(&at_59));
        let tabs: Vec<(&str, bool, bool)> = prompt
            .questions
            .iter()
            .map(|tab| (tab.label.as_str(), tab.answered, tab.current))
            .collect();
        let expected: Vec<(&str, bool, bool)> = [
            "Build target",
            "Test tier no",
            "Report place",
            "Who is told?",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, label)| (label, index < answered, index == answered))
        .collect();
        assert_eq!(tabs, expected);
    }
}

#[test]
fn an_ask_row_with_no_submit_within_two_more_rows_is_no_bar() {
    let screen = read(&card(&[
        "  Ask  Build   Checks",
        "   Report",
        "   Placement",
        "   Submit",
        "",
        "  Which checks should run?",
        "  ❯ 1. Clippy",
        "    2. Format",
        "",
        "  enter to select · esc to cancel",
    ]));
    assert!(screen.prompt.is_none(), "{:?}", screen.prompt);
}

#[test]
fn a_description_opening_like_a_footer_is_not_the_footer() {
    let prompt = read(&card(&[
        "  Ask · Build",
        "",
        "  Which build should run first?",
        "  ❯ 1. Debug",
        "       Enter to select a build first",
        "    2. Release",
        "",
        "  enter to select · esc to cancel",
    ]))
    .prompt;
    let Some(prompt) = prompt else {
        unreachable!("the card shows no prompt");
    };
    assert_eq!(prompt.options.len(), 2);
    assert_eq!(
        prompt.options[0].description.as_deref(),
        Some("Enter to select a build first")
    );
}

#[test]
fn a_shortened_footer_without_a_bar_reads_no_prompt() {
    for footer in [
        "  ←/→ to switch · enter to select · esc to cancel",
        "  enter to submit · esc to cancel",
        "  enter to confirm · esc to cancel",
        "  space to toggle · esc to cancel",
    ] {
        let screen = read(&rows(&format!(
            "  Which one?\n  ❯ 1. Left\n    2. Right\n{}\n    3. Chat about this\n\n{footer}",
            "─".repeat(50)
        )));
        assert!(screen.prompt.is_none(), "{footer}: {:?}", screen.prompt);
    }
}

#[test]
fn a_tab_that_ends_in_submit_does_not_end_the_bar() {
    let prompt = prompt_in(
        &card(&[
            "  Ask  Build target   Form Submit",
            "   Report place   Who is told?   Submit",
            "",
            "  Which build should run first?",
            "  ❯ 1. Debug",
            "    2. Release",
            "",
            "  enter to select · esc to cancel",
        ])
        .join("\n"),
    );
    assert_eq!(prompt.subject, "Which build should run first?");
    let labels: Vec<&str> = prompt
        .questions
        .iter()
        .map(|tab| tab.label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "Build target",
            "Form Submit",
            "Report place",
            "Who is told?"
        ]
    );
}

#[test]
fn a_previews_step_whose_footer_names_no_notes_reads_no_prompt() {
    let capture =
        include_str!("../../../daemon/src/screen/fixtures/claude--v2330-ask-preview-multi-q1.txt");
    let wide = "Enter to select · ↑/↓ to navigate · n to add notes · Tab to switch questions · Esc to cancel";
    assert!(capture.contains(wide), "{capture}");
    let picking = capture.replace(wide, "←/→ to switch · enter to select · esc to cancel");
    let typing = capture.replace(
        wide,
        "enter to submit · ctrl+g to edit in Notepad · esc to cancel",
    );
    // The focused option draws no box: the `Notes:` row alone marks the step.
    let boxless = picking.replace('┌', " ");
    for text in [picking, typing, boxless] {
        let screen = read(&rows(&text));
        assert_eq!(screen.composer, ComposerState::Dialog, "{text}");
        assert!(screen.prompt.is_none(), "{:?}", screen.prompt);
    }
}

macro_rules! themed {
    ($name:literal) => {
        include_str!(concat!(
            "../../../daemon/src/screen/fixtures/c2.1.358-",
            $name,
            ".txt"
        ))
    };
}

/// Each question capture, vanilla and with the `ui-themes` mod loaded.
const LOOKS: [(&str, &str); 34] = [
    (capture!("four-q1-w59"), themed!("ask-four-q1-w59")),
    (
        capture!("four-q3-after-two-w59"),
        themed!("ask-four-q3-after-two-w59"),
    ),
    (
        capture!("mixed-q2-multi-on-next-w50"),
        themed!("ask-mixed-q2-multi-on-next-w50"),
    ),
    (
        capture!("mixed-q2-multi-on-next-w90"),
        themed!("ask-mixed-q2-multi-on-next-w90"),
    ),
    (
        capture!("mixed-q2-multi-w50"),
        themed!("ask-mixed-q2-multi-w50"),
    ),
    (
        capture!("mixed-q2-multi-w59"),
        themed!("ask-mixed-q2-multi-w59"),
    ),
    (
        capture!("mixed-q2-multi-w90"),
        themed!("ask-mixed-q2-multi-w90"),
    ),
    (
        capture!("multi-on-submit-w50"),
        themed!("ask-multi-on-submit-w50"),
    ),
    (
        capture!("multi-on-submit-w59"),
        themed!("ask-multi-on-submit-w59"),
    ),
    (
        capture!("multi-on-submit-w90"),
        themed!("ask-multi-on-submit-w90"),
    ),
    (
        capture!("multi-type-text-w59"),
        themed!("ask-multi-type-text-w59"),
    ),
    (
        capture!("multi-type-text-w90"),
        themed!("ask-multi-type-text-w90"),
    ),
    (capture!("multi-w50"), themed!("ask-multi-w50")),
    (capture!("multi-w59"), themed!("ask-multi-w59")),
    (capture!("multi-w90"), themed!("ask-multi-w90")),
    (
        capture!("single-type-text-w59"),
        themed!("ask-single-type-text-w59"),
    ),
    (
        capture!("single-type-text-w90"),
        themed!("ask-single-type-text-w90"),
    ),
    (capture!("single-w50"), themed!("ask-single-w50")),
    (capture!("single-w59"), themed!("ask-single-w59")),
    (capture!("single-w90"), themed!("ask-single-w90")),
    (capture!("three-q1-w50"), themed!("ask-three-q1-w50")),
    (capture!("three-q1-w59"), themed!("ask-three-q1-w59")),
    (capture!("three-q1-w90"), themed!("ask-three-q1-w90")),
    (
        capture!("three-q2-after-answer-w45"),
        themed!("ask-three-q2-after-answer-w45"),
    ),
    (
        capture!("three-q2-after-answer-w59"),
        themed!("ask-three-q2-after-answer-w59"),
    ),
    (
        capture!("three-q2-after-answer-w90"),
        themed!("ask-three-q2-after-answer-w90"),
    ),
    (
        capture!("three-q2-type-empty-w59"),
        themed!("ask-three-q2-type-empty-w59"),
    ),
    (
        capture!("three-q2-type-empty-w90"),
        themed!("ask-three-q2-type-empty-w90"),
    ),
    (
        capture!("three-q2-type-text-w45"),
        themed!("ask-three-q2-type-text-w45"),
    ),
    (
        capture!("three-q2-type-text-w59"),
        themed!("ask-three-q2-type-text-w59"),
    ),
    (
        capture!("three-q2-type-text-w90"),
        themed!("ask-three-q2-type-text-w90"),
    ),
    (
        capture!("three-review-w50"),
        themed!("ask-three-review-w50"),
    ),
    (
        capture!("three-review-w59"),
        themed!("ask-three-review-w59"),
    ),
    (
        capture!("three-review-w90"),
        themed!("ask-three-review-w90"),
    ),
];

#[test]
fn a_themed_card_reads_as_the_vanilla_card() {
    let mut differing = Vec::new();
    for (index, (vanilla, themed)) in LOOKS.into_iter().enumerate() {
        let (vanilla, themed) = (read(&rows(vanilla)), read(&rows(themed)));
        let same = vanilla.composer == themed.composer
            && vanilla.prompt.as_ref().map(content) == themed.prompt.as_ref().map(content);
        if !same {
            differing.push(format!("LOOKS[{index}]: {:?}", themed.prompt));
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}

/// The permission bash dialog at 59 and 90 columns, vanilla, then themed.
const PERMISSION: [&str; 4] = [
    include_str!("../../../daemon/src/screen/fixtures/claude--v2358-permission-bash-w59.txt"),
    include_str!("../../../daemon/src/screen/fixtures/claude--v2358-permission-bash-w90.txt"),
    themed!("permission-bash-w59"),
    themed!("permission-bash-w90"),
];

/// The plan approval dialog at 59 and 90 columns, vanilla, then themed.
const PLAN: [&str; 4] = [
    include_str!("../../../daemon/src/screen/fixtures/claude--v2358-plan-approval-w59.txt"),
    include_str!("../../../daemon/src/screen/fixtures/claude--v2358-plan-approval-w90.txt"),
    themed!("plan-approval-w59"),
    themed!("plan-approval-w90"),
];

#[test]
fn a_permission_and_a_plan_read_alike_at_both_widths_and_looks() {
    for captures in [PERMISSION, PLAN] {
        let [vanilla_59, vanilla_90, themed_59, themed_90] = captures.map(prompt_in);
        for prompt in [&vanilla_59, &themed_59, &themed_90] {
            assert_eq!(content(prompt), content(&vanilla_90));
        }
    }
}
