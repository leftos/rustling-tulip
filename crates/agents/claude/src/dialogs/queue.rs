//! Reads the queue of messages waiting for Claude, drawn over the spinner.
//!
//! Each waiting message is a run of rows with a background of their own from
//! the first cell, one blank row between two of them; a delivered prompt is
//! drawn the same way.

use agent_api::{QueueReading, QueuedItem};
use protocol::ComposerState;

use super::rows::box_rules;
use super::side_panel::{panel_cut, without_side_panel};
use super::{BASH_MODE, CURSOR, read_styled, read_view};

/// The start of the row Claude Code 2.1.358 draws under the last waiting
/// message; earlier versions draw none.
const HINT: &str = "  ⎿  Queued · ";

/// What the empty box reads while messages wait.
const PLACEHOLDER: &str = "Press up to edit queued messages";

/// The mark a cut message's last row opens with (`… +14 lines`).
const CUT: &str = "… +";

/// The mark a command waiting for the shell opens with.
const BANG: &str = "! ";

/// The queue the screen whose visible rows are `rows` shows. `dim` is `rows`
/// with every character not drawn dim replaced by a space, and `filled` says
/// of each row whether its first cell has a background of its own. `None`
/// when the frame cannot say: no input box, a dialog or an overlay, a
/// subagent's view, or a box holding a draft or in bash mode with no hint row
/// over it. A right-hand side panel is cut off first.
pub(crate) fn read_queue(rows: &[String], dim: &[String], filled: &[bool]) -> Option<QueueReading> {
    let cut = without_side_panel(rows, dim);
    let (rows, dim) = panel_cut(rows, dim, cut.as_ref());
    let view = read_view(rows);
    if view.dialog || view.agent_in_view.is_some() {
        return None;
    }
    let (top, bottom) = box_rules(rows)?;
    let above = &rows[..top];
    let body = &rows[top + 1..bottom];
    let hint = hint_row(above, filled);
    if hint.is_none() && !holds_placeholder(body) {
        let empty = !in_bash_mode(body) && shows_no_draft(rows, dim);
        return empty.then(QueueReading::default);
    }
    let end = hint.or_else(|| {
        above
            .iter()
            .rposition(|row| crate::rules::is_spinner_line(row))
    })?;
    let (items, partial) = items_above(above, filled, end);
    let mut reading = QueueReading {
        shown: true,
        partial,
        ..QueueReading::default()
    };
    for item in items {
        let text = without_cursor(&item);
        reading.items.push(if text.starts_with('/') {
            QueuedItem::Command(text.to_owned())
        } else if let Some(command) = item.strip_prefix(BANG) {
            QueuedItem::Bang(command.trim().to_owned())
        } else {
            QueuedItem::Message(text.to_owned())
        });
    }
    Some(reading)
}

/// The texts of the user's messages drawn over the spinner row, top to
/// bottom, `above` the rows over that row: the ones delivered with nothing
/// drawn under them yet, then the ones waiting.
pub(super) fn user_rows_over(above: &[String], filled: &[bool]) -> Vec<String> {
    let end = hint_row(above, filled).unwrap_or(above.len());
    let (items, _) = items_above(above, filled, end);
    items
        .iter()
        .map(|item| without_cursor(item).to_owned())
        .collect()
}

/// `item` without the cursor a look may draw before it.
fn without_cursor(item: &str) -> &str {
    item.strip_prefix(CURSOR).map_or(item, str::trim_start)
}

/// Whether the box is read and holds no draft: empty, or showing Claude's
/// own placeholder or suggestion.
fn shows_no_draft(rows: &[String], dim: &[String]) -> bool {
    matches!(
        read_styled(rows, dim).composer,
        ComposerState::Ready | ComposerState::Suggestion { .. } | ComposerState::Working
    )
}

/// Whether the box whose rows are `body` is in bash mode, where it holds no
/// placeholder whatever waits.
fn in_bash_mode(body: &[String]) -> bool {
    body.iter()
        .map(|row| row.trim())
        .find(|row| !row.is_empty())
        .is_some_and(|first| first.starts_with(BASH_MODE))
}

/// Whether the rows of the box, `body`, hold only the queue's placeholder.
fn holds_placeholder(body: &[String]) -> bool {
    let mut drawn = body
        .iter()
        .map(|row| row.trim())
        .filter(|row| !row.is_empty());
    let first = drawn.next().and_then(|row| row.strip_prefix(CURSOR));
    first.is_some_and(|text| text.trim() == PLACEHOLDER) && drawn.next().is_none()
}

/// The index of the hint row: the last one directly under a waiting message,
/// so a reply that quotes a queue has none. On row 0 the message is above the
/// screen.
fn hint_row(rows: &[String], filled: &[bool]) -> Option<usize> {
    (0..rows.len()).rev().find(|&index| {
        rows[index].starts_with(HINT)
            && !is_filled(filled, index)
            && index
                .checked_sub(1)
                .is_none_or(|above| is_filled(filled, above) || is_cut_row(rows, filled, above))
    })
}

fn is_filled(filled: &[bool], index: usize) -> bool {
    filled.get(index).copied().unwrap_or(false)
}

/// Whether row `index` is the row that ends a cut message, which has no
/// background and stands directly under the message's last row shown, or on
/// row 0 with the message above the screen.
fn is_cut_row(rows: &[String], filled: &[bool], index: usize) -> bool {
    !is_filled(filled, index)
        && index
            .checked_sub(1)
            .is_none_or(|above| is_filled(filled, above))
        && rows[index].trim().starts_with(CUT)
}

/// The text of each message drawn over row `end`, top to bottom: the runs of
/// filled rows, walked up over blank rows to the first row that is neither.
/// A message's rows join with one space, and a cut one ends in `…`. Beside
/// them, whether the walk reached row 0, so the queue may go on above the
/// screen; the message on row 0, whose top may be cut off, is then left out.
fn items_above(rows: &[String], filled: &[bool], end: usize) -> (Vec<String>, bool) {
    let mut items = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let mut partial = true;
    for index in (0..end).rev() {
        let row = rows[index].trim();
        if is_filled(filled, index) {
            run.push(row);
        } else if is_cut_row(rows, filled, index) {
            items.extend(joined(&mut run));
            run.push("…");
        } else if row.is_empty() {
            items.extend(joined(&mut run));
        } else {
            partial = false;
            break;
        }
    }
    if !partial {
        items.extend(joined(&mut run));
    }
    items.reverse();
    (items, partial)
}

/// The rows of `run`, bottom to top, as one text, leaving `run` empty;
/// `None` when none holds text.
fn joined(run: &mut Vec<&str>) -> Option<String> {
    let rows: Vec<&str> = run.drain(..).rev().filter(|row| !row.is_empty()).collect();
    (!rows.is_empty()).then(|| rows.join(" "))
}
