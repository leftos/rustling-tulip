//! Reads the spinner row Claude draws while it compacts the conversation.

use agent_api::{CompactionRow, KeyHolder};

use super::queue::user_rows_over;
use super::read_view;
use super::rows::{box_rules, rule_indices};
use super::side_panel::left_of_side_panel;
use super::view::mode_line;
use crate::rules::{TURN_GLYPHS, is_spinner_line};

/// What the spinner row says after its glyph while a compaction runs.
const WORDS: &str = "Compacting conversation";

/// The command that compacts the conversation.
const COMMAND: &str = "/compact";

/// How many rows over the box the spinner row is looked for in whatever else
/// stands there: a notice, a survey or a wrapped row can start in the first
/// column between the two.
const ROWS_ABOVE_BOX: usize = 8;

/// What the spinner row of the screen whose visible rows are `rows` says of
/// a running compaction; a failed request waiting to be sent again is another
/// spinner. `None` when the frame does not say: where
/// [`super::read_work`] counts nothing (a dialog is up, the agents panel
/// holds the keys, no mode line shows), and in a subagent's view, whose
/// spinner is the subagent's. A frame with no prompt box at all has no
/// spinner. A right-hand side panel is cut off first.
///
/// Only a row whose glyph stands in the first column counts, so a reply that
/// quotes the row, which is drawn indented, does not.
pub(crate) fn read_compaction(rows: &[String]) -> Option<CompactionRow> {
    Some(match spinner_row(rows)? {
        SpinnerRow::Shown(spinner) => spinner.says,
        SpinnerRow::Absent => CompactionRow::NoSpinner,
    })
}

/// What a frame shows of the spinner row.
pub(super) enum SpinnerRow {
    Shown(Spinner),
    /// The frame says, and no such row shows.
    Absent,
}

/// The spinner row of a screen, and what stands under it.
pub(super) struct Spinner {
    /// What the row says of a compaction.
    pub(super) says: CompactionRow,
    /// The rows from the spinner row down to the prompt box.
    pub(super) rows: Vec<String>,
}

/// The spinner row of the screen whose visible rows are `rows`, as
/// [`read_compaction`] finds it; `None` when the frame does not say.
pub(super) fn spinner_row(rows: &[String]) -> Option<SpinnerRow> {
    let left = left_of_side_panel(rows);
    let rows = left.as_deref().unwrap_or(rows);
    let view = read_view(rows);
    if view.dialog || view.key_holder == KeyHolder::Panel || view.agent_in_view.is_some() {
        return None;
    }
    if rule_indices(rows).is_empty() {
        return Some(SpinnerRow::Absent);
    }
    let (top, bottom) = box_rules(rows)?;
    mode_line(&rows[bottom + 1..])?;
    let above = &rows[..top];
    Some(
        spinner_over(above).map_or(SpinnerRow::Absent, |(at, says)| {
            SpinnerRow::Shown(Spinner {
                says,
                rows: above[at..].to_vec(),
            })
        }),
    )
}

