//! Closable overlays, the Rewind picker and choice, and `/btw`.

use agent_api::{Key, RecipeStep, ScreenExpect};
use protocol::{ChatOption, ChatPrompt, ChatPromptKind, ComposerState};

use super::support::{capture, pick, prompt_in};
use crate::dialogs::{read, recipe};

/// The 2.1.330 overlays the chat can close with no options of their own:
/// the capture, the overlay's name and its prompt's subject, which is the
/// overlay's. The two Rewind screens are read on their own.
const CLOSABLE_OVERLAYS: [(&str, &str, &str); 6] = [
    (
        include_str!(
            "../../../../../daemon/src/screen/fixtures/claude--v2330-transcript-overlay.txt"
        ),
        "transcript",
        "Transcript",
    ),
    (
        include_str!(
            "../../../../../daemon/src/screen/fixtures/claude--v2330-transcript-overlay-search.txt"
        ),
        "transcript_search",
        "Transcript search",
    ),
    (
        include_str!(
            "../../../../../daemon/src/screen/fixtures/claude--v2330-transcript-overlay-search-match.txt"
        ),
        "transcript",
        "Transcript",
    ),
    (
        include_str!(
            "../../../../../daemon/src/screen/fixtures/claude--v2330-transcript-overlay-shortcuts.txt"
        ),
        "transcript_shortcuts",
        "Transcript shortcuts",
    ),
    (
        include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-btw-pending.txt"),
        "btw_pending",
        "Side question",
    ),
    (
        include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-btw-answer.txt"),
        "btw",
        "Side question",
    ),
];

#[test]
fn each_closable_overlay_reads_with_its_close_prompt() {
    for (text, name, subject) in CLOSABLE_OVERLAYS {
        let screen = read(&capture(text));
        assert_eq!(
            screen.composer,
            ComposerState::Overlay {
                name: name.to_owned()
            },
            "{name}"
        );
        let prompt = screen.prompt.expect("an overlay shows its Close prompt");
        assert_eq!(prompt.kind, ChatPromptKind::Overlay, "{name}");
        assert_eq!(prompt.subject, subject, "{name}");
        let body = match name {
            "btw" => "what is 2+2? one word\n\nFour",
            "btw_pending" => "what is 2+2? one word",
            _ => "",
        };
        assert_eq!(prompt.body, body, "{name}");
        assert_eq!(
            prompt.options,
            [ChatOption {
                number: 1,
                label: "Close".to_owned(),
                description: None,
                selected: false,
            }],
            "{name}"
        );
    }
}

/// A Rewind picker's message row: its text and the sub-line under it.
fn message(number: u32, label: &str, description: Option<&str>) -> ChatOption {
    ChatOption {
        number,
        label: label.to_owned(),
        description: description.map(str::to_owned),
        selected: false,
    }
}

/// The message the Rewind picker's cursor is on.
fn current(number: u32, label: &str, description: Option<&str>) -> ChatOption {
    ChatOption {
        selected: true,
        ..message(number, label, description)
    }
}

/// The Close option an overlay's prompt ends with.
fn closing(number: u32) -> ChatOption {
    message(number, "Close", None)
}

#[test]
fn a_rewind_picker_reads_its_rows_cursor_and_close() {
    let picker = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    ));
    assert_eq!(picker.kind, ChatPromptKind::Overlay);
    assert_eq!(picker.subject, "Rewind");
    assert_eq!(
        picker.body,
        "Restore the code and/or conversation to the point before…"
    );
    assert_eq!(
        picker.options,
        [
            message(1, "WRITEFILE please create cats.md", Some("cats.md +3")),
            message(2, "say ok", Some("No code changes")),
            current(3, "(current)", None),
            closing(4),
        ]
    );
    assert_eq!(picker.cursor, Some(3));
    let up = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code-up2.txt"
    ));
    assert_eq!(up.cursor, Some(1));
    assert!(up.options[0].selected);
}

