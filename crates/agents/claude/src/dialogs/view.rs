//! Reads which view the screen shows, the work running under it and the agent
//! panel, and picks the next key towards another view.

use std::cmp::Ordering;

use agent_api::{Key, KeyHolder, ScreenWork, ViewGoal, ViewReading, ViewRefusal, ViewStep};
use protocol::ComposerState;

use super::composer::{is_agent_placeholder, is_try_placeholder, suggestion};
use super::rows::{box_rules, hint_ends_with, rule_indices};
use super::side_panel::{left_of_side_panel, panel_cut, without_side_panel};
use super::{CURSOR, RULE_CHAR, read};

/// [`read_view`] of `rows`, `dim` as in [`read_styled`]: a box holding only
/// the agent's dim suggestion shows no first line. A right-hand side panel
/// is cut off both.
pub(crate) fn read_view_styled(rows: &[String], dim: &[String]) -> ViewReading {
    let cut = without_side_panel(rows, dim);
    let (rows, dim) = panel_cut(rows, dim, cut.as_ref());
    let mut view = read_view(rows);
    if suggestion(rows, dim).is_some() {
        view.box_first_line = None;
    }
    view
}

/// The hint row the agents panel shows while it holds the keys; what
/// follows it varies.
const PANEL_HINT: &str = "↑/↓ to select";

/// The end of the mode line while the tasks pill holds the keys.
const TASKS_PILL_HINT: &str = "Enter to view tasks";

/// The end of the mode line while a prompt is stashed.
const STASHED: &str = "› stashed";

/// A panel row's dot: open, and filled on the row in view.
const DOT_OPEN: char = '◯';
const DOT_IN_VIEW: char = '●';

/// The gap that parts a panel row's label from its age and token figures
/// when the width leaves room for it.
const PANEL_GAP: &str = "   ";

/// One row of the agents panel.
struct PanelRow {
    label: String,
    cursor: bool,
    in_view: bool,
}

/// Which conversation the screen whose visible rows are `rows` shows, and
/// where its keys go: the rule over the box, the hint and mode line under
/// it, and the agents panel under those.
pub(crate) fn read_view(rows: &[String]) -> ViewReading {
    let rules = rule_indices(rows);
    let under: &[String] = rules.last().map_or(&[], |&last| &rows[last + 1..]);
    let mode_line = mode_line(under);
    let panel: Vec<PanelRow> = under.iter().filter_map(|row| panel_row(row)).collect();
    let dialog = matches!(
        read(rows).composer,
        ComposerState::Dialog | ComposerState::Overlay { .. }
    );
    let panel_in_view = panel.iter().position(|row| row.in_view);
    // A named session draws its name where an agent's description goes, so
    // the rule's text is an agent only with more to say so: the panel's
    // agent row in view, or with no panel, a dialog in the box's place or
    // the agent's placeholder in the box. Under a main-view dialog the rule
    // still carries the session's own name; the daemon drops a label equal
    // to the session's terminal title.
    let agent_shown = if panel.is_empty() {
        dialog || box_first_row(rows).is_some_and(is_agent_placeholder)
    } else {
        panel_in_view.is_some_and(|row| row > 0)
    };
    ViewReading {
        agent_in_view: agent_in_view(rows, &rules).filter(|_| agent_shown),
        key_holder: key_holder(under, mode_line),
        stashed: mode_line.is_some_and(|line| line.ends_with(STASHED)),
        box_first_line: if dialog { None } else { box_first_line(rows) },
        dialog,
        panel_cursor: panel.iter().position(|row| row.cursor),
        panel_in_view,
        panel: panel.into_iter().map(|row| row.label).collect(),
    }
}

/// The running work the screen whose visible rows are `rows` counts: the
/// agents panel's rows other than `main` that show a running subagent's
/// figures, and the shells the mode line counts. `None` while a dialog is
/// up, while the panel holds the keys (its hint replaces the mode line), or
/// when no mode line shows under the box. A frame with no prompt box at all
/// (the shell's prompt is back) counts none of either. A right-hand side panel
/// is cut off first.
pub(crate) fn read_work(rows: &[String]) -> Option<ScreenWork> {
    let left = left_of_side_panel(rows);
    let rows = left.as_deref().unwrap_or(rows);
    let view = read_view(rows);
    if view.dialog || view.key_holder == KeyHolder::Panel {
        return None;
    }
    let rules = rule_indices(rows);
    let Some(&last) = rules.last() else {
        return Some(ScreenWork {
            subagents: 0,
            shells: 0,
        });
    };
    let under = &rows[last + 1..];
    let mode_line = mode_line(under)?;
    let subagents = under
        .iter()
        .filter(|row| panel_row(row).is_some())
        .skip(1)
        .filter(|row| has_running_figures(row))
        .count();
    Some(ScreenWork {
        subagents: u32::try_from(subagents).unwrap_or(u32::MAX),
        shells: shell_count(mode_line),
    })
}

