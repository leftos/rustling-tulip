//! Row primitives every dialog reader shares: cells, rules, hints, numbered
//! options and the text blocks a prompt is built from.

use protocol::{ChatOption, ChatPrompt, ChatPromptKind};
use unicode_width::UnicodeWidthChar;

use super::{CURSOR, RULE_CHAR};

/// The character a content box's rules are drawn with.
const BOX_CHAR: char = '╌';

/// The largest body a prompt carries, in bytes.
const BODY_CAP: usize = 4096;

/// Whether `text` starts with the key hint `hint`, ASCII case aside: Claude
/// Code 2.1.346 draws its key hints lowercase (`esc to cancel`), older
/// versions capitalised (`Esc to cancel`).
pub(super) fn hint_starts_with(text: &str, hint: &str) -> bool {
    text.get(..hint.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(hint))
}

/// Whether `text` holds the key hint `hint`, ASCII case aside.
pub(super) fn hint_contains(text: &str, hint: &str) -> bool {
    text.to_ascii_lowercase()
        .contains(&hint.to_ascii_lowercase())
}

/// Whether `text` is the key hint `hint`, ASCII case aside.
pub(super) fn hint_is(text: &str, hint: &str) -> bool {
    text.eq_ignore_ascii_case(hint)
}

/// Whether `text` ends with the key hint `hint`, ASCII case aside.
pub(super) fn hint_ends_with(text: &str, hint: &str) -> bool {
    text.len()
        .checked_sub(hint.len())
        .and_then(|start| text.get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(hint))
}

