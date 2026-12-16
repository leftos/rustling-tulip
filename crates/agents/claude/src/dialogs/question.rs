//! Reads question cards: the tab bar, the footers that mark one, the question
//! text and the cards whose bar is off the screen.

use protocol::{ChatPrompt, ChatPromptKind, ChatQuestionTab};

use super::options::options_and_preview;
use super::review::{parse_review, review, review_without_bar};
use super::rows::{
    find, footer_text, hint_contains, hint_is, hint_starts_with, is_rule_tail, numbered, prompt,
    rule_indices,
};
use super::wrap::push_row;
use super::{BASH_MODE, CHAT_ABOUT_THIS, CURSOR, Parsed, REVIEW_TITLE, SUBMIT_ANSWERS};

/// The mark of a question tab not yet answered.
const TAB_OPEN: char = '☐';

/// The mark of an answered question tab.
const TAB_DONE: char = '☒';

/// The mark of the fixed `Submit` tab, which is not a question.
const TAB_SUBMIT: char = '✔';

/// The word that opens a question card's bar from Claude Code 2.1.339 on:
/// `Ask · Colour` for one question, `Ask  Colour ✔   Size   Submit` for
/// several.
const ASK_BAR: &str = "Ask";

/// A one-question card's bar head, its question's header after it.
const ASK_SINGLE: &str = "Ask · ";

/// The fixed last tab of a several-question card's `Ask` bar.
const ASK_SUBMIT_TAB: &str = "Submit";

/// How a question card's footer opens from Claude Code 2.1.339 on, its
/// `Enter to select`, `Space to toggle`, `Enter to submit` or `Enter to
/// confirm` after it.
const NAVIGATE_FOOTER: &str = "↑/↓ to navigate · ";

/// The footer hint a several-question 2.1.339 card draws and a single
/// question's does not.
const SWITCH_HINT: &str = "←/→ to switch";

/// The start of a question step's footer.
const QUESTION_FOOTER: &str = "Enter to select";

/// The vim editor mode's marker heading a question's footer in insert mode.
const VIM_INSERT_HEAD: &str = "-- INSERT -- · ";

/// The head of a vim question footer a narrow pane cuts at its wrap: the
/// rest of the footer sits on the rows under it.
const ENTER_TO: &str = "Enter to";

/// An `AskUserQuestion` step: the tab bar, the question row, its options
/// down to the card's inner rule, then the `Enter to select` footer; or the
/// review step when `Review your answers` follows the tab bar. A step whose
/// tab bar is not readable, scrolled off the top of the grid or wrapped at a
/// narrow width, reads through [`parse_question_without_bar`], which reads
/// the review step there from its `Ready to submit your answers?` row.
pub(super) fn parse_question(rows: &[String]) -> Option<Parsed> {
    let rules = rule_indices(rows);
    let Some(bar) = (0..rows.len())
        .rev()
        .find(|&index| is_tab_bar(rows, &rules, index))
    else {
        return parse_question_without_bar(rows);
    };
    let mut tabs = question_tabs(&rows[bar]);
    let title = find(rows, bar + 1, |row| !row.trim().is_empty());
    if let Some(title) = title
        && rows[title].trim() == REVIEW_TITLE
    {
        return parse_review(rows, title, tabs);
    }
    let Some(footer) = find(rows, bar + 1, |row| question_footer_body(row).is_some()) else {
        return Some(Parsed::HalfDrawn);
    };
    if let Some(submit) = ask_review_options(rows, bar, footer) {
        return Some(review(rows, bar + 1..submit, submit, tabs));
    }
    let Some(title) = title.filter(|&title| title < footer) else {
        return Some(Parsed::HalfDrawn);
    };
    let end = rules
        .into_iter()
        .find(|&index| index > title && index < footer)
        .unwrap_or(footer);
    let first_option = (title + 1..end)
        .find(|&index| numbered(&rows[index]).is_some())
        .unwrap_or(end);
    let width = dialog_width(rows, bar, footer);
    let footer = footer_text(rows, footer);
    let Some((found, preview)) = options_and_preview(&rows[first_option..end], &footer, width)
    else {
        return Some(Parsed::HalfDrawn);
    };
    if found.options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    if let Some(tab) = tabs.iter_mut().find(|tab| !tab.answered) {
        tab.current = true;
    }
    Some(Parsed::prompt(ChatPrompt {
        questions: tabs,
        multi: found.multi,
        cursor: found.cursor,
        preview,
        ..prompt(
            ChatPromptKind::Question,
            question_text(&rows[title..first_option], width),
            String::new(),
            found.options,
        )
    }))
}

