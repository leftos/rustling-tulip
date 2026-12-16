//! Questions whose options carry a preview, and how their labels and
//! descriptions join.

use protocol::{ChatOption, ChatPromptKind, ComposerState};

use super::support::{capture, prompt_in};
use crate::dialogs::options::options_and_preview;
use crate::dialogs::read;

/// What a preview question's capture reads as: subject, option labels,
/// cursor and the focused option's preview.
type PreviewReading = (
    &'static str,
    &'static str,
    &'static [&'static str],
    u32,
    &'static str,
);

const GRID_PREVIEW: &str = "+--------+\n| A  B   |\n| C  D   |\n| E  F   |\n+--------+";

/// The preview captures and what each reads as.
fn preview_readings() -> [PreviewReading; 9] {
    let layout: &[&str] = &["Grid", "List"];
    let style: &[&str] = &["Type hints", "Plain"];
    let shape: &[&str] = &[
        "An option label of some length 1",
        "An option label of some length 2",
        "An option label of some length 3",
    ];
    [
        (
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview3-first.txt"
            ),
            "Which layout?",
            &["Grid", "List", "Stack"],
            1,
            GRID_PREVIEW,
        ),
        (
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview3-digit-2.txt"
            ),
            "Which layout?",
            &["Grid", "List", "Stack"],
            2,
            "+--------+\n| A      |\n| B      |\n| C      |\n+--------+",
        ),
        (
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview-multi-q1.txt"
            ),
            "Which layout?",
            layout,
            1,
            GRID_PREVIEW,
        ),
        (
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview-multi-q2.txt"
            ),
            "Which theme?",
            &["Light", "Dark"],
            1,
            "+--------+\n| light  |\n| #fff   |\n| bg     |\n+--------+",
        ),
        (
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview-first.txt"
            ),
            "Which layout?",
            layout,
            1,
            "+-----+ +-----+ +-----+\n| [] | | [] | | [] |\n+-----+ +-----+ +-----+\n\
                 +-----+ +-----+ +-----+\n| [] | | [] | | [] |\n+-----+ +-----+ +-----+",
        ),
        (
            include_str!(
                "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview-down.txt"
            ),
            "Which layout?",
            layout,
            2,
            "+------------------------+\n| [] Item one            |\n| [] Item two            |\n\
                 | [] Item three          |\n+------------------------+",
        ),
        (
            include_str!("../../../../../daemon/src/screen/fixtures/v39-ask-q3.txt"),
            "Which code style should the functions use?",
            style,
            1,
            "def add(a: float, b: float) -> float:\n    return a + b",
        ),
        (
            include_str!("../../../../../daemon/src/screen/fixtures/v40-ask-q3-down.txt"),
            "Which code style should the functions use?",
            style,
            2,
            "def add(a, b):\n    return a + b",
        ),
        (
            include_str!("../../../../../daemon/src/screen/fixtures/v2319-ask-preview-w120.txt"),
            PREVIEW_W120_QUESTION,
            shape,
            1,
            "fn shape() {\n    let a = 1;\n    let b = 2;\n    a + b\n}",
        ),
    ]
}

/// The question of `v2319-ask-preview-w120.txt`, read without its gutter.
const PREVIEW_W120_QUESTION: &str = "bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike \
        november oscar papa alpha bravo ch?";

