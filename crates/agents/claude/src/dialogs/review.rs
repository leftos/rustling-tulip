//! Reads the review step that lists a question card's answers before they are
//! submitted.

use std::ops::Range;

use protocol::{ChatPrompt, ChatPromptKind, ChatQuestionTab};

use super::question::{dialog_width, footer_is_last};
use super::rows::{collect_options, find, numbered, prompt, rule_indices, text_block};
use super::wrap::push_row;
use super::{Parsed, REVIEW_TITLE, SUBMIT_ANSWERS};

const REVIEW_READY: &str = "Ready to submit your answers?";

/// Where a barless review's questions and answers end and its options start:
/// the last `Ready to submit your answers?` row drawn as the review step's
/// own and the row under it ([`ready_bounds`]), when one shows, else the row
/// of its own `1. Submit answers` option, which Claude Code 2.1.330 draws
/// with no ready row above it. A ready row quoted in a reply above the live
/// step fails its bounds, and the option row below it is the one read.
///
/// The option row is the step's own under the same end check
/// ([`options_are_last`]), with `→` answer rows above it.
fn review_ready(rows: &[String]) -> Option<(usize, usize)> {
    let ready = (0..rows.len())
        .rev()
        .find(|&index| rows[index].trim() == REVIEW_READY);
    if let Some(bounds) = ready.and_then(|ready| ready_bounds(rows, ready)) {
        return Some(bounds);
    }
    let option = (0..rows.len()).rev().find(|&index| {
        numbered(&rows[index]).is_some_and(|row| row.number == 1 && row.label == SUBMIT_ANSWERS)
    })?;
    let answered = rows[..option].iter().any(|row| row.trim().starts_with('→'));
    (answered && options_are_last(rows, option)).then_some((option, option))
}

/// The bounds a review anchored on its own `Ready to submit your answers?`
/// row at `ready` reads as: that row and the row under it, when `Submit
/// answers` is the first non-blank row after it, at most two rows below, and
/// its options end the screen. A row quoted in a reply has the input box's
/// `❯` row or a numbered list under its options instead.
fn ready_bounds(rows: &[String], ready: usize) -> Option<(usize, usize)> {
    let first = find(rows, ready + 1, |row| !row.trim().is_empty()).filter(|&i| i <= ready + 2)?;
    if numbered(&rows[first])?.label != SUBMIT_ANSWERS {
        return None;
    }
    options_are_last(rows, first).then_some((ready, ready + 1))
}

/// Whether the options starting at `first` end with nothing under them but
/// blank rows, rules and a footer's wrapped tail.
fn options_are_last(rows: &[String], first: usize) -> bool {
    let end = find(rows, first, |row| row.trim().is_empty()).unwrap_or(rows.len());
    footer_is_last(rows, end - 1)
}

/// The review step read with no readable tab bar, from the row its questions
/// and answers start on ([`review_start`]) down to its options, with no tabs.
pub(super) fn review_without_bar(rows: &[String]) -> Option<Parsed> {
    let (body_end, options_start) = review_ready(rows)?;
    let start = review_start(rows, body_end);
    Some(review(rows, start..body_end, options_start, Vec::new()))
}

/// Where a barless review's questions and answers start: the row under the
/// `Review your answers` title above `ready` when a wrapped bar leaves it on
/// screen, else the row under the last rule above it, else the grid's first
/// row when the whole dialog has scrolled off the top.
fn review_start(rows: &[String], ready: usize) -> usize {
    let title = (0..ready)
        .rev()
        .find(|&index| rows[index].trim() == REVIEW_TITLE);
    if let Some(title) = title {
        return title + 1;
    }
    rule_indices(rows)
        .into_iter()
        .rev()
        .find(|&index| index < ready)
        .map_or(0, |rule| rule + 1)
}

