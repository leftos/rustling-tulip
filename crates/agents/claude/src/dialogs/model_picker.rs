//! Reads the `/model` picker and its effort row.

use protocol::{ChatOption, ChatPrompt, ChatPromptKind};

use super::CURSOR;
use super::rows::{after_last_rule, numbered, prompt};

/// The title row of the `/model` picker, which is also its subject.
const PICKER_TITLE: &str = "Select model";

/// How many rows under the picker's title its first model row may sit.
const PICKER_GAP: usize = 6;

/// The label of the picker's row that opens the longer model list.
pub(super) const MORE_MODELS: &str = "More models";

/// The mark before the More models row.
const MORE_MARK: char = '▸';

/// The marks a scrolled picker draws before a row's number.
const SCROLL_MARKS: [char; 2] = ['↑', '↓'];

/// The mark after the name of the model in use.
const CURRENT_TICK: char = '✔';

/// The start of the description of the model in use.
const CURRENT: &str = "Current";

/// The `/model` picker: the `Select model` title, then its numbered model
/// rows and the `▸ More models` row. Each row's name is its label and its
/// second column its description, a description the pane wraps onto a row of
/// its own read whole. The effort row's label is the prompt's `adjust`, which
/// with the footer stays out of its identity, so moving the cursor or the
/// effort keeps the prompt.
pub(super) fn parse_model_picker(rows: &[String]) -> Option<ChatPrompt> {
    let floor = after_last_rule(rows).max(dialog_edge(rows));
    let title = floor
        + rows
            .get(floor..)?
            .iter()
            .rposition(|row| row.trim() == PICKER_TITLE)?;
    let first = (title + 1..rows.len().min(title + 1 + PICKER_GAP))
        .find(|&index| listed_row(&rows[index]).is_some())?;
    let listed = rows[first..]
        .iter()
        .take_while(|row| !row.trim().is_empty())
        .count();
    let mut options: Vec<ChatOption> = Vec::new();
    let mut description_column: Option<usize> = None;
    for row in &rows[first..first + listed] {
        if let Some(listed) = listed_row(row) {
            description_column = listed.description_column;
            options.push(listed.option);
        } else if let Some(selected) = more_models_row(row) {
            let number = options.last().map_or(1, |last| last.number + 1);
            description_column = None;
            options.push(ChatOption {
                number,
                label: MORE_MODELS.to_owned(),
                description: None,
                selected,
            });
        } else if let (Some(column), Some(option)) = (description_column, options.last_mut()) {
            append_wrapped_description(row, column, option);
        }
    }
    Some(ChatPrompt {
        adjust: effort_label(&rows[first + listed..]),
        preview: None,
        ..prompt(
            ChatPromptKind::ModelPicker,
            PICKER_TITLE.to_owned(),
            String::new(),
            options,
        )
    })
}

/// The marks the picker's effort row starts with, one per level.
const EFFORT_MARKS: [char; 5] = ['○', '◐', '●', '◉', '◈'];

/// The hint that ends the picker's effort row.
const ADJUST_HINT: &str = "←/→ to adjust";

/// The label of the first effort row (`● High effort ←/→ to adjust`) in
/// `rows`, its mark and hint taken off: `High effort`; none without one.
fn effort_label(rows: &[String]) -> Option<String> {
    rows.iter().find_map(|row| {
        let text = row.trim().strip_suffix(ADJUST_HINT)?;
        let label = text.trim_start_matches(EFFORT_MARKS).trim();
        (!label.is_empty()).then(|| label.to_owned())
    })
}

/// The mark a full-screen dialog's top edge is drawn with.
const DIALOG_EDGE: char = '▔';

/// One past the last row drawn as a dialog's `▔` top edge; 0 when none is.
fn dialog_edge(rows: &[String]) -> usize {
    rows.iter()
        .rposition(|row| row.trim_start().starts_with(DIALOG_EDGE))
        .map_or(0, |index| index + 1)
}

/// A numbered picker row: its option, and the column its description's first
/// line starts at, in characters, when the row draws one.
struct Listed {
    option: ChatOption,
    description_column: Option<usize>,
}

/// `row` as a numbered picker row: the model's name (its tick taken off),
/// its second column marked `Current` on the ticked row, and where that
/// column starts.
fn listed_row(row: &str) -> Option<Listed> {
    let text = row.trim_start();
    let (selected, text) = match text.strip_prefix(CURSOR) {
        Some(rest) => (true, rest.trim_start()),
        None => (false, text),
    };
    let text = text.trim_start_matches(SCROLL_MARKS).trim_start();
    let option = numbered(text)?;
    let (name, column) = option.label.split_once("  ").unwrap_or((option.label, ""));
    let column_text = column.trim();
    let description_column = if column_text.is_empty() {
        None
    } else {
        let trimmed = row.trim_end();
        let start = trimmed.len() - column.trim_start().len();
        Some(trimmed[..start].chars().count())
    };
    let name = name.trim();
    let (label, current) = match name.strip_suffix(CURRENT_TICK) {
        Some(rest) => (rest.trim_end(), true),
        None => (name, false),
    };
    let description = match (current, column_text.is_empty()) {
        (true, true) => Some(CURRENT.to_owned()),
        (true, false) => Some(format!("{CURRENT} · {column_text}")),
        (false, true) => None,
        (false, false) => Some(column_text.to_owned()),
    };
    Some(Listed {
        option: ChatOption {
            number: option.number,
            label: label.to_owned(),
            description,
            selected,
        },
        description_column,
    })
}

/// Appends `row` to `option`'s description with one space when its text
/// starts at or right of `column`, where the description's first line
/// starts: the picker wraps one long description onto rows of its own. Any
/// other row leaves the option alone.
fn append_wrapped_description(row: &str, column: usize, option: &mut ChatOption) {
    let indent = row.chars().count() - row.trim_start().chars().count();
    if indent < column {
        return;
    }
    let Some(description) = option.description.as_mut() else {
        return;
    };
    description.push(' ');
    description.push_str(row.trim());
}

/// Whether `row` is the picker's `▸ More models` row, and whether the
/// cursor is on it; `None` for any other row.
fn more_models_row(row: &str) -> Option<bool> {
    let text = row.trim_start();
    let (selected, text) = match text.strip_prefix(CURSOR) {
        Some(rest) => (true, rest.trim_start()),
        None => (false, text),
    };
    (text.strip_prefix(MORE_MARK)?.trim() == MORE_MODELS).then_some(selected)
}