/// Whether `row` is a numbered option row whose label starts with `label`
/// and ends at a word break: optional spaces, an optional cursor, digits,
/// `. `, then the label.
pub(super) fn numbered_row_is(row: &str, label: &str) -> bool {
    let rest = row.trim_start();
    let rest = rest.strip_prefix(CURSOR).map_or(rest, str::trim_start);
    let after_digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    if after_digits.len() == rest.len() {
        return false;
    }
    after_digits
        .strip_prefix(". ")
        .and_then(|after| after.strip_prefix(label))
        .is_some_and(|tail| {
            !tail
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
}

/// The display cells `c` takes: two for a wide character, none for a
/// combining mark.
pub(super) fn cells(c: char) -> usize {
    UnicodeWidthChar::width(c).unwrap_or(0)
}

/// The character `row` draws at cell column `column`, with its index among
/// the row's characters; `None` when a wide character covers that cell or the
/// row ends before it.
pub(super) fn char_at_cell(row: &str, column: usize) -> Option<(usize, char)> {
    let mut cell = 0;
    for (index, c) in row.chars().enumerate() {
        let width = cells(c);
        if width == 0 {
            continue;
        }
        if cell == column {
            return Some((index, c));
        }
        if cell > column {
            return None;
        }
        cell += width;
    }
    None
}

/// The rule over the input box and the one under it: the last two rule rows;
/// `None` for a screen showing fewer.
pub(super) fn box_rules(rows: &[String]) -> Option<(usize, usize)> {
    let rules = rule_indices(rows);
    let [.., top, bottom] = rules[..] else {
        return None;
    };
    Some((top, bottom))
}

/// Whether the box wrapped `previous` onto `row`: `row` holds text, starts
/// with no whitespace (the box never wraps onto an indented row), and
/// `previous`'s width, one space and `row`'s first word are over the box's
/// inner width, which a newline the user typed never is.
pub(super) fn wraps(previous: &str, row: &str, inner: usize) -> bool {
    if row.starts_with(char::is_whitespace) {
        return false;
    }
    let Some(word) = row.split_whitespace().next() else {
        return false;
    };
    previous.chars().count() + 1 + word.chars().count() > inner
}

/// A footer's whole text from `index`: the row itself and every non-blank
/// row directly under it, up to the first blank row or the end of the grid,
/// each trimmed and joined with one space, since a narrow pane wraps the
/// footer onto a second row.
pub(super) fn footer_text(rows: &[String], index: usize) -> String {
    let mut text = String::new();
    for row in &rows[index..] {
        let piece = row.trim();
        if piece.is_empty() {
            break;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(piece);
    }
    text
}

/// One numbered option row: `❯ 2. label`.
pub(super) struct OptionRow<'a> {
    pub(super) indent: usize,
    pub(super) selected: bool,
    pub(super) number: u32,
    pub(super) label: &'a str,
}

/// `row` as a numbered option row, when it is one.
pub(super) fn numbered(row: &str) -> Option<OptionRow<'_>> {
    let indent = indent_of(row);
    let text = row.trim_start();
    let (selected, text) = match text.strip_prefix(CURSOR) {
        Some(rest) => (true, rest.trim_start()),
        None => (false, text),
    };
    let digits = text.find(|c: char| !c.is_ascii_digit())?;
    let number = text[..digits].parse().ok()?;
    let after = text[digits..].strip_prefix('.')?;
    let label = after.trim();
    if !after.starts_with(char::is_whitespace) || label.is_empty() {
        return None;
    }
    Some(OptionRow {
        indent,
        selected,
        number,
        label,
    })
}

/// The numbered options among `rows`, each wrapped row (indented deeper
/// than its option's number) joined to its label with one space. A row
/// `skip` names is neither an option nor part of one.
pub(super) fn collect_options(rows: &[String], skip: impl Fn(&str) -> bool) -> Vec<ChatOption> {
    let mut options: Vec<ChatOption> = Vec::new();
    let mut indent = 0;
    for row in rows {
        if let Some(option) = numbered(row) {
            indent = option.indent;
            options.push(ChatOption {
                number: option.number,
                label: option.label.to_owned(),
                description: None,
                selected: option.selected,
            });
            continue;
        }
        let text = row.trim();
        if text.is_empty() || skip(row) || indent_of(row) <= indent {
            continue;
        }
        if let Some(last) = options.last_mut() {
            last.label.push(' ');
            last.label.push_str(text);
        }
    }
    options
}

/// A prompt of `kind` with its cursor taken from the selected option.
pub(super) fn prompt(
    kind: ChatPromptKind,
    subject: String,
    body: String,
    options: Vec<ChatOption>,
) -> ChatPrompt {
    let cursor = options
        .iter()
        .find(|option| option.selected)
        .map(|option| option.number);
    ChatPrompt {
        id: String::new(),
        kind,
        subject,
        body,
        options,
        questions: Vec::new(),
        can_amend: false,
        always_allow_tip: None,
        multi: false,
        cursor,
        adjust: None,
        preview: None,
    }
}

/// `rows` as one text block, its indent that of the least indented row.
pub(super) fn row_block(rows: &[&str]) -> String {
    let indent = rows
        .iter()
        .filter(|row| !row.trim().is_empty())
        .map(|row| indent_of(row))
        .min()
        .unwrap_or(0);
    text_block(rows, indent)
}

/// `rows` as one text: each row with `indent` leading spaces taken off and
/// its trailing spaces trimmed, the blank rows at either end dropped, capped
/// at [`BODY_CAP`] bytes.
pub(super) fn text_block(rows: &[&str], indent: usize) -> String {
    let lines: Vec<&str> = rows
        .iter()
        .map(|row| {
            let strip = indent_of(row).min(indent);
            row[strip..].trim_end()
        })
        .collect();
    let first = lines.iter().position(|line| !line.is_empty());
    let last = lines.iter().rposition(|line| !line.is_empty());
    let (Some(first), Some(last)) = (first, last) else {
        return String::new();
    };
    cap_body(lines[first..=last].join("\n"))
}

/// `text` cut at [`BODY_CAP`] bytes, on a character boundary.
pub(super) fn cap_body(mut text: String) -> String {
    if text.len() > BODY_CAP {
        let mut end = BODY_CAP;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// The index of the first row at or after `from` that `test` accepts.
pub(super) fn find(rows: &[String], from: usize, test: impl Fn(&str) -> bool) -> Option<usize> {
    (from..rows.len()).find(|&index| test(&rows[index]))
}

/// How many spaces `row` starts with.
pub(super) fn indent_of(row: &str) -> usize {
    row.len() - row.trim_start_matches(' ').len()
}

/// Whether `row` is a content box's rule: a run of `╌`.
pub(super) fn is_box_rule(row: &str) -> bool {
    let text = row.trim();
    !text.is_empty() && text.chars().all(|c| c == BOX_CHAR)
}

/// Whether `row` could be the wrapped tail of a rule wider than the grid:
/// nothing but `─` once trimmed (`  ──`).
pub(super) fn is_rule_tail(row: &str) -> bool {
    let text = row.trim();
    !text.is_empty() && text.chars().all(|c| c == RULE_CHAR)
}

/// The indexes of the rule rows in `rows` ([`is_rule_row`]).
pub(super) fn rule_indices(rows: &[String]) -> Vec<usize> {
    let widest = rows
        .iter()
        .map(|row| row.chars().count())
        .max()
        .unwrap_or(0);
    rows.iter()
        .enumerate()
        .filter(|(_, row)| is_rule_row(row, widest))
        .map(|(index, _)| index)
        .collect()
}

/// Whether `row` is a rule on a screen whose widest row is `widest`: it
/// starts and ends with the rule character and holds it in at least half
/// that width, or it is a labelled rule ([`is_labelled_rule`]).
fn is_rule_row(row: &str, widest: usize) -> bool {
    let text = row.trim();
    if !text.starts_with(RULE_CHAR) || !text.ends_with(RULE_CHAR) {
        return false;
    }
    let count = row.chars().filter(|&c| c == RULE_CHAR).count();
    count * 2 >= widest || is_labelled_rule(row, widest)
}

/// Whether `row`, which starts and ends with the rule character, is a rule
/// carrying a label: Claude Code draws a named session's name in the input
/// box's top rule (`──── name ─`) from column 0 across the whole width, and
/// a long name on a narrow screen leaves the rule under half of it.
fn is_labelled_rule(row: &str, width: usize) -> bool {
    let row = row.trim_end();
    row.starts_with("──") && row.chars().map(cells).sum::<usize>() >= width
}

/// The index of the first row under the last rule, or 0 with no rule. A
/// labelled rule with only blank rows under it (the one Claude Code 2.1.319
/// draws the session's name in under a permission dialog) closes the screen
/// and is passed over; a bare rule there still starts below it.
pub(super) fn after_last_rule(rows: &[String]) -> usize {
    rule_indices(rows)
        .iter()
        .rev()
        .find(|&&index| {
            let closes = rows[index + 1..].iter().all(|row| row.trim().is_empty());
            let labelled = !rows[index].trim().trim_matches(RULE_CHAR).trim().is_empty();
            !(closes && labelled)
        })
        .map_or(0, |&index| index + 1)
}