#[test]
fn a_picker_message_reading_rewind_is_a_row() {
    let text = include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    )
    .replace("    WRITEFILE please create cats.md", "    Rewind");
    assert!(text.contains("\n    Rewind\n    cats.md +3\n"));
    let picker = prompt_in(&text);
    assert_eq!(
        picker.body,
        "Restore the code and/or conversation to the point before…"
    );
    assert_eq!(
        picker
            .options
            .iter()
            .map(|option| (option.number, option.label.as_str()))
            .collect::<Vec<_>>(),
        [(1, "Rewind"), (2, "say ok"), (3, "(current)"), (4, "Close")]
    );
    assert_eq!(picker.cursor, Some(3));
    // With the cursor on that row it is still the same prompt.
    let moved = text.replace("    Rewind\n", "  ❯ Rewind\n");
    assert!(moved.contains("\n  ❯ Rewind\n"));
    let moved = prompt_in(&moved);
    assert_eq!(moved.cursor, Some(1));
    assert_eq!(moved.body, picker.body);
    assert_eq!(
        moved
            .options
            .iter()
            .map(|option| option.number)
            .collect::<Vec<_>>(),
        picker
            .options
            .iter()
            .map(|option| option.number)
            .collect::<Vec<_>>()
    );
}

/// The Rewind picker's options as (number, label) pairs.
fn numbered(prompt: &ChatPrompt) -> Vec<(u32, &str)> {
    prompt
        .options
        .iter()
        .map(|option| (option.number, option.label.as_str()))
        .collect()
}

/// The Rewind picker capture with a row drawn above its first message.
fn picker_with_top_row(row: &str) -> String {
    let text = include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    );
    let first = "\n    WRITEFILE please create cats.md\n";
    assert!(text.contains(first));
    text.replace(first, &format!("\n{row}{first}"))
}

#[test]
fn a_scrolled_rewind_picker_numbers_messages_from_the_top_of_the_list() {
    let picker = prompt_in(&picker_with_top_row("    ↑ 2 more"));
    assert_eq!(
        numbered(&picker),
        [
            (3, "WRITEFILE please create cats.md"),
            (4, "say ok"),
            (5, "(current)"),
            (6, "Close")
        ]
    );
    assert_eq!(picker.cursor, Some(5));
    assert!(
        picker
            .body
            .ends_with("\n\n2 earlier messages are in the terminal."),
        "{}",
        picker.body
    );
}

#[test]
fn a_rewind_pick_keeps_its_number_when_the_picker_scrolls() {
    let a = prompt_in(&picker_with_top_row("    ↑ 1 more"));
    assert_eq!(
        numbered(&a),
        [
            (2, "WRITEFILE please create cats.md"),
            (3, "say ok"),
            (4, "(current)"),
            (5, "Close")
        ]
    );
    assert_eq!(a.cursor, Some(4));
    let steps = recipe(&a, &pick(2)).expect("a recipe").steps;
    assert_eq!(
        steps,
        [
            RecipeStep {
                keys: vec![Key::Up, Key::Up],
                expect: ScreenExpect::OptionSelected(2),
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ]
    );
    // Claude Code scrolls the window as the cursor reaches its top row.
    let text = include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    );
    let rows = "\n    WRITEFILE please create cats.md\n    cats.md +3\n";
    assert!(text.contains(rows) && text.contains("\n  ❯ (current)\n"));
    let b = text
        .replace(
            rows,
            "\n    first message\n    No code changes\n\n  ❯ WRITEFILE please create cats.md\n    cats.md +3\n",
        )
        .replace("\n  ❯ (current)\n", "\n    ↓ 1 more\n");
    let b = prompt_in(&b);
    assert_eq!(b.cursor, Some(2));
    assert_eq!(
        b.options
            .iter()
            .find(|option| option.number == 2)
            .map(|option| option.label.as_str()),
        Some("WRITEFILE please create cats.md")
    );
}