/// A question step whose tab bar is not readable, scrolled off the top of
/// the grid or wrapped at a narrow width: its question and numbered options
/// read by [`question_without_bar`]; failing that, the review step, which
/// draws no `Enter to select` footer. Neither read has tabs, which is what
/// tells it apart from a dialog read with its bar.
fn parse_question_without_bar(rows: &[String]) -> Option<Parsed> {
    question_without_bar(rows).or_else(|| review_without_bar(rows))
}

/// A question step whose tab bar is not readable: its numbered options, a
/// single question's footer and the `Chat about this` option every such step
/// draws under its inner rule in view, the question's rows from the top of
/// the dialog's visible part down to its first option.
fn question_without_bar(rows: &[String]) -> Option<Parsed> {
    let footer = single_question_footer(rows)?;
    let first_option = (0..footer).find(|&index| numbered(&rows[index]).is_some())?;
    let end = option_end(rows, first_option, footer);
    let navigates = hint_starts_with(rows[footer].trim_start(), NAVIGATE_FOOTER);
    if !navigates && !has_chat_about_this(rows, end, footer) {
        return None;
    }
    let start = question_start(rows, first_option);
    let width = dialog_width(rows, start, footer);
    let footer = footer_text(rows, footer);
    let Some((found, preview)) = options_and_preview(&rows[first_option..end], &footer, width)
    else {
        return Some(Parsed::HalfDrawn);
    };
    if found.options.is_empty() {
        return Some(Parsed::HalfDrawn);
    }
    Some(Parsed::prompt(ChatPrompt {
        questions: Vec::new(),
        multi: found.multi,
        cursor: found.cursor,
        preview,
        ..prompt(
            ChatPromptKind::Question,
            question_text(&rows[start..first_option], width),
            String::new(),
            found.options,
        )
    }))
}

/// The row a barless dialog's footer starts on, when one shows: `Enter to
/// select … Esc to cancel`, naming neither `Tab` (a multi-question card's
/// footer) nor another Esc action (a select list's `Esc to go back`).
fn single_question_footer(rows: &[String]) -> Option<usize> {
    (0..rows.len())
        .rev()
        .find(|&index| is_single_question_footer(rows, index) && footer_is_last(rows, index))
}

/// Whether the footer starting on `rows[index]` is a single question's:
/// `Enter to select …` naming `Esc to cancel`, with no `Tab` in it, whether
/// it shows on one row or wraps onto the row under it. Headed by the vim
/// mode's `-- INSERT --`, it names no Esc at all.
pub(super) fn is_single_question_footer(rows: &[String], index: usize) -> bool {
    let text = footer_text(rows, index);
    let Some(body) = question_footer_body(&text) else {
        return false;
    };
    let vim_insert = body.len() < text.len();
    let esc_cancels =
        hint_contains(body, "Esc to cancel") || (vim_insert && !hint_contains(body, "Esc to"));
    let one_question = if hint_starts_with(body, NAVIGATE_FOOTER) {
        navigate_footer_picks(body) && !hint_contains(body, SWITCH_HINT)
    } else {
        hint_starts_with(body, QUESTION_FOOTER) && !hint_contains(body, "Tab")
    };
    esc_cancels && one_question
}

/// What Enter or Space does on a question, as its footer names it after
/// `↑/↓ to navigate · ` and an optional `←/→ to switch · `.
const QUESTION_PICKS: [&str; 4] = [
    "Enter to select",
    "Enter to submit",
    "Enter to confirm",
    "Space to toggle",
];

/// Whether a footer opening `↑/↓ to navigate · ` names, after it and an
/// optional `←/→ to switch · `, one of [`QUESTION_PICKS`], in any case: a
/// footer naming `enter to continue` (Rewind's picker) is never a question's.
fn navigate_footer_picks(body: &str) -> bool {
    let Some(rest) = hint_strip_prefix(body, NAVIGATE_FOOTER) else {
        return false;
    };
    let rest = hint_strip_prefix(rest, SWITCH_HINT)
        .and_then(|after| after.strip_prefix(" · "))
        .unwrap_or(rest);
    QUESTION_PICKS
        .iter()
        .any(|pick| hint_starts_with(rest, pick))
}

