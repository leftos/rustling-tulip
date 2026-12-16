//! The `/model` picker, its effort row, the Switch model? dialog, and plan
//! feedback.

use agent_api::{AnswerRefusal, Key, RecipeStep, ScreenExpect};
use protocol::{ChatAnswerKind, ChatOption, ChatPromptKind, ComposerState};

use super::support::{capture, permission, pick, prompt_in, rows};
use crate::dialogs::{read, recipe};

/// The `/model` picker and its Switch model? dialog as 2.1.329 draws
/// them, from the daemon's screen fixtures.
const PICKER: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker.txt");
const PICKER_ON_SONNET: &str = include_str!(
    "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-on-sonnet.txt"
);
const PICKER_MORE_MODELS: &str = include_str!(
    "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-more-models.txt"
);
const SWITCH_DIALOG: &str = include_str!(
    "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-switch-dialog.txt"
);
const SESSION_ONLY_SWITCH: &str = include_str!(
    "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-session-only-switch.txt"
);
/// Every capture that shows the picker with its `s` footer.
const PICKERS: [&str; 7] = [
    PICKER,
    PICKER_ON_SONNET,
    include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-after-session-switch.txt"
    ),
    include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-effort-left.txt"
    ),
    include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-effort-right.txt"
    ),
    include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-before-esc.txt"
    ),
    include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-switch-dialog-go-back.txt"
    ),
];

/// The `/model` picker as 2.1.330 draws it at 80 columns, where Fable's
/// description wraps onto an unnumbered row of its own.
const PICKER_W80: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/claude--v2.1.330-model-picker-w80.txt");

/// A picker option.
fn model(number: u32, label: &str, description: Option<&str>, selected: bool) -> ChatOption {
    ChatOption {
        number,
        label: label.to_owned(),
        description: description.map(str::to_owned),
        selected,
    }
}

#[test]
fn the_model_picker_reads_as_a_prompt_with_its_rows() {
    let screen = read(&capture(PICKER));
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.expect("a picker prompt");
    assert_eq!(prompt.kind, ChatPromptKind::ModelPicker);
    assert_eq!(prompt.subject, "Select model");
    assert_eq!(prompt.body, "");
    assert_eq!(prompt.cursor, Some(1));
    assert_eq!(
        prompt.options,
        [
            model(
                1,
                "Default (recommended)",
                Some("Current · Opus 5.5 · Best for everyday, complex tasks"),
                true
            ),
            model(
                2,
                "Opus 5.5",
                Some("For complex work and everyday tasks"),
                false
            ),
            model(3, "Fable 5.2", Some("For your toughest challenges"), false),
            model(
                4,
                "Sonnet 5.5",
                Some("Most efficient for simpler tasks"),
                false
            ),
            model(5, "Haiku 5.5", Some("Fastest for quick answers"), false),
            model(6, "More models", None, false),
        ]
    );
}

/// The `/model` picker as 2.1.330 draws it at 120 columns, the cursor on
/// the current model, and the same picker after one Down.
const PICKER_V2330: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-model-picker.txt");
const PICKER_V2330_DOWN: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-model-picker-down.txt");