/// Whether a panel row ends in a running subagent's figures: its age's last
/// word (`5s`, the `16s` of `3m 16s`), then `· ↑ <n>` or `· ↓ <n>`, with
/// `tokens` after it when the width allows. The panel pads the type column
/// to its longest type, cuts the description with `…`, leaving as little as
/// one space before the age, and at narrow widths draws neither the
/// description nor `tokens`.
fn has_running_figures(row: &str) -> bool {
    let row = row.trim_end();
    let row = row.strip_suffix(" tokens").unwrap_or(row);
    let Some((before, tokens)) = row.rsplit_once(" · ") else {
        return false;
    };
    let count = tokens
        .strip_prefix("↑ ")
        .or_else(|| tokens.strip_prefix("↓ "));
    count.is_some_and(|count| !count.is_empty() && !count.contains(' '))
        && before
            .split_whitespace()
            .next_back()
            .is_some_and(is_duration_word)
}

/// Whether `word` is one word of an age as the panel writes one: digits
/// closed by `d`, `h`, `m` or `s`.
fn is_duration_word(word: &str) -> bool {
    word.strip_suffix(['d', 'h', 'm', 's'])
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The shells the mode line's `· N shell ·` or `· N shells ·` item counts;
/// in `1 shell, 1 monitor` only the shell part. Zero when no item counts
/// shells.
fn shell_count(mode_line: &str) -> u32 {
    mode_line
        .split(" · ")
        .find_map(|item| {
            let first = item.split(',').next()?.trim();
            let (count, noun) = first.split_once(' ')?;
            if matches!(noun, "shell" | "shells") {
                count.parse::<u32>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
}

/// The description on the rule over the box (`─ Sleeper A ─`): the later
/// of the last two rules that carries one, since a dialog in an agent's
/// view draws that rule last.
fn agent_in_view(rows: &[String], rules: &[usize]) -> Option<String> {
    let last_two = &rules[rules.len().saturating_sub(2)..];
    last_two.iter().rev().find_map(|&index| {
        let text = rows[index].trim().trim_matches(RULE_CHAR).trim();
        (!text.is_empty()).then(|| text.to_owned())
    })
}

/// The mode line: the last row of the block directly under the box, which
/// a status line may head.
pub(super) fn mode_line(under: &[String]) -> Option<&str> {
    under
        .iter()
        .map(|row| row.trim())
        .take_while(|row| !row.is_empty())
        .last()
}

/// Which part of the screen holds the keys: the panel while its hint
/// shows, the tasks pill while the mode line ends with its hint, else the
/// box.
fn key_holder(under: &[String], mode_line: Option<&str>) -> KeyHolder {
    if under
        .iter()
        .any(|row| row.trim_start().starts_with(PANEL_HINT))
    {
        KeyHolder::Panel
    } else if mode_line.is_some_and(|line| hint_ends_with(line, TASKS_PILL_HINT)) {
        KeyHolder::TasksPill
    } else {
        KeyHolder::Box
    }
}

/// `row` as an agents panel row (`❯ ● general-purpose  Sleeper A   30s · …`),
/// its label cut before the figures.
fn panel_row(row: &str) -> Option<PanelRow> {
    let text = row.trim_start();
    let (cursor, text) = match text.strip_prefix(CURSOR) {
        Some(rest) => (true, rest.trim_start()),
        None => (false, text),
    };
    let mut chars = text.chars();
    let in_view = match chars.next()? {
        DOT_IN_VIEW => true,
        DOT_OPEN => false,
        _ => return None,
    };
    let rest = chars.as_str();
    if !rest.starts_with(' ') {
        return None;
    }
    let label = rest.trim_start().split(PANEL_GAP).next()?.trim_end();
    (!label.is_empty()).then(|| PanelRow {
        label: label.to_owned(),
        cursor,
        in_view,
    })
}

/// The box's first line of text, its prompt taken off; `None` for an empty
/// box or one showing only a placeholder.
fn box_first_line(rows: &[String]) -> Option<String> {
    let text = box_first_row(rows)?;
    let placeholder = is_try_placeholder(text) || is_agent_placeholder(text);
    (!text.is_empty() && !placeholder).then(|| text.to_owned())
}

/// The box's first non-empty row, trimmed and its prompt taken off.
fn box_first_row(rows: &[String]) -> Option<&str> {
    let (top, bottom) = box_rules(rows)?;
    let first = rows[top + 1..bottom]
        .iter()
        .map(|row| row.trim())
        .find(|row| !row.is_empty())?;
    Some(first.strip_prefix(CURSOR).map_or(first, str::trim))
}

/// The one key that moves the screen read as `reading` towards `goal`.
/// Only Down, and Up or Enter where the panel or the tasks pill holds the
/// keys, ever come back: never Left, a digit, Tab, text or the stash.
pub(crate) fn next_view_key(goal: ViewGoal, reading: &ViewReading) -> ViewStep {
    if reading.dialog {
        return ViewStep::Refuse(ViewRefusal::DialogUp);
    }
    match goal {
        ViewGoal::Main => step_to_main(reading),
        ViewGoal::Agent { row } => step_to_agent(row, reading),
    }
}

/// The next key back to the main conversation with the box holding the
/// keys.
fn step_to_main(reading: &ViewReading) -> ViewStep {
    let agent = reading.agent_in_view.is_some();
    match reading.key_holder {
        KeyHolder::Box | KeyHolder::TasksPill if agent => ViewStep::Press(Key::Down),
        KeyHolder::Box => ViewStep::Done,
        KeyHolder::TasksPill => ViewStep::Press(Key::Up),
        KeyHolder::Panel if reading.panel_in_view == Some(0) => ViewStep::Press(Key::Up),
        KeyHolder::Panel => panel_step(reading.panel_cursor, 0),
    }
}

/// The next key to the agent on panel row `row` with the box holding the
/// keys.
fn step_to_agent(row: usize, reading: &ViewReading) -> ViewStep {
    if !reading.panel.is_empty() && reading.panel.len() <= row {
        return ViewStep::Refuse(ViewRefusal::RowMissing);
    }
    let row_in_view = reading.panel_in_view == Some(row);
    match reading.key_holder {
        KeyHolder::Box if row_in_view && reading.agent_in_view.is_some() => ViewStep::Done,
        KeyHolder::TasksPill | KeyHolder::Panel if row_in_view => ViewStep::Press(Key::Up),
        KeyHolder::Box | KeyHolder::TasksPill => ViewStep::Press(Key::Down),
        KeyHolder::Panel => panel_step(reading.panel_cursor, row),
    }
}

/// The key that moves the panel's cursor at `cursor` to row `row`, or
/// opens that row once the cursor is on it.
fn panel_step(cursor: Option<usize>, row: usize) -> ViewStep {
    let Some(cursor) = cursor else {
        return ViewStep::Refuse(ViewRefusal::NoPanel);
    };
    ViewStep::Press(match cursor.cmp(&row) {
        Ordering::Equal => Key::Enter,
        Ordering::Less => Key::Down,
        Ordering::Greater => Key::Up,
    })
}

#[cfg(test)]
mod tests {
    use super::has_running_figures;

    #[test]
    fn has_running_figures_reads_a_row_at_any_width() {
        let counted = [
            "  ◯ implementer  Polling theme… 20m 24s · ↓ 264.6k tokens",
            "  ◯ implementer  Waiting on Wa…  5m 35s · ↓ 190.4k tokens",
            "  ◯ general-purpose 2m 7s · ↓ 66.5k",
            "  ◯ general-purpose  Long wait   1d 1h 0m · ↓ 1.2k tokens",
            "❯ ◯ general-purpose  Long wait   1m 24s · ↑ 50 tokens",
            "  ◯ implementer       24s · ↓ 5.1k",
        ];
        for row in counted {
            assert!(has_running_figures(row), "should be counted: {row:?}");
        }
        let others = [
            "  ● main",
            "  ◯ main",
            "  ◯ general-purpose  waiting on 2 monitors · ↓ to manage · since 3:21 PM",
            "  ◯ general-purpose  Long wait · ↓ 1.2k tokens",
        ];
        for row in others {
            assert!(!has_running_figures(row), "should not be counted: {row:?}");
        }
    }
}