#[test]
fn a_preview_question_reads_as_a_question_with_its_preview() {
    for (text, subject, labels, cursor, preview) in preview_readings() {
        let screen = read(&capture(text));
        assert_eq!(screen.composer, ComposerState::Dialog, "{subject}");
        let prompt = screen.prompt.expect("the preview question's prompt");
        assert_eq!(prompt.kind, ChatPromptKind::Question, "{subject}");
        assert_eq!(prompt.subject, subject);
        let read_labels: Vec<&str> = prompt
            .options
            .iter()
            .map(|option| option.label.as_str())
            .collect();
        assert_eq!(read_labels, labels, "{subject}");
        for option in &prompt.options {
            assert_eq!(option.description, None, "{subject}");
        }
        assert_eq!(prompt.cursor, Some(cursor), "{subject}");
        assert_eq!(prompt.preview.as_deref(), Some(preview), "{subject}");
    }
    let notes = read(&capture(include_str!(
        "../../../../../daemon/src/screen/fixtures/v41-ask-notes.txt"
    )));
    assert_eq!(notes.composer, ComposerState::Dialog);
    assert_eq!(notes.prompt, None, "a note being typed is no prompt");
    let review = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/claude--v2330-ask-preview-multi-review.txt"
    ));
    assert_eq!(review.kind, ChatPromptKind::Review);
    assert_eq!(review.preview, None);
    let plain = prompt_in(include_str!(
        "../../../../../daemon/src/screen/fixtures/v31-ask-q1.txt"
    ));
    assert_eq!(plain.kind, ChatPromptKind::Question);
    assert_eq!(plain.preview, None);
}

/// A preview question's footer, offering notes.
const PREVIEW_FOOTER: &str = "Enter to select · ↑/↓ to navigate · n to add notes · Esc to cancel";

/// The options `rows` read as on a preview question whose options column
/// is `column` cells wide: a `Notes:` row drawn at that column marks the
/// column, as a capture draws it.
fn preview_options(rows: &[&str], column: usize) -> Vec<ChatOption> {
    let mut rows: Vec<String> = rows.iter().map(|row| (*row).to_owned()).collect();
    rows.push(format!("{}Notes: press n to add notes", " ".repeat(column)));
    let (found, _) =
        options_and_preview(&rows, PREVIEW_FOOTER, 120).expect("a preview question's options");
    found.options
}

#[test]
fn a_preview_question_joins_an_option_label_wrapped_under_the_column() {
    let options = preview_options(&["❯ 1. An option label of some", "    length 1"], 34);
    assert_eq!(options.len(), 1);
    assert_eq!(options[0].label, "An option label of some length 1");
    assert_eq!(options[0].description, None);
}

#[test]
fn a_preview_question_reads_a_deeper_row_under_a_short_label_as_its_description() {
    let options = preview_options(&["❯ 1. Yes", "     The short answer"], 34);
    assert_eq!(options[0].label, "Yes");
    assert_eq!(options[0].description.as_deref(), Some("The short answer"));
}

#[test]
fn a_preview_question_joins_a_label_wrapped_over_three_rows() {
    let options = preview_options(
        &[
            "❯ 1. An option label of some",
            "    length one and then some more",
            "    and more",
        ],
        34,
    );
    assert_eq!(
        options[0].label,
        "An option label of some length one and then some more and more"
    );
    assert_eq!(options[0].description, None);
}

#[test]
fn a_preview_question_reads_a_row_after_a_short_wrap_as_a_description() {
    let options = preview_options(
        &[
            "❯ 1. An option label of some",
            "    length 1",
            "    The short note",
        ],
        34,
    );
    assert_eq!(options[0].label, "An option label of some length 1");
    assert_eq!(options[0].description.as_deref(), Some("The short note"));
}

#[test]
fn a_preview_question_joins_a_two_digit_options_label_at_its_own_indent() {
    let options = preview_options(&["  10. An option label of some", "     length 10"], 34);
    assert_eq!(options[0].number, 10);
    assert_eq!(options[0].label, "An option label of some length 10");
    assert_eq!(options[0].description, None);
}

#[test]
fn a_plain_question_reads_a_deeper_row_as_its_description() {
    let rows: Vec<String> = ["❯ 1. An option label of some", "    length 1"]
        .iter()
        .map(|row| (*row).to_owned())
        .collect();
    let (found, preview) = options_and_preview(
        &rows,
        "Enter to select · ↑/↓ to navigate · Esc to cancel",
        120,
    )
    .expect("a question's options");
    assert_eq!(preview, None);
    assert_eq!(found.options[0].label, "An option label of some");
    assert_eq!(found.options[0].description.as_deref(), Some("length 1"));
}