/// `text` after the key hint `hint` it starts with, ASCII case aside.
fn hint_strip_prefix<'a>(text: &'a str, hint: &str) -> Option<&'a str> {
    hint_starts_with(text, hint)
        .then(|| text.get(hint.len()..))
        .flatten()
}

/// `footer` without the `-- INSERT -- · ` that heads a question's footer in
/// the vim editor mode while the cursor sits on `Type something`.
fn without_vim_insert(footer: &str) -> &str {
    footer.strip_prefix(VIM_INSERT_HEAD).unwrap_or(footer)
}

/// The body of the question footer `row` heads, its vim marker dropped:
/// `Some` when the row opens the footer on its own, or — headed by the marker
/// in a narrow pane — ends at `Enter to` or `Enter to select`, its tail on
/// the rows under it.
fn question_footer_body(row: &str) -> Option<&str> {
    let row = row.trim_start();
    let body = without_vim_insert(row);
    let vim_insert = body.len() < row.len();
    let opens = hint_starts_with(body, QUESTION_FOOTER) || hint_starts_with(body, NAVIGATE_FOOTER);
    (opens || (vim_insert && hint_is(body.trim_end(), ENTER_TO))).then_some(body)
}

/// Whether nothing but the footer's own wrapped tail, blank rows and rules
/// sit under `footer`: an input box's `❯` row, a bash-mode box's `!` row or a
/// numbered list below it means the footer was quoted in the transcript, not
/// drawn by a dialog.
pub(super) fn footer_is_last(rows: &[String], footer: usize) -> bool {
    rows[footer + 1..].iter().all(|row| {
        let text = row.trim();
        !text.starts_with(CURSOR) && !text.starts_with(BASH_MODE) && numbered(row).is_none()
    })
}

/// The row a barless dialog's options end on: the first rule after
/// `first_option`, or its footer when no rule shows.
fn option_end(rows: &[String], first_option: usize, footer: usize) -> usize {
    rule_indices(rows)
        .into_iter()
        .find(|&index| index > first_option && index < footer)
        .unwrap_or(footer)
}

/// Whether the rows between a barless dialog's inner rule and its footer
/// hold the numbered `Chat about this` option every `AskUserQuestion` step
/// draws there: a footer quoted in the transcript has none.
fn has_chat_about_this(rows: &[String], end: usize, footer: usize) -> bool {
    (end..footer)
        .any(|index| numbered(&rows[index]).is_some_and(|option| option.label == CHAT_ABOUT_THIS))
}

/// Where a barless dialog's visible part starts: its first `│`-gutter row,
/// else the row after a tab bar still drawn at the top of the grid (its
/// rule having scrolled off), else the grid's first row.
fn question_start(rows: &[String], first_option: usize) -> usize {
    let top = (0..first_option).find(|&index| !rows[index].trim().is_empty());
    let bar = top.filter(|&index| rows[index].trim_start().starts_with([TAB_OPEN, TAB_DONE]));
    let from = bar.map_or(0, |index| index + 1);
    (from..first_option)
        .find(|&index| rows[index].trim_start().starts_with('│'))
        .unwrap_or(from)
}

/// A question wrapped over `rows` (from its title to its first option),
/// each row trimmed, its `│` gutter (a long question's left bar) and the
/// space after it taken off, and the blank ones left out, joined as
/// [`push_row`] joins rows in a dialog `width` columns wide.
fn question_text(rows: &[String], width: usize) -> String {
    let mut text = String::new();
    let mut upper = "";
    for row in rows {
        let trimmed = row.trim();
        let line = trimmed.strip_prefix('│').map_or(trimmed, str::trim_start);
        if line.is_empty() {
            upper = "";
            continue;
        }
        push_row(&mut text, upper, line, width);
        upper = row;
    }
    text
}

