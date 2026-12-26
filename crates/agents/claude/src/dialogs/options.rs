//! Reads a question's options, their descriptions and checkboxes, and the
//! preview box drawn beside them.

use protocol::ChatOption;

use super::rows::{cap_body, cells, char_at_cell, indent_of, numbered};
use super::side_panel::cut_rows;
use super::wrap::push_row;
use super::{BOX_OFF, BOX_ON, CHAT_ABOUT_THIS, CURSOR, TYPE_SOMETHING};

/// How Claude Code 2.1.339 labels the own-text option, read as
/// [`TYPE_SOMETHING`].
const TYPE_SOMETHING_ELSE: &str = "Type something else";

/// The unnumbered rows a multi-select question is submitted from: `Next`,
/// or `Submit` on a card's last question.
const SUBMIT_ROWS: [&str; 2] = ["Next", "Submit"];

/// The hint a question step's footer carries when its options have previews.
const NOTES_HINT: &str = "n to add notes";

/// The hint a previews step's footer adds while a note is being typed.
const NOTES_EDITOR: &str = "ctrl+g to edit";

/// The start of the row under a previews step's box that holds its note.
const NOTES_ROW: &str = "Notes:";

/// The corners a question step draws its focused option's preview box with.
const PREVIEW_TOP_LEFT: char = '┌';
const PREVIEW_TOP_RIGHT: char = '┐';
const PREVIEW_BOTTOM_LEFT: char = '└';

/// A question step's options, whether they carry boxes, and the option the
/// cursor is on.
pub(super) struct QuestionOptions {
    pub(super) options: Vec<ChatOption>,
    pub(super) multi: bool,
    pub(super) cursor: Option<u32>,
}

/// The options among a question step's `rows`: each numbered row's label
/// (its box taken off, `Type something.` without its period), the deeper
/// indented rows under it joined as its description ([`push_row`], in a
/// dialog `width` columns wide). Cut at a preview's `column`, a deeper row
/// that wraps on from the label's last drawn row continues the label
/// ([`joins_label`]) until one does not; the rows from there down are the
/// description. `selected` is the tick on a multi-select question and the
/// cursor otherwise. The `Next` row and `Chat about this` are not options.
fn question_options(rows: &[String], width: usize, column: Option<usize>) -> QuestionOptions {
    let mut found = QuestionOptions {
        options: Vec::new(),
        multi: false,
        cursor: None,
    };
    let mut indent = 0;
    let mut upper = "";
    let mut label_row = "";
    let mut wraps = false;
    for row in rows {
        if let Some(option) = numbered(row) {
            indent = option.indent;
            upper = "";
            label_row = row;
            wraps = column.is_some();
            let (ticked, label) = checkbox(option.label);
            found.multi |= ticked.is_some();
            if option.selected {
                found.cursor = Some(option.number);
            }
            let own_text =
                label == TYPE_SOMETHING_ELSE || label.strip_suffix('.') == Some(TYPE_SOMETHING);
            let label = if own_text { TYPE_SOMETHING } else { label };
            found.options.push(ChatOption {
                number: option.number,
                label: label.to_owned(),
                description: None,
                selected: ticked.unwrap_or(option.selected),
            });
            continue;
        }
        let Some(text) = deeper_text(row, indent) else {
            upper = "";
            continue;
        };
        if let Some(last) = found.options.last_mut() {
            if joins_label(column, wraps, label_row, text) {
                last.label.push(' ');
                last.label.push_str(text);
                label_row = row;
            } else {
                wraps = false;
                let description = last.description.get_or_insert_with(String::new);
                push_row(description, upper, text, width);
            }
            upper = row;
        }
    }
    found
        .options
        .retain(|option| option.label != CHAT_ABOUT_THIS);
    found
}

/// The text of `row` as a line under the option whose number row is `indent`
/// spaces in: `row` trimmed, while it is not blank, is not a `Next` or
/// `Submit` row ([`SUBMIT_ROWS`]), and is drawn deeper than `indent`.
fn deeper_text(row: &str, indent: usize) -> Option<&str> {
    let text = row.trim();
    let unmarked = text.strip_prefix(CURSOR).unwrap_or(text).trim();
    if text.is_empty() || SUBMIT_ROWS.contains(&unmarked) || indent_of(row) <= indent {
        return None;
    }
    Some(text)
}

/// Whether the deeper row `text` under an option whose last drawn label row
/// is `label_row` wraps on from it: only when the rows were cut at a preview
/// `column` and the label is still wrapping, and `text`'s first word does not
/// fit the cells left after `label_row`.
fn joins_label(column: Option<usize>, wraps: bool, label_row: &str, text: &str) -> bool {
    column.is_some_and(|column| wraps && continues_label(label_row, text, column))
}

/// Whether the label row `upper` and the row `text` under it are one wrapped
/// label: `text`'s first word would spill past `column` given what `upper`
/// already fills.
fn continues_label(upper: &str, text: &str, column: usize) -> bool {
    let word = text
        .split_whitespace()
        .next()
        .map_or(0, |word| word.chars().count());
    upper.trim_end().chars().count() + 1 + word >= column
}