#[test]
fn the_2_1_330_model_picker_reads_its_rows_and_recipe() {
    let rows = [
        model(
            1,
            "Default (recommended)",
            Some("Sonnet 5.5 · Efficient for routine tasks"),
            false,
        ),
        model(
            2,
            "Sonnet",
            Some("Sonnet 5.5 · Efficient for routine tasks"),
            false,
        ),
        model(
            3,
            "Fable",
            Some("Fable 5.2 · Most capable for your hardest and longest-running tasks"),
            false,
        ),
        model(
            4,
            "Opus",
            Some("Opus 5.5 · Best for everyday, complex tasks"),
            false,
        ),
        model(
            5,
            "Haiku",
            Some("Current · Haiku 5.5 · Fastest for quick answers"),
            false,
        ),
    ];
    for (text, cursor, keys) in [
        (PICKER_V2330, 5, vec![Key::Up; 3]),
        (PICKER_V2330_DOWN, 1, vec![Key::Down]),
    ] {
        let screen = read(&capture(text));
        assert_eq!(screen.composer, ComposerState::Dialog);
        let prompt = screen.prompt.expect("a picker prompt");
        assert_eq!(prompt.kind, ChatPromptKind::ModelPicker);
        assert_eq!(prompt.subject, "Select model");
        assert_eq!(prompt.body, "");
        assert_eq!(prompt.cursor, Some(cursor));
        assert_eq!(prompt.adjust.as_deref(), Some("Medium effort (default)"));
        // The highlighted row is the selected one; the tick reads as the
        // current model's "Current · " description.
        let mut wanted = rows.clone();
        for option in &mut wanted {
            option.selected = option.number == cursor;
        }
        assert_eq!(prompt.options, wanted);
        let steps = recipe(&prompt, &pick(2)).expect("a recipe").steps;
        assert_eq!(
            steps,
            [
                RecipeStep {
                    keys,
                    expect: ScreenExpect::OptionSelected(2),
                },
                RecipeStep {
                    keys: vec![Key::Text("s".to_owned())],
                    expect: ScreenExpect::Any,
                },
            ]
        );
    }
}

#[test]
fn a_wrapped_model_description_is_read_whole() {
    let prompt = prompt_in(PICKER_W80);
    assert_eq!(prompt.kind, ChatPromptKind::ModelPicker);
    let options = &prompt.options;
    assert_eq!(options.len(), 5, "one option per model row");
    assert_eq!(
        options[2],
        model(
            3,
            "Fable",
            Some("Fable 5.2 · Most capable for your hardest and longest-running tasks"),
            false
        )
    );
    assert_eq!(
        options[3],
        model(
            4,
            "Opus",
            Some("Opus 5.5 · Best for everyday, complex tasks"),
            false
        )
    );
    assert_eq!(
        options[4],
        model(
            5,
            "Haiku",
            Some("Haiku 5.5 · Fastest for quick answers"),
            false
        )
    );
}

#[test]
fn a_padded_picker_row_reads_its_description_column() {
    let mut rows = capture(PICKER_W80);
    let padded = rows
        .iter_mut()
        .find(|row| row.trim_start().starts_with("3. Fable"))
        .expect("the Fable row");
    assert!(
        padded.ends_with("hardest and"),
        "the Fable row ends where its description wraps"
    );
    padded.push_str("    ");
    let prompt = read(&rows).prompt.expect("the capture shows a prompt");
    let options = &prompt.options;
    assert_eq!(options.len(), 5, "one option per model row");
    assert_eq!(
        options[2],
        model(
            3,
            "Fable",
            Some("Fable 5.2 · Most capable for your hardest and longest-running tasks"),
            false
        )
    );
}

#[test]
fn the_picker_cursor_follows_the_highlighted_row() {
    let prompt = prompt_in(PICKER_ON_SONNET);
    assert_eq!(prompt.kind, ChatPromptKind::ModelPicker);
    assert_eq!(prompt.cursor, Some(4));
    let selected: Vec<u32> = prompt
        .options
        .iter()
        .filter(|option| option.selected)
        .map(|option| option.number)
        .collect();
    assert_eq!(selected, [4]);
    assert!(
        prompt.options[0]
            .description
            .as_deref()
            .is_some_and(|text| text.starts_with("Current · "))
    );
}

#[test]
fn more_models_is_option_six() {
    let prompt = prompt_in(PICKER_MORE_MODELS);
    assert_eq!(prompt.kind, ChatPromptKind::ModelPicker);
    assert_eq!(prompt.cursor, Some(6));
    assert_eq!(prompt.options[5], model(6, "More models", None, true));
    assert_eq!(
        prompt.options[1].description.as_deref(),
        Some("Current · For complex work and everyday tasks")
    );
}