/// The width of the dialog whose rows run from `top` to `bottom` (the
/// footer, which is left out): its widest row in cells, trailing spaces
/// aside, from the last rule at or above `top` (a dialog's rules span its
/// width) down.
pub(super) fn dialog_width(rows: &[String], top: usize, bottom: usize) -> usize {
    let from = rule_indices(rows)
        .into_iter()
        .rev()
        .find(|&index| index <= top)
        .unwrap_or(top);
    rows.get(from..bottom.min(rows.len()))
        .unwrap_or_default()
        .iter()
        .map(|row| row.trim_end().chars().count())
        .max()
        .unwrap_or(0)
}

/// Whether `rows[index]` is a question card's tab bar: `←  ☐ Next fn  ✔
/// Submit  →`, or a single question's bar (` ☐ Colour`), which has no
/// arrows and sits directly under a rule, or under the `──` tail a rule
/// wider than the grid wraps onto the row below it (a dialog drawn
/// indented with a full-width rule).
fn is_tab_bar(rows: &[String], rules: &[usize], index: usize) -> bool {
    let text = rows[index].trim();
    if text.starts_with('←') && text.ends_with('→') {
        return text.contains([TAB_OPEN, TAB_DONE]);
    }
    let under_rule = index.checked_sub(1).is_some_and(|above| {
        rules.contains(&above)
            || (is_rule_tail(&rows[above])
                && above
                    .checked_sub(1)
                    .is_some_and(|rule| rules.contains(&rule)))
    });
    let marked = text.starts_with([TAB_OPEN, TAB_DONE]) && !text.contains(['←', '→']);
    under_rule && (marked || is_ask_bar(text))
}

/// Whether `text`, a trimmed row, is a 2.1.339 question card's bar:
/// `Ask · <header>`, or `Ask` then the headers and `Submit`, two or more
/// spaces apart.
fn is_ask_bar(text: &str) -> bool {
    if text.starts_with(ASK_SINGLE) {
        return true;
    }
    text.strip_prefix(ASK_BAR)
        .is_some_and(|rest| rest.starts_with("  ") && rest.trim_end().ends_with(ASK_SUBMIT_TAB))
}

/// The question tabs of a 2.1.339 `Ask` bar: its headers, a trailing `✔`
/// marking one answered; the fixed `Submit` tab is left out.
fn ask_tabs(text: &str) -> Vec<ChatQuestionTab> {
    let headers = match text.strip_prefix(ASK_SINGLE) {
        Some(header) => vec![header],
        None => text
            .strip_prefix(ASK_BAR)
            .unwrap_or(text)
            .split("  ")
            .map(str::trim)
            .filter(|header| !header.is_empty() && *header != ASK_SUBMIT_TAB)
            .collect(),
    };
    headers
        .into_iter()
        .map(|header| {
            let header = header.trim();
            let done = header.strip_suffix(TAB_SUBMIT).map(str::trim_end);
            ChatQuestionTab {
                label: done.unwrap_or(header).to_owned(),
                answered: done.is_some(),
                current: false,
            }
        })
        .collect()
}

/// The row of a 2.1.339 review's `1. Submit answers` option, when the
/// first numbered row between the card's `bar` and its `footer` is it:
/// that card draws its answers under the bar with no title.
fn ask_review_options(rows: &[String], bar: usize, footer: usize) -> Option<usize> {
    let first = (bar + 1..footer).find(|&index| numbered(&rows[index]).is_some())?;
    numbered(&rows[first])
        .is_some_and(|option| option.label == SUBMIT_ANSWERS)
        .then_some(first)
}

/// The question tabs of a tab bar, each label the text after its mark; the
/// fixed `Submit` tab is left out.
fn question_tabs(row: &str) -> Vec<ChatQuestionTab> {
    let text = row.trim();
    if is_ask_bar(text) {
        return ask_tabs(text);
    }
    let marks: Vec<(usize, char)> = row
        .char_indices()
        .filter(|&(_, c)| matches!(c, TAB_OPEN | TAB_DONE | TAB_SUBMIT))
        .collect();
    let ends = marks.iter().skip(1).map(|&(at, _)| at);
    let ends = ends.chain(Some(row.rfind('→').unwrap_or(row.len())));
    marks
        .iter()
        .zip(ends)
        .filter(|&(&(_, mark), _)| mark != TAB_SUBMIT)
        .map(|(&(at, mark), end)| ChatQuestionTab {
            label: row[at + mark.len_utf8()..end].trim().to_owned(),
            answered: mark == TAB_DONE,
            current: false,
        })
        .collect()
}