/// A question step's options among `rows` (its first option down to its
/// inner rule) and the focused option's preview; `None` while a note is
/// being typed (the footer, `footer`, offers `ctrl+g to edit`), when keys
/// go to the note. A step whose footer offers notes draws its preview column
/// right of the options: each row is cut at that column (the box's left
/// edge, else the `Notes:` row's) before the options are read, and the
/// preview is the box's text, empty when the focused option draws no box.
/// A step whose footer offers no notes has no preview.
pub(super) fn options_and_preview(
    rows: &[String],
    footer: &str,
    width: usize,
) -> Option<(QuestionOptions, Option<String>)> {
    if !footer.contains(NOTES_HINT) {
        return Some((question_options(rows, width, None), None));
    }
    if footer.contains(NOTES_EDITOR) {
        return None;
    }
    let found = preview_box(rows);
    let column = found
        .as_ref()
        .map(|found| found.left)
        .or_else(|| notes_column(rows));
    let options = match column {
        Some(column) => question_options(&cut_at_cell(rows, column), width, Some(column)),
        None => question_options(rows, width, None),
    };
    let preview = found.map_or_default(|found| preview_text(rows, &found));
    Some((options, Some(preview)))
}

/// Whether `rows`, a question step's options, draw a preview while `footer`
/// offers no notes, as a footer a narrow terminal has shortened does: a box
/// whose top edge is right of an option's text, or a `Notes:` row. Keys on
/// such a step may go to the note, so it is not one to answer.
pub(super) fn unannounced_preview(rows: &[String], footer: &str) -> bool {
    if footer.contains(NOTES_HINT) {
        return false;
    }
    let beside_text = |found: PreviewBox| {
        rows[found.top]
            .split(PREVIEW_TOP_LEFT)
            .next()
            .is_some_and(|before| !before.trim().is_empty())
    };
    preview_box(rows).is_some_and(beside_text) || notes_column(rows).is_some()
}

/// Where a previews step draws its focused option's box: the rows of its
/// top and bottom edges and the cell columns of its left and right edges.
struct PreviewBox {
    top: usize,
    bottom: usize,
    left: usize,
    right: usize,
}

/// The preview box among `rows`: the first row holding `┌` and `┐`, and
/// the first row under it drawing `└` in the `┌` cell column.
fn preview_box(rows: &[String]) -> Option<PreviewBox> {
    let top = rows.iter().position(|row| row.contains(PREVIEW_TOP_LEFT))?;
    let left = cell_of(&rows[top], PREVIEW_TOP_LEFT)?;
    let right = cell_of(&rows[top], PREVIEW_TOP_RIGHT)?;
    let bottom = (top + 1..rows.len()).find(|&index| {
        char_at_cell(&rows[index], left).is_some_and(|(_, c)| c == PREVIEW_BOTTOM_LEFT)
    })?;
    Some(PreviewBox {
        top,
        bottom,
        left,
        right,
    })
}

/// The cell column `row` first draws `target` in.
fn cell_of(row: &str, target: char) -> Option<usize> {
    let mut cell = 0;
    for c in row.chars() {
        if c == target {
            return Some(cell);
        }
        cell += cells(c);
    }
    None
}

/// The cell column of a previews step's `Notes:` row, which lines up with
/// the preview column when the focused option draws no box.
fn notes_column(rows: &[String]) -> Option<usize> {
    rows.iter()
        .find(|row| row.trim_start().starts_with(NOTES_ROW))
        .map(|row| indent_of(row))
}

/// `rows`, each cut left of cell column `column` (a row ending before it
/// whole), trailing spaces trimmed.
fn cut_at_cell(rows: &[String], column: usize) -> Vec<String> {
    let ends: Vec<usize> = rows
        .iter()
        .map(|row| char_at_cell(row, column).map_or(usize::MAX, |(index, _)| index))
        .collect();
    cut_rows(rows, &ends)
}

/// The text inside `found`: each row between its top and bottom edges, cut
/// between its left and right edges, one leading space taken off and
/// trailing spaces trimmed, joined with newlines.
fn preview_text(rows: &[String], found: &PreviewBox) -> String {
    let lines: Vec<String> = rows[found.top + 1..found.bottom]
        .iter()
        .map(|row| {
            let Some((start, _)) = char_at_cell(row, found.left) else {
                return String::new();
            };
            let end = char_at_cell(row, found.right).map_or(usize::MAX, |(index, _)| index);
            let inner: String = row.chars().take(end).skip(start + 1).collect();
            inner
                .strip_prefix(' ')
                .unwrap_or(&inner)
                .trim_end()
                .to_owned()
        })
        .collect();
    cap_body(lines.join("\n"))
}

/// `label` without a multi-select box, and whether the box is ticked;
/// `None` for a label with no box.
fn checkbox(label: &str) -> (Option<bool>, &str) {
    if let Some(rest) = label.strip_prefix(BOX_ON) {
        return (Some(true), rest.trim_start());
    }
    if let Some(rest) = label.strip_prefix(BOX_OFF) {
        return (Some(false), rest.trim_start());
    }
    (None, label)
}