#[test]
fn a_picker_with_only_a_down_mark_keeps_numbering_from_one() {
    let text = include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-picker-code.txt"
    );
    assert!(text.contains("\n  ❯ (current)\n"));
    let picker = prompt_in(&text.replace("\n  ❯ (current)\n", "\n    ↓ 1 more\n"));
    assert_eq!(
        numbered(&picker),
        [
            (1, "WRITEFILE please create cats.md"),
            (2, "say ok"),
            (3, "Close")
        ]
    );
}

#[test]
fn a_rewind_choice_reads_its_options_cursor_and_close() {
    let choice = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-confirm-code.txt"
    ));
    assert_eq!(choice.kind, ChatPromptKind::Overlay);
    assert_eq!(choice.subject, "Rewind");
    let body = "Restore to the point before you sent this message:\n\
                    WRITEFILE please create cats.md\n\n\
                    (52s ago)\n\
                    The conversation goes back to before this message.\n\
                    The code will be restored -3 in cats.md.\n\
                    ⚠ Restored files go back whole, losing later changes by anyone. \
                    Bash changes to other files are not undone.";
    assert_eq!(choice.body, body);
    assert_eq!(
        choice.options,
        [
            current(1, "Restore code and conversation", None),
            message(2, "Restore conversation", None),
            message(3, "Restore code", None),
            message(4, "Summarize from here", None),
            message(5, "Summarize up to here", None),
            message(6, "Never mind", None),
            closing(7),
        ]
    );
    assert_eq!(choice.cursor, Some(1));
    let down = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-rewind-confirm-code-down.txt"
    ));
    assert!(down.body.contains("\nThe code will be unchanged.\n"));
    assert!(
        down.body
            .ends_with("Bash changes to other files are not undone.")
    );
    assert_eq!(down.cursor, Some(2));
}

/// A `/btw` side question's screen as 2.1.330 draws it once answered.
const BTW_ANSWER: &str =
    include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-btw-answer.txt");

#[test]
fn a_btw_answer_reads_its_question_and_answer() {
    assert_eq!(prompt_in(BTW_ANSWER).body, "what is 2+2? one word\n\nFour");
}

#[test]
fn a_pending_btw_reads_its_question_alone() {
    let pending =
        include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-btw-pending.txt");
    assert_eq!(prompt_in(pending).body, "what is 2+2? one word");
}

#[test]
fn a_multi_row_btw_answer_keeps_its_rows() {
    let text = BTW_ANSWER.replace("    Four", "    One\n      two\n    three");
    assert!(text.contains("      two"));
    assert_eq!(
        prompt_in(&text).body,
        "what is 2+2? one word\n\nOne\n  two\nthree"
    );
}

/// The question row `  /btw what is 2+2? one word` split over two rows,
/// the second at the first's indent.
fn wrap_question(text: &str) -> String {
    let wrapped = text.replace(
        "  /btw what is 2+2? one word",
        "  /btw what is 2+2?\n  one word",
    );
    assert!(wrapped.contains("\n  one word\n"));
    wrapped
}

#[test]
fn a_wrapped_btw_question_reads_whole() {
    assert_eq!(
        prompt_in(&wrap_question(BTW_ANSWER)).body,
        "what is 2+2? one word\n\nFour"
    );
}

#[test]
fn a_wrapped_pending_btw_question_reads_whole() {
    let pending =
        include_str!("../../../../../daemon/src/screen/fixtures/claude--v2330-btw-pending.txt");
    assert_eq!(
        prompt_in(&wrap_question(pending)).body,
        "what is 2+2? one word"
    );
}

#[test]
fn a_btw_screen_with_no_question_reads_no_body() {
    let text = BTW_ANSWER.replace("  /btw what is 2+2? one word", "");
    assert!(!text.contains("/btw what"));
    let screen = read(&capture(&text));
    assert_eq!(
        screen.composer,
        ComposerState::Overlay {
            name: "btw".to_owned()
        }
    );
    assert_eq!(screen.prompt.expect("the Close prompt").body, "");
}
