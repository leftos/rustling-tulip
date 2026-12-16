//! Small tests of review, gutter, and wrapped-rule screen readings.

use protocol::{ChatPromptKind, ComposerState};

use super::dialog_cases::{
    LONG_QUESTION, V2330_GUTTER_REVIEW_BODY, V2330_REVIEW_BODY, V2330_WIDE_REVIEW_BODY,
};
use super::support::{prompt_of, read_capture};

#[test]
fn a_long_question_reads_without_its_gutter() {
    let prompt = prompt_of(include_str!(
        "../../fixtures/v2319-ask-long-question-w120.txt"
    ));
    assert_eq!(prompt.subject, LONG_QUESTION);
}

/// The question of `v2-ask-wrapped-rule-w297.txt`, drawn 2 columns in:
/// each full-width rule wraps a `──` row under itself, between the rule
/// and the tab bar.
const WRAPPED_RULE_QUESTION: &str = "\"The export button moves to the toolbar\" touches \
        the same file as the open layout branch. Where should it land?";

#[test]
fn a_question_under_a_wrapped_rule_reads_its_tab_bar() {
    let prompt = prompt_of(include_str!("../../fixtures/v2-ask-wrapped-rule-w297.txt"));
    let labels: Vec<&str> = prompt
        .questions
        .iter()
        .map(|tab| tab.label.as_str())
        .collect();
    assert_eq!(labels, ["Pick a branch"]);
    assert_eq!(prompt.subject, WRAPPED_RULE_QUESTION);
}

/// Claude Code 2.1.330 draws no `Ready to submit your answers?` row: the
/// options follow the answers directly.
#[test]
fn a_review_without_its_ready_row_reads_as_the_review() {
    let prompt = prompt_of(include_str!(
        "../../fixtures/claude--v2330-ask-review-w54.txt"
    ));
    assert_eq!(prompt.kind, ChatPromptKind::Review);
    assert_eq!(prompt.subject, "Review your answers");
    assert_eq!(prompt.body, V2330_REVIEW_BODY);
    let options: Vec<(u32, &str)> = prompt
        .options
        .iter()
        .map(|option| (option.number, option.label.as_str()))
        .collect();
    assert_eq!(options, [(1, "Submit answers"), (2, "Cancel")]);
}

#[test]
fn a_wide_review_without_its_ready_row_reads_as_the_review() {
    let prompt = prompt_of(include_str!(
        "../../fixtures/claude--v2330-ask-review-w120.txt"
    ));
    assert_eq!(prompt.kind, ChatPromptKind::Review);
    assert_eq!(prompt.subject, "Review your answers");
    assert_eq!(prompt.body, V2330_WIDE_REVIEW_BODY);
    let options: Vec<(u32, &str)> = prompt
        .options
        .iter()
        .map(|option| (option.number, option.label.as_str()))
        .collect();
    assert_eq!(options, [(1, "Submit answers"), (2, "Cancel")]);
}

#[test]
fn a_review_question_behind_a_gutter_reads_whole() {
    let prompt = prompt_of(include_str!(
        "../../fixtures/claude--v2330-ask-review-gutter-w54--synthesized.txt"
    ));
    assert_eq!(prompt.kind, ChatPromptKind::Review);
    assert_eq!(prompt.body, V2330_GUTTER_REVIEW_BODY);
}

/// A reply quoting the review step whole, its tab bar included, is
/// transcript: the quoted options do not end the screen.
#[test]
fn a_quoted_review_with_its_bar_is_no_dialog() {
    let screen = read_capture(include_str!(
        "../../fixtures/claude--v2330-review-quoted-with-bar--synthesized.txt"
    ));
    assert!(
        screen.prompt.is_none(),
        "{:?}",
        screen.prompt.map(|p| p.subject)
    );
    assert_eq!(screen.composer, ComposerState::Ready);
}

/// A quoted `Ready to submit your answers?` row above the live review
/// does not hide it.
#[test]
fn a_review_under_a_quoted_ready_row_reads_as_the_review() {
    let prompt = prompt_of(include_str!(
        "../../fixtures/claude--v2330-review-under-quoted-ready--synthesized.txt"
    ));
    assert_eq!(prompt.kind, ChatPromptKind::Review);
    assert_eq!(prompt.subject, "Review your answers");
    assert_eq!(prompt.body, V2330_WIDE_REVIEW_BODY);
    let options: Vec<(u32, &str)> = prompt
        .options
        .iter()
        .map(|option| (option.number, option.label.as_str()))
        .collect();
    assert_eq!(options, [(1, "Submit answers"), (2, "Cancel")]);
}