/// Whether `text` is the command that compacts the conversation, alone or
/// with instructions after it.
pub(crate) fn is_compaction_command(text: &str) -> bool {
    text.trim_start()
        .strip_prefix(COMMAND)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// The `/compact` whose compaction the screen whose visible rows are `rows`
/// shows running; `filled` says of each row whether its first cell has a
/// background of its own. `None` while the spinner row does not say that one
/// runs, and for an automatic one.
///
/// Blank rows and the messages queued meanwhile stand between the command and
/// the spinner, so it is the topmost `/compact` of the user's rows over it.
/// One still waiting in the queue while an automatic compaction runs is drawn
/// the same way, and reads as the one running.
pub(crate) fn read_compaction_command(rows: &[String], filled: &[bool]) -> Option<String> {
    let Some(CompactionRow::Running { .. }) = read_compaction(rows) else {
        return None;
    };
    let left = left_of_side_panel(rows);
    let rows = left.as_deref().unwrap_or(rows);
    let (top, _) = box_rules(rows)?;
    let above = &rows[..top];
    let spinner = above
        .iter()
        .rposition(|row| matches!(judged(row), Some(CompactionRow::Running { .. })))?;
    user_rows_over(&above[..spinner], filled)
        .into_iter()
        .find(|text| is_compaction_command(text))
}

/// Where the lowest spinner row of `above`, the rows over the box, is and what
/// it says. Past the nearest [`ROWS_ABOVE_BOX`] only the block of indented rows
/// a spinner heads (a task list, a wrapped tip) is walked over: the first row to
/// start in the first column is the spinner or there is none.
fn spinner_over(above: &[String]) -> Option<(usize, CompactionRow)> {
    let near = above.len().saturating_sub(ROWS_ABOVE_BOX);
    let says = |at: usize| {
        judged(&above[at])
            .or_else(|| says_retrying(&above[at..]).then_some(CompactionRow::OtherSpinner))
            .map(|row| (at, row))
    };
    (near..above.len()).rev().find_map(says).or_else(|| {
        (0..near)
            .rev()
            .find(|&at| !above[at].is_empty() && !above[at].starts_with(char::is_whitespace))
            .and_then(says)
    })
}

/// Whether the first of `rows` is the row Claude draws in the spinner's place
/// while it waits to send a failed request again, the indented rows a narrow
/// pane wraps it onto included: `✻ Connection refused · retrying in 2s ·
/// attempt 1/2`, or `retrying…` once the wait is over. The work it belongs to
/// goes on.
fn says_retrying(rows: &[String]) -> bool {
    let Some((first, below)) = rows.split_first() else {
        return false;
    };
    if !first.starts_with(|c| TURN_GLYPHS.contains(c)) {
        return false;
    }
    let wrapped = below
        .iter()
        .take_while(|row| row.starts_with(char::is_whitespace) && !row.trim().is_empty());
    let row = std::iter::once(first)
        .chain(wrapped)
        .map(|row| row.trim())
        .collect::<Vec<_>>()
        .join(" ");
    let Some((before, after)) = row.split_once(" · attempt ") else {
        return false;
    };
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let counted = after
        .split_whitespace()
        .next()
        .and_then(|count| count.split_once('/'))
        .is_some_and(|(attempt, of)| is_number(attempt) && is_number(of));
    counted
        && before
            .rsplit_once(" · ")
            .is_some_and(|(_, wait)| wait.starts_with("retrying in ") || wait == "retrying…")
}

/// What `row` says when it is a spinner row with its glyph in the first
/// column. The compaction's words are looked for first: cut short of its
/// count by a narrow pane, their row no longer has a spinner's form.
fn judged(row: &str) -> Option<CompactionRow> {
    let rest = row.strip_prefix(|c| TURN_GLYPHS.contains(c))?;
    if let Some(details) = rest
        .strip_prefix(' ')
        .and_then(|text| text.strip_prefix(WORDS))
    {
        return Some(CompactionRow::Running {
            seconds: seconds(details),
        });
    }
    is_spinner_line(row).then_some(CompactionRow::OtherSpinner)
}

/// The seconds counted in the parenthesis of `rest`, the spinner row after
/// its words: `(2s · ↓ 170 tokens)`, `(1m 3s)`, `(1h 2m 3s)`. None when it
/// holds no such count.
fn seconds(rest: &str) -> Option<u64> {
    let (_, details) = rest.split_once('(')?;
    duration_seconds(details.split(['·', ')']).next()?.trim())
}

/// The seconds of `count`, a duration as the spinner row counts one: words
/// of digits and a unit `d`, `h`, `m` or `s`. None for any other text.
pub(super) fn duration_seconds(count: &str) -> Option<u64> {
    if count.is_empty() {
        return None;
    }
    count.split_whitespace().try_fold(0_u64, |total, word| {
        let unit = word.chars().next_back()?;
        let scale = match unit {
            'd' => 86_400,
            'h' => 3_600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        let number: u64 = word.strip_suffix(unit)?.parse().ok()?;
        total.checked_add(number.checked_mul(scale)?)
    })
}