#[test]
fn the_switch_model_dialog_reads_as_a_confirm() {
    let screen = read(&capture(SWITCH_DIALOG));
    assert_eq!(screen.composer, ComposerState::Dialog);
    let prompt = screen.prompt.expect("a confirm prompt");
    assert_eq!(prompt.kind, ChatPromptKind::Confirm);
    assert_eq!(prompt.subject, "Switch model?");
    assert_eq!(
        prompt.body,
        "Your next response will be slower and use more tokens\n\n\
             This conversation is cached for the current model. Switching to Opus 5.5 means the full history gets re-read."
    );
    let options: Vec<(u32, &str)> = prompt
        .options
        .iter()
        .map(|option| (option.number, option.label.as_str()))
        .collect();
    assert_eq!(
        options,
        [(1, "Yes, switch to Opus 5.5"), (2, "No, go back")]
    );
    assert_eq!(prompt.cursor, Some(1));
}

#[test]
fn a_picker_answer_moves_then_presses_s() {
    let prompt = prompt_in(PICKER);
    let steps = recipe(&prompt, &pick(4)).expect("a recipe").steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Down; 3],
                expect: ScreenExpect::OptionSelected(4),
            },
            RecipeStep {
                keys: vec![Key::Text("s".to_owned())],
                expect: ScreenExpect::Any,
            },
        ]
    );
}

#[test]
fn a_picker_answer_never_holds_enter_a_digit_or_left_right() {
    for text in PICKERS {
        let prompt = prompt_in(text);
        assert_eq!(prompt.kind, ChatPromptKind::ModelPicker);
        for number in 1..=5 {
            let steps = recipe(&prompt, &pick(number)).expect("a recipe").steps;
            let keys: Vec<&Key> = steps.iter().flat_map(|step| &step.keys).collect();
            assert!(
                keys.iter()
                    .all(|key| !matches!(key, Key::Enter | Key::Digit(_) | Key::Left | Key::Right)),
                "option {number} holds {keys:?}"
            );
            assert_eq!(
                steps.last(),
                Some(&RecipeStep {
                    keys: vec![Key::Text("s".to_owned())],
                    expect: ScreenExpect::Any,
                })
            );
        }
    }
}

#[test]
fn the_picker_reads_its_effort_row_as_its_adjust_label() {
    let effort_right = include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2.1.329-model-picker-effort-right.txt"
    );
    for (text, label) in [
        (PICKER, Some("High effort")),
        (PICKER_ON_SONNET, Some("Medium effort (default)")),
        (effort_right, Some("xHigh effort")),
        (PICKER_MORE_MODELS, None),
    ] {
        assert_eq!(prompt_in(text).adjust.as_deref(), label);
    }
}

#[test]
fn an_adjust_answer_holds_one_arrow_and_no_enter() {
    for text in PICKERS {
        let prompt = prompt_in(text);
        for (raise, key) in [(true, Key::Right), (false, Key::Left)] {
            let steps = recipe(&prompt, &ChatAnswerKind::Adjust { raise })
                .expect("a recipe")
                .steps;
            assert_eq!(
                steps,
                [RecipeStep {
                    keys: vec![key],
                    expect: ScreenExpect::SameDialogMayStay,
                }]
            );
        }
    }
}

#[test]
fn an_adjust_answer_is_refused_without_an_effort_row_or_off_the_picker() {
    let more_models = prompt_in(PICKER_MORE_MODELS);
    let confirm = prompt_in(SWITCH_DIALOG);
    for raise in [true, false] {
        let adjust = ChatAnswerKind::Adjust { raise };
        assert_eq!(
            recipe(&more_models, &adjust),
            Err(AnswerRefusal::NotThisDialog)
        );
        assert_eq!(recipe(&confirm, &adjust), Err(AnswerRefusal::Unsupported));
    }
}