/// The review step read with its tab bar: the questions and answers under
/// `title`, then its options, which Claude Code 2.1.307 heads with a
/// `Ready to submit your answers?` row and 2.1.330 draws directly under the
/// answers. `None` for a step quoted in a reply, its options not ending the
/// screen: `HalfDrawn` is a live frame whose options are not drawn yet.
pub(super) fn parse_review(
    rows: &[String],
    title: usize,
    tabs: Vec<ChatQuestionTab>,
) -> Option<Parsed> {
    let body_start = title + 1;
    let bounds = find(rows, body_start, |row| row.trim() == REVIEW_READY)
        .and_then(|ready| ready_bounds(rows, ready))
        .or_else(|| submit_option(rows, body_start).map(|option| (option, option)));
    let Some((body_end, options_start)) = bounds else {
        let numbered_below = find(rows, body_start, |row| numbered(row).is_some()).is_some();
        return (!numbered_below).then_some(Parsed::HalfDrawn);
    };
    Some(review(rows, body_start..body_end, options_start, tabs))
}

/// The row of the review's `Submit answers` option at or after `from` whose
/// options end the screen: the lowest one, so a reply above the live step
/// quoting another does not answer for it.
fn submit_option(rows: &[String], from: usize) -> Option<usize> {
    (from..rows.len()).rev().find(|&index| {
        numbered(&rows[index]).is_some_and(|option| option.label == SUBMIT_ANSWERS)
            && options_are_last(rows, index)
    })
}

/// The review step's prompt: the questions and answers in `rows[body]`, then
/// its numbered options from `options_start` on, which end at the first
/// blank row. `body` starts at the row under the title for a review read
/// with its bar, and at [`review_start`]'s for one read without it.
pub(super) fn review(
    rows: &[String],
    body: Range<usize>,
    options_start: usize,
    tabs: Vec<ChatQuestionTab>,
) -> Parsed {
    let Some(first) = find(rows, options_start, |row| numbered(row).is_some()) else {
        return Parsed::HalfDrawn;
    };
    let end = find(rows, first, |row| row.trim().is_empty()).unwrap_or(rows.len());
    let options = collect_options(&rows[first..end], |_| false);
    let width = dialog_width(rows, body.start, end);
    Parsed::prompt(ChatPrompt {
        questions: tabs,
        ..prompt(
            ChatPromptKind::Review,
            REVIEW_TITLE.to_owned(),
            review_body(&rows[body], width),
            options,
        )
    })
}

/// The review's pairs as lines `<question> -> <answer>`: a `●` row starts
/// a question, a `→` row holds its answer, and any other row continues the
/// one before it ([`push_row`], in a dialog `width` columns wide). A long
/// question's rows carry a `│` gutter, taken off as [`question_text`] takes
/// it.
pub(super) fn review_body(rows: &[String], width: usize) -> String {
    if !rows.iter().any(|row| row.trim().starts_with('●')) {
        return header_answer_body(rows, width);
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut upper = "";
    for row in rows {
        let text = row.trim();
        let text = text.strip_prefix('│').map_or(text, str::trim_start);
        if let Some(question) = text.strip_prefix('●') {
            pairs.push((question.trim().to_owned(), String::new()));
        } else if let Some((question, answer)) = pairs.last_mut() {
            if let Some(given) = text.strip_prefix('→') {
                given.trim().clone_into(answer);
            } else if !text.is_empty() {
                let target = if answer.is_empty() { question } else { answer };
                push_row(target, upper, text, width);
            }
        }
        upper = if text.is_empty() { "" } else { row };
    }
    let lines: Vec<String> = pairs
        .iter()
        .map(|(question, answer)| format!("{question} -> {answer}"))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    text_block(&lines, 0)
}

/// A 2.1.339 review's pairs as lines `<header> -> <answer>`: each row
/// `Header:  answer` names its question by header, and a row with no colon
/// continues the answer above it ([`push_row`], in a dialog `width` columns
/// wide).
fn header_answer_body(rows: &[String], width: usize) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut upper = "";
    for row in rows {
        let text = row.trim();
        if let Some((header, answer)) = text.split_once(':') {
            pairs.push((header.trim().to_owned(), answer.trim().to_owned()));
        } else if let Some((_, answer)) = pairs.last_mut()
            && !text.is_empty()
        {
            push_row(answer, upper, text, width);
        }
        upper = if text.is_empty() { "" } else { row };
    }
    let lines: Vec<String> = pairs
        .iter()
        .map(|(header, answer)| format!("{header} -> {answer}"))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    text_block(&lines, 0)
}
