//! Reads what Claude's spinner row says it is doing.

use agent_api::{ActivityRow, CompactionRow};

use super::compaction::{SpinnerRow, duration_seconds, spinner_row};

/// How many rows under the spinner row a narrow pane's wrap of it is looked
/// for in.
const WRAPPED_ROWS: usize = 3;

/// What the spinner row of the screen whose visible rows are `rows` says
/// Claude is doing; `None` where [`super::read_compaction`] does not say
/// either. The row of a running compaction says no such thing.
pub(crate) fn read_activity(rows: &[String]) -> Option<ActivityRow> {
    let SpinnerRow::Shown(spinner) = spinner_row(rows)? else {
        return Some(ActivityRow::NoSpinner);
    };
    if matches!(spinner.says, CompactionRow::Running { .. }) {
        return Some(ActivityRow::Unsaid);
    }
    Some(description(&spinner.rows).map_or(ActivityRow::Unsaid, ActivityRow::Doing))
}

/// The description on the first of `rows`, the spinner row, or on it and the
/// rows a narrow pane wraps it onto; none when the row gives none, or only
/// the count of the hooks running.
fn description(rows: &[String]) -> Option<String> {
    let (first, below) = rows.split_first()?;
    let mut wrapped = below
        .iter()
        .map(|row| row.trim())
        .take_while(|row| !row.is_empty() && !row.starts_with('⎿'))
        .take(WRAPPED_ROWS);
    let mut row = first.trim_end().to_owned();
    let words = loop {
        if let Some(words) = before_duration(&row) {
            break words;
        }
        row.push(' ');
        row.push_str(wrapped.next()?);
    };
    let hooks = words.starts_with("running ") && words.contains(" hooks…");
    (!words.is_empty() && !hooks).then_some(words)
}

/// What stands before the duration in the parenthesis after `row`'s first
/// `…`, its pieces joined as drawn; none while no duration shows.
fn before_duration(row: &str) -> Option<String> {
    let (_, after) = row.split_once('…')?;
    let (_, details) = after.split_once('(')?;
    let pieces: Vec<&str> = details.split(" · ").map(str::trim).collect();
    let duration = pieces.iter().position(|piece| is_duration(piece))?;
    Some(pieces[..duration].join(" · "))
}

/// Whether `piece` is a duration, the parenthesis closing after it or not.
fn is_duration(piece: &str) -> bool {
    duration_seconds(piece.trim_end_matches(')')).is_some()
}
