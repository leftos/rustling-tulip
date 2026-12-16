//! Screens that name an overlay without showing one, and the keys that close
//! one.

use agent_api::{AnswerRefusal, Key, RecipeStep, ScreenExpect};
use protocol::{ChatAnswerKind, ChatOption, ChatPrompt, ChatPromptKind, ComposerState};

use super::support::{capture, prompt_in};
use crate::dialogs::{read, recipe};

/// An idle 2.1.330 screen, whose prompt box is empty.
const IDLE_V2330: &str = include_str!(
    "../../../../../daemon/src/screen/fixtures/claude--v2330-default-mode-setting-bg-shell.txt"
);

#[test]
fn a_draft_naming_a_rewind_choice_reads_no_overlay() {
    let lines: Vec<String> = IDLE_V2330
        .lines()
        .map(|line| {
            if line.trim_end() == "❯" {
                "❯ Summarize up to here".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert!(
        lines.iter().any(|line| line == "❯ Summarize up to here"),
        "the box holds the draft"
    );
    let screen = read(&lines);
    assert_eq!(screen.composer, ComposerState::Draft);
    assert_eq!(screen.prompt, None);
}

#[test]
fn a_transcript_line_naming_a_rewind_choice_reads_no_overlay() {
    // The row just above the box's upper rule.
    let text = IDLE_V2330.replace(
        "✻ Brewed for 2s · done 3:25 PM · 1 shell still running",
        "  3. Summarize up to here",
    );
    assert!(text.contains("  3. Summarize up to here"));
    let screen = read(&capture(&text));
    assert!(
        !matches!(screen.composer, ComposerState::Overlay { .. }),
        "{:?}",
        screen.composer
    );
}

/// The idle 2.1.330 screen with its empty box row replaced by `box_rows`.
fn idle_with_box(box_rows: &[&str]) -> Vec<String> {
    let mut rows = Vec::new();
    for line in IDLE_V2330.lines() {
        if line.trim_end() == "❯" {
            rows.extend(box_rows.iter().map(|&row| row.to_owned()));
        } else {
            rows.push(line.to_owned());
        }
    }
    assert!(
        rows.iter().any(|row| row == box_rows[0]),
        "the box holds the draft"
    );
    rows
}

/// `rows` read as a draft, with no overlay and no prompt.
fn reads_as_a_draft(rows: &[String]) {
    let screen = read(rows);
    assert_eq!(screen.composer, ComposerState::Draft, "{rows:?}");
    assert_eq!(screen.prompt, None);
}

#[test]
fn a_numbered_draft_naming_a_rewind_choice_reads_no_overlay() {
    reads_as_a_draft(&idle_with_box(&[
        "❯ 1. Summarize up to here, then run the tests",
    ]));
}

#[test]
fn a_multi_line_draft_row_naming_a_rewind_choice_reads_no_overlay() {
    reads_as_a_draft(&idle_with_box(&["❯ first", "  2. Summarize up to here"]));
}

#[test]
fn a_draft_naming_the_transcript_reads_no_overlay() {
    reads_as_a_draft(&idle_with_box(&["❯ Showing detailed transcript"]));
    reads_as_a_draft(&idle_with_box(&["❯ q/ctrl+o to exit"]));
}

#[test]
fn a_draft_row_reading_esc_to_close_reads_no_overlay() {
    reads_as_a_draft(&idle_with_box(&["❯ first", "  Esc to close"]));
}

#[test]
fn a_rewind_choice_with_the_cursor_on_summarize_reads_as_its_overlay() {
    let text =
        include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-confirm.txt")
            .replace("  ❯ 1. Restore conversation", "    1. Restore conversation")
            .replace("    3. Summarize up to here", "  ❯ 3. Summarize up to here");
    assert!(text.contains("  ❯ 3. Summarize up to here"));
    assert_eq!(
        read(&capture(&text)).composer,
        ComposerState::Overlay {
            name: "rewind_restore".to_owned()
        }
    );
}

#[test]
fn a_start_screen_reads_no_overlay() {
    // The first screen a session draws: its folder trust prompt.
    let screen = read(&capture(include_str!(
        "../../../../../daemon/src/screen/fixtures/v01-start.txt"
    )));
    assert!(
        !matches!(screen.composer, ComposerState::Overlay { .. }),
        "{:?}",
        screen.composer
    );
    assert_ne!(
        screen.prompt.map(|prompt| prompt.kind),
        Some(ChatPromptKind::Overlay)
    );
}

/// An overlay's Close prompt with `subject`.
fn overlay_prompt(subject: &str) -> ChatPrompt {
    ChatPrompt {
        id: String::new(),
        kind: ChatPromptKind::Overlay,
        subject: subject.to_owned(),
        body: String::new(),
        options: vec![ChatOption {
            number: 1,
            label: "Close".to_owned(),
            description: None,
            selected: false,
        }],
        questions: Vec::new(),
        can_amend: false,
        always_allow_tip: None,
        multi: false,
        cursor: None,
        adjust: None,
        preview: None,
    }
}

#[test]
fn an_overlay_close_types_its_overlays_key() {
    let q = || Key::Text("q".to_owned());
    let cases = [
        ("Transcript", q(), ScreenExpect::DialogGone),
        ("Transcript shortcuts", q(), ScreenExpect::DialogGone),
        (
            "Transcript search",
            Key::Esc,
            ScreenExpect::NextPrompt(ChatPromptKind::Overlay),
        ),
        ("Side question", Key::Esc, ScreenExpect::DialogGone),
    ];
    for (subject, key, expect) in cases {
        let prompt = overlay_prompt(subject);
        assert_eq!(
            recipe(&prompt, &ChatAnswerKind::Option { number: 1 }).map(|recipe| recipe.steps),
            Ok(vec![RecipeStep {
                keys: vec![key],
                expect,
            }]),
            "{subject}"
        );
        for answer in [ChatAnswerKind::Option { number: 2 }, ChatAnswerKind::Submit] {
            assert_eq!(
                recipe(&prompt, &answer),
                Err(AnswerRefusal::NotThisDialog),
                "{subject} {answer:?}"
            );
        }
    }
    // A Rewind prompt's Close is its last option, whatever its number.
    let picker = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    ));
    assert_eq!(
        recipe(&picker, &ChatAnswerKind::Option { number: 4 }).map(|recipe| recipe.steps),
        Ok(vec![RecipeStep {
            keys: vec![Key::Esc],
            expect: ScreenExpect::Any,
        }]),
        "Rewind's Close"
    );
    assert_eq!(
        recipe(
            &overlay_prompt("Elsewhere"),
            &ChatAnswerKind::Option { number: 1 }
        ),
        Err(AnswerRefusal::NotThisDialog),
        "a subject in no overlay row"
    );
}

#[test]
fn a_picker_message_reading_close_is_a_row_not_close() {
    let text = include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    )
    .replace("    WRITEFILE please create cats.md", "    Close");
    assert!(text.contains("\n    Close\n    cats.md +3\n"));
    let picker = prompt_in(&text);
    assert_eq!(
        picker.options.first().map(|option| option.label.as_str()),
        Some("Close"),
        "the first row reads Close"
    );
    assert_eq!(
        recipe(&picker, &ChatAnswerKind::Option { number: 1 }).map(|recipe| recipe.steps),
        Ok(vec![
            RecipeStep {
                keys: vec![Key::Up, Key::Up],
                expect: ScreenExpect::OptionSelected(1),
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ]),
        "the Close-reading row is answered like any other"
    );
    assert_eq!(
        recipe(&picker, &ChatAnswerKind::Option { number: 4 }).map(|recipe| recipe.steps),
        Ok(vec![RecipeStep {
            keys: vec![Key::Esc],
            expect: ScreenExpect::Any,
        }]),
        "the last option is the Close"
    );
}