#[test]
fn more_models_cannot_be_answered() {
    for text in [PICKER, PICKER_MORE_MODELS] {
        let prompt = prompt_in(text);
        assert_eq!(recipe(&prompt, &pick(6)), Err(AnswerRefusal::NotThisDialog));
    }
}

#[test]
fn a_confirm_answer_moves_then_presses_enter() {
    let prompt = prompt_in(SWITCH_DIALOG);
    let steps = recipe(&prompt, &pick(2)).expect("a recipe").steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Down],
                expect: ScreenExpect::OptionSelected(2),
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::DialogGone,
            },
        ]
    );
}

#[test]
fn a_quoted_picker_above_the_input_box_is_no_prompt() {
    let picker = capture(PICKER);
    let title = picker
        .iter()
        .position(|row| row.trim() == "Select model")
        .expect("the picker's title");
    let mut rows: Vec<String> = picker[title..]
        .iter()
        .map(|row| format!("  {row}"))
        .collect();
    let closed = capture(SESSION_ONLY_SWITCH);
    let rule = closed
        .iter()
        .position(|row| row.starts_with('─'))
        .expect("the input box's rule");
    rows.extend(closed[rule..].iter().cloned());
    let screen = read(&rows);
    assert_eq!(screen.prompt, None);
    assert_eq!(screen.composer, ComposerState::Ready);
}

#[test]
fn a_quoted_switch_title_above_the_dialog_keeps_the_body() {
    let mut rows = vec!["  Switch model?".to_owned(), String::new()];
    rows.extend(capture(SWITCH_DIALOG));
    let prompt = read(&rows).prompt.expect("a confirm prompt");
    assert_eq!(prompt.kind, ChatPromptKind::Confirm);
    assert_eq!(prompt.body, prompt_in(SWITCH_DIALOG).body);
}

#[test]
fn a_closed_picker_reads_no_prompt() {
    let screen = read(&capture(SESSION_ONLY_SWITCH));
    assert_eq!(screen.prompt, None);
    assert_ne!(screen.composer, ComposerState::Dialog);
}

#[test]
fn plan_feedback_finds_its_option_by_label() {
    let mut screen = rows(&[
        "   Ready to code?",
        "",
        "   Here is Claude's plan:",
        "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        "   Add div to calc.py",
        "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
    ]);
    screen.push(format!("  {}", "─".repeat(90)));
    screen.extend(rows(&[
        "   Claude has written up a plan and is ready to execute. Would you like to proceed?",
        "",
        "   ❯ 1. Yes, and use auto mode",
        "     2. Yes, and bypass permissions",
        "     3. Yes, manually approve edits",
        "     4. Tell Claude what to change",
        "        shift+tab to approve with this feedback",
        "",
        "   ctrl+g to edit in Notepad · ~\\.claude\\plans\\plan.md",
    ]));
    let prompt = read(&screen).prompt.expect("a plan prompt");
    let answer = ChatAnswerKind::TypeSomething {
        text: "x".to_owned(),
    };
    let steps = recipe(&prompt, &answer).expect("a recipe").steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Digit(4)],
                expect: ScreenExpect::SameDialog,
            },
            RecipeStep {
                keys: vec![Key::Text("x".to_owned())],
                expect: ScreenExpect::SameDialog,
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ]
    );
}

#[test]
fn allow_with_text_needs_the_cursor_on_option_one() {
    let screen = read(&permission(
        &["   1. Yes", " ❯ 2. No"],
        Some(" Esc to cancel · Tab to amend"),
    ));
    let prompt = screen.prompt.expect("a permission prompt");
    assert!(prompt.can_amend);
    let answer = ChatAnswerKind::AllowWithText {
        text: "x".to_owned(),
    };
    assert_eq!(recipe(&prompt, &answer), Err(AnswerRefusal::NotThisDialog));
}
