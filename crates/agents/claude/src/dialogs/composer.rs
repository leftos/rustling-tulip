//! Reads the input box: its state, its suggestion and its draft, and the
//! recipe that clears a draft.

use agent_api::{AnswerRecipe, AnswerRefusal, DraftReading, Key, RecipeStep, ScreenExpect};
use protocol::ComposerState;

use super::rows::{box_rules, wraps};
use super::side_panel::{panel_cut, without_side_panel};
use super::{BASH_MODE, CURSOR};

/// How many non-empty rows above the input box are searched for a spinner.
const SPINNER_ROWS: usize = 24;

/// The draft the input box between the last two rules holds, as the user
/// typed it: `None` for a box holding no text, the agent's placeholder or
/// suggestion, bash mode, or a first row with no cursor on it. `dim` is
/// `rows` with every character not drawn dim replaced by a space, as
/// [`suggestion`] takes it.
///
/// The box's first row loses its prompt and the one space after it, and
/// every later row the box's two-column indent; trailing spaces go from all
/// of them. A row takes the next one with it when the box wrapped it at its
/// inner width (Ink wraps at a word boundary, and a row's wrap flag does not
/// tell that from a newline the user typed); otherwise the two are separate
/// lines, and a blank row is a new empty one. A right-hand side panel is cut
/// off `rows` and `dim` first.
pub(crate) fn read_draft(rows: &[String], dim: &[String]) -> Option<DraftReading> {
    let cut = without_side_panel(rows, dim);
    let (rows, dim) = panel_cut(rows, dim, cut.as_ref());
    let (top, bottom) = box_rules(rows)?;
    if suggestion(rows, dim).is_some() {
        return None;
    }
    let boxed = &rows[top + 1..bottom];
    let first = boxed.iter().position(|row| !row.trim().is_empty())?;
    let last = boxed.iter().rposition(|row| !row.trim().is_empty())?;
    let head = draft_first_text(&boxed[first])?;
    if first == last && head.trim().is_empty() {
        return None;
    }
    if is_try_placeholder(head.trim()) || is_agent_placeholder(head.trim()) {
        return None;
    }
    let mut text_rows = Vec::with_capacity(last - first + 1);
    text_rows.push(head.trim_end().to_owned());
    text_rows.extend(
        boxed[first + 1..=last]
            .iter()
            .map(|row| box_row_text(row).to_owned()),
    );
    // The box wraps at its inner width: the rule's width less the prompt's
    // `❯ ` and the box's two columns of right padding.
    let inner = rows[top].chars().count().saturating_sub(4);
    let text = join_draft(&text_rows, inner);
    let height = bottom - top - 1;
    // The box's height is capped by the screen and by the box's own tallest
    // draw; the lower of the two only refuses a clear the box might still
    // hold more of.
    let screen = rows.len();
    let cap = (screen * 3 / 8).min((screen / 2).saturating_sub(5).max(3));
    Some(DraftReading {
        pasted: holds_paste_placeholder(&text.replace('\n', " ")),
        whole: height < cap,
        text,
        rows: height,
    })
}

/// The keys that clear the box holding `draft`: a step per line clear, each
/// one press of its own, since a burst of them is dropped whole. ctrl+u
/// deletes to the start of its line and at a line's start the newline before
/// it, so N lines take 2N-1 presses; the recipe sends 2·rows+2, and a press
/// on the empty box does nothing. No key moves the keys out of the box, so
/// the presses all reach it. A paste or image token is ordinary text on its
/// row and goes with its line. A draft the box shows only the end of is
/// refused.
///
/// # Errors
///
/// [`AnswerRefusal::NotThisDialog`] for a draft whose text the box does not
/// show whole: its keys would clear less than the draft.
pub(crate) fn clear_draft_recipe(draft: &DraftReading) -> Result<AnswerRecipe, AnswerRefusal> {
    if !draft.whole {
        return Err(AnswerRefusal::NotThisDialog);
    }
    Ok(AnswerRecipe {
        steps: (0..2 * draft.rows + 2)
            .map(|_| RecipeStep {
                keys: vec![Key::ClearLine],
                expect: ScreenExpect::Any,
            })
            .collect(),
    })
}

/// The text of the box's first row: the prompt and the one space after it
/// taken off; `None` for a row holding no prompt, bash mode's `!` among them.
fn draft_first_text(row: &str) -> Option<&str> {
    let rest = row.trim_start().strip_prefix(CURSOR)?;
    Some(match rest.chars().next() {
        Some(space) if space.is_whitespace() => &rest[space.len_utf8()..],
        _ => rest,
    })
}

/// A box row after the first as its draft reads it: up to two leading spaces
/// (the box's indent) and its trailing spaces taken off.
fn box_row_text(row: &str) -> &str {
    let trimmed = row.trim_end();
    let unindented = trimmed.strip_prefix(' ').unwrap_or(trimmed);
    unindented.strip_prefix(' ').unwrap_or(unindented)
}

