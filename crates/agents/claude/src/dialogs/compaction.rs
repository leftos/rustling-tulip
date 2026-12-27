//! Reads the spinner row Claude draws while it compacts the conversation.

use agent_api::{CompactionRow, KeyHolder};

use super::read_view;
use super::rows::{box_rules, rule_indices};
use super::side_panel::left_of_side_panel;
use super::view::mode_line;
use crate::rules::{TURN_GLYPHS, is_spinner_line};

/// What the spinner row says after its glyph while a compaction runs.
const WORDS: &str = "Compacting conversation";

/// How many rows over the box the spinner row is looked for in whatever else
/// stands there: a notice, a survey or a wrapped row can start in the first
/// column between the two.
const ROWS_ABOVE_BOX: usize = 8;

/// What the spinner row of the screen whose visible rows are `rows` says of
/// a running compaction. `None` when the frame does not say: where
/// [`super::read_work`] counts nothing (a dialog is up, the agents panel
/// holds the keys, no mode line shows), and in a subagent's view, whose
/// spinner is the subagent's. A frame with no prompt box at all has no
/// spinner. A right-hand side panel is cut off first.
///
/// Only a row whose glyph stands in the first column counts, so a reply that
/// quotes the row, which is drawn indented, does not.
pub(crate) fn read_compaction(rows: &[String]) -> Option<CompactionRow> {
    let left = left_of_side_panel(rows);
    let rows = left.as_deref().unwrap_or(rows);
    let view = read_view(rows);
    if view.dialog || view.key_holder == KeyHolder::Panel || view.agent_in_view.is_some() {
        return None;
    }
    if rule_indices(rows).is_empty() {
        return Some(CompactionRow::NoSpinner);
    }
    let (top, bottom) = box_rules(rows)?;
    mode_line(&rows[bottom + 1..])?;
    Some(spinner_over(&rows[..top]))
}

/// What the lowest spinner row of `above`, the rows over the box, says. Past
/// the nearest [`ROWS_ABOVE_BOX`] only the block of indented rows a spinner
/// heads (a task list, a wrapped tip) is walked over: the first row to start
/// in the first column is the spinner or there is none.
fn spinner_over(above: &[String]) -> CompactionRow {
    let (far, near) = above.split_at(above.len().saturating_sub(ROWS_ABOVE_BOX));
    near.iter()
        .rev()
        .find_map(|row| judged(row))
        .or_else(|| {
            far.iter()
                .rev()
                .find(|row| !row.is_empty() && !row.starts_with(char::is_whitespace))
                .and_then(|row| judged(row))
        })
        .unwrap_or(CompactionRow::NoSpinner)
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
    let count = details.split(['·', ')']).next()?.trim();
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