/// The box's body rows joined into the draft's text: a row the box wrapped
/// runs on into the next with one space, and any other pair is two lines.
fn join_draft(text_rows: &[String], inner: usize) -> String {
    let mut text = String::new();
    for (index, row) in text_rows.iter().enumerate() {
        if let Some(previous) = index.checked_sub(1).map(|previous| &text_rows[previous]) {
            text.push(if wraps(previous, row, inner) {
                ' '
            } else {
                '\n'
            });
        }
        text.push_str(row);
    }
    text
}

/// Whether `text` holds a paste's or an image's placeholder — `[Pasted text
/// #1 +40 lines]`, `[Image #1]` — so it is not the whole draft.
fn holds_paste_placeholder(text: &str) -> bool {
    const LEADS: [&str; 2] = ["[Pasted text #", "[Image #"];
    LEADS.iter().any(|lead| {
        text.match_indices(lead).any(|(start, _)| {
            text[start + lead.len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        })
    })
}

/// The agent's suggested next prompt in the box between the last two rules,
/// with the index of the rule over the box: the box's one row of text after
/// the prompt, at least two characters, no placeholder, and every character
/// after the first dim in `dim` (`rows` with every character not drawn dim
/// replaced by a space). The first may be dim or not: the agent's own cursor
/// draws that cell.
pub(super) fn suggestion(rows: &[String], dim: &[String]) -> Option<(usize, String)> {
    let (top, bottom) = box_rules(rows)?;
    let mut body = (top + 1..bottom).filter(|&index| !rows[index].trim().is_empty());
    let index = body.next()?;
    if body.next().is_some() {
        return None;
    }
    let row = &rows[index];
    let rest = row.trim_start().strip_prefix(CURSOR)?;
    let text = rest.trim();
    if text.chars().count() < 2 || is_try_placeholder(text) || is_agent_placeholder(text) {
        return None;
    }
    // From the text's second character on; the first is the cursor's cell.
    let lead = rest.chars().take_while(|c| c.is_whitespace()).count() + 1;
    let skip = row.chars().count() - rest.chars().count() + lead;
    let mut lit = dim.get(index).map_or("", String::as_str).chars().skip(skip);
    let all_dim = rest.chars().skip(lead).all(|c| {
        let shown = lit.next();
        c.is_whitespace() || shown == Some(c)
    });
    all_dim.then(|| (top, text.to_owned()))
}

/// The input box's state: the rows between the last two rules. Text after
/// the prompt (other than a whole-line `Try "…"` placeholder or an agent's
/// `Message @…` one), or more than one row, is a draft; an empty box is working while a spinner shows above
/// it.
pub(super) fn composer(rows: &[String]) -> ComposerState {
    let Some((top, bottom)) = box_rules(rows) else {
        return ComposerState::Unknown;
    };
    let body: Vec<&str> = rows[top + 1..bottom]
        .iter()
        .map(|row| row.trim())
        .filter(|row| !row.is_empty())
        .collect();
    let Some(first) = body.first() else {
        return ComposerState::Unknown;
    };
    let typed = if let Some(rest) = first.strip_prefix(CURSOR) {
        let rest = rest.trim();
        !rest.is_empty() && !is_try_placeholder(rest) && !is_agent_placeholder(rest)
    } else if let Some(rest) = first.strip_prefix(BASH_MODE) {
        !rest.trim().is_empty()
    } else {
        return ComposerState::Unknown;
    };
    if typed || body.len() > 1 {
        ComposerState::Draft
    } else if spinner_above(&rows[..top]) {
        ComposerState::Working
    } else {
        ComposerState::Ready
    }
}

/// Whether `text`, a box's trimmed first line after the prompt, is the
/// empty box's `Try "…"` placeholder: only the whole line counts, so a draft
/// that starts the same way is text.
pub(super) fn is_try_placeholder(text: &str) -> bool {
    const OPEN: &str = "Try \"";
    text.len() > OPEN.len() && text.starts_with(OPEN) && text.ends_with('"')
}

/// Whether a turn's spinner shows among the last non-empty rows of `rows`.
pub(super) fn spinner_above(rows: &[String]) -> bool {
    rows.iter()
        .rev()
        .filter(|row| !row.trim().is_empty())
        .take(SPINNER_ROWS)
        .any(|row| crate::rules::is_spinner_line(row))
}

/// The start of the placeholder an agent's empty box shows
/// (`Message @general-purpose…`).
const AGENT_PLACEHOLDER: &str = "Message @";

/// Whether `text`, a box's trimmed first line after the prompt, is the
/// placeholder an agent's empty box shows (`Message @general-purpose…`).
pub(super) fn is_agent_placeholder(text: &str) -> bool {
    text.starts_with(AGENT_PLACEHOLDER) && text.ends_with('…')
}
