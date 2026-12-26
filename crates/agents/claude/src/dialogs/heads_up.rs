//! Reads the Heads up notices and the key pairs they offer, the ones a short
//! screen clips included. A notice is drawn with a `✦` at column 0, or
//! indented two cells in a band under the `[-]` hide toggle.

use std::ops::Range;

use protocol::{ChatOption, ChatPrompt, ChatPromptKind};

use super::rows::{box_rules, cells, prompt, row_block};
use crate::rules::TURN_GLYPHS;

/// Where a Heads up notice starts, and the keys its own row carries.
enum HeadsUpAnchor {
    /// The title row (`Heads up · …` or `You should know · …`): its key row
    /// follows.
    Tagged,
    /// The `Dismissed.` step the notice leads to, with the keys on its own
    /// row; more may follow on the rows under it.
    Dismissed(Vec<ChatOption>),
}

/// Whether `text` starts with a notice's title tag.
fn starts_with_tag(text: &str) -> bool {
    text.starts_with("Heads up ·") || text.starts_with("You should know ·")
}

/// Whether `row` starts a Heads up notice's title row at column 0.
fn is_marked_title(row: &str) -> bool {
    row.strip_prefix("✦ ").is_some_and(starts_with_tag)
}

/// Whether `row` starts a title row indented exactly two cells, as a band
/// draws it.
fn is_indented_title(row: &str) -> bool {
    row.strip_prefix("  ").is_some_and(starts_with_tag)
}

/// Whether `row` is drawn by the transcript and not by a notice's band or
/// the box: a reply, prompt or result row, or a spinner or turn-end row, a
/// turn glyph at column 0 and a space. Claude's box notices are none of
/// these, though the effort row can start with `●`.
fn is_transcript_row(row: &str) -> bool {
    let mut chars = row.chars();
    let turn_row =
        chars.next().is_some_and(|c| TURN_GLYPHS.contains(c)) && chars.next() == Some(' ');
    !is_box_notice(row) && (turn_row || row.trim_start().starts_with(['●', '❯', '⎿']))
}

/// The cells `row` takes, its trailing spaces aside.
fn width_of(row: &str) -> usize {
    row.trim_end().chars().map(cells).sum()
}

/// The rows of the notice's band: from the lowest row over the input box that
/// ends in `[-]` one cell short of the box's width, down to the box, when no
/// transcript row is between them; empty when there is no band.
fn notice_band(rows: &[String]) -> Range<usize> {
    let Some((box_top, _)) = box_rules(rows) else {
        return 0..0;
    };
    let edge = width_of(&rows[box_top]).saturating_sub(1);
    let toggle = rows[..box_top]
        .iter()
        .rposition(|row| row.trim_end().ends_with("[-]") && width_of(row) == edge);
    match toggle {
        Some(top)
            if !rows[top + 1..box_top]
                .iter()
                .any(|row| is_transcript_row(row)) =>
        {
            top..box_top
        }
        _ => 0..0,
    }
}

/// The lowest row a Heads up notice or its dismissed step starts on, so a
/// quoted notice higher in the transcript never beats a real one. The row is
/// marked with `✦` at column 0, or indented two cells inside `band`: an
/// indented notice outside the band is transcript rather than the notice.
fn heads_up_anchor(rows: &[String], band: &Range<usize>) -> Option<(usize, HeadsUpAnchor)> {
    rows.iter().enumerate().rev().find_map(|(anchor, row)| {
        if is_marked_title(row) {
            return Some((anchor, HeadsUpAnchor::Tagged));
        }
        if let Some(rest) = row.strip_prefix("✦ Dismissed.") {
            return Some((anchor, HeadsUpAnchor::Dismissed(key_pairs_any(rest)?)));
        }
        if !band.contains(&anchor) {
            return None;
        }
        if is_indented_title(row) {
            return Some((anchor, HeadsUpAnchor::Tagged));
        }
        let keys = indented_dismissed_keys(rows, anchor)?;
        Some((anchor, HeadsUpAnchor::Dismissed(keys)))
    })
}

/// The pairs on an indented `Dismissed.` row itself, none when it stands alone
/// over its key rows; `None` when `rows[anchor]` is no such row, or neither it
/// nor the row under it holds a pair.
fn indented_dismissed_keys(rows: &[String], anchor: usize) -> Option<Vec<ChatOption>> {
    let rest = without_hide_toggle(&rows[anchor]).strip_prefix("  Dismissed.")?;
    if !rest.trim().is_empty() {
        return key_pairs_any(rest);
    }
    key_pairs_any(rows.get(anchor + 1)?)?;
    Some(Vec::new())
}

/// A Heads up notice over the input box: the `Heads up · …` (or
/// `You should know · …`) row and its wrapped rows, the expanded title and
/// bullets when shown, and the key row of `N: label` pairs; or the
/// `Dismissed.` step the notice leads to, its keys on its own row and the
/// rows under it; or, when the fullscreen TUI clips the band, the rows the
/// band still shows.
pub(super) fn parse_heads_up(rows: &[String]) -> Option<ChatPrompt> {
    let band = notice_band(rows);
    parse_title_heads_up(rows, &band).or_else(|| clipped_heads_up(rows, &band))
}

/// The notice whose title row shows: its keys when the key row does, the
/// dismissed step when that is what shows. Nothing from the input box's top
/// rule down is read, so a draft's rows are never the notice's keys.
fn parse_title_heads_up(rows: &[String], band: &Range<usize>) -> Option<ChatPrompt> {
    let end = box_rules(rows).map_or(rows.len(), |(box_top, _)| box_top);
    let rows = &rows[..end];
    let (anchor, found) = heads_up_anchor(rows, band)?;
    if let HeadsUpAnchor::Dismissed(options) = found {
        return Some(heads_up_prompt(
            rows,
            anchor,
            options,
            protocol::HEADS_UP_DISMISSED_SUBJECT.to_owned(),
            anchor,
        ));
    }
    let (key_row, options) = (anchor + 1..rows.len())
        .find_map(|key_row| heads_up_key_row(rows, key_row).map(|options| (key_row, options)))?;
    let (subject, index) = heads_up_subject(rows, anchor, key_row);
    Some(heads_up_prompt(rows, key_row, options, subject, index))
}

/// The band a fullscreen frame clips, from its first visible row (the one
/// ending in the `[-]` hide toggle) to the clip row that closes it, when the
/// last row above the input box, blank rows and Claude's own box notices
/// aside, is a clip row.
fn clipped_band(rows: &[String]) -> Option<(usize, usize)> {
    let (box_top, _) = box_rules(rows)?;
    let clip = rows[..box_top]
        .iter()
        .rposition(|row| !row.trim().is_empty() && !is_box_notice(row))?;
    if !is_clip_row(&rows[clip]) {
        return None;
    }
    let first = (0..clip)
        .rev()
        .find(|&index| ends_with_hide_toggle(&rows[index]))?;
    Some((first, clip))
}

/// Whether `row` is one of the passing notices Claude draws directly over the
/// input box: the effort level or the editor hint.
fn is_box_notice(row: &str) -> bool {
    row.trim_end().ends_with("· /effort") || row.trim_start().starts_with("ctrl+g to edit in")
}

/// A Heads up notice whose band a fullscreen frame clips: the title rows
/// still in the band joined, no body, and the key pairs a visible key row
/// holds, none while that row is off screen.
fn clipped_heads_up(rows: &[String], band: &Range<usize>) -> Option<ChatPrompt> {
    let (first, clip) = clipped_band(rows)?;
    let subject = (first..clip)
        .find(|&index| {
            is_marked_title(&rows[index])
                || (band.contains(&index) && is_indented_title(&rows[index]))
        })
        .map_or_else(String::new, |anchor| heads_up_subject(rows, anchor, clip).0);
    Some(prompt(
        ChatPromptKind::HeadsUp,
        subject,
        String::new(),
        clipped_key_pairs(rows, first, clip),
    ))
}

/// The pairs the first key row inside the band `rows[first..clip]` holds,
/// each row read with its ` [-]` hide toggle stripped, and the rows wrapping
/// under it; none when no key row shows.
fn clipped_key_pairs(rows: &[String], first: usize, clip: usize) -> Vec<ChatOption> {
    let pairs = |index: usize| key_pairs_any(without_hide_toggle(&rows[index]));
    let Some(start) = (first..clip).find(|&index| pairs(index).is_some()) else {
        return Vec::new();
    };
    let mut options = Vec::new();
    for index in start..clip {
        match pairs(index) {
            Some(more) => options.extend(more),
            None => break,
        }
    }
    options
}

/// Whether `row` is the clip row a fullscreen band ends with: the count of
/// rows hidden below it (`↓ 3 more`), above it (`↑ 3 more`), or both
/// (`↑ 31 more · ↓ 1 more`).
fn is_clip_row(row: &str) -> bool {
    let text = row.trim();
    if let Some(hidden) = text.strip_prefix("↓ ") {
        return is_more_count(hidden);
    }
    let Some(hidden) = text.strip_prefix("↑ ") else {
        return false;
    };
    match hidden.split_once(" · ↓ ") {
        Some((above, below)) => is_more_count(above) && is_more_count(below),
        None => is_more_count(hidden),
    }
}

/// Whether `text` is a clip row's `N more`.
fn is_more_count(text: &str) -> bool {
    text.strip_suffix(" more")
        .is_some_and(|count| !count.is_empty() && count.chars().all(|c| c.is_ascii_digit()))
}

/// Whether `row` ends in the band's `[-]` hide toggle.
fn ends_with_hide_toggle(row: &str) -> bool {
    row.trim_end().ends_with(" [-]")
}

/// `row` without the ` [-]` hide toggle it ends in, as the key-pair parse
/// reads it.
fn without_hide_toggle(row: &str) -> &str {
    row.trim_end()
        .strip_suffix(" [-]")
        .unwrap_or(row.trim_end())
}

/// The notice `subject` with `options`, the rows of its expanded text from
/// `index` to its key row, and the key rows it wraps onto after that.
fn heads_up_prompt(
    rows: &[String],
    key_row: usize,
    mut options: Vec<ChatOption>,
    subject: String,
    index: usize,
) -> ChatPrompt {
    let mut next = key_row + 1;
    while let Some(more) = rows.get(next).and_then(|row| key_pairs_any(row)) {
        options.extend(more);
        next += 1;
    }
    let details: Vec<&str> = rows[index..key_row].iter().map(String::as_str).collect();
    prompt(
        ChatPromptKind::HeadsUp,
        subject,
        row_block(&details),
        options,
    )
}

/// The notice's title (`Heads up · …` without its `✦`), then the non-blank
/// rows under it up to `end`, and the index of the row after them. Each row
/// is read without the band's ` [-]` hide toggle, which the row the band
/// starts on carries.
fn heads_up_subject(rows: &[String], anchor: usize, end: usize) -> (String, usize) {
    let first = without_hide_toggle(&rows[anchor]).trim();
    let mut subject = first.strip_prefix('✦').unwrap_or(first).trim().to_owned();
    let mut index = anchor + 1;
    while index < end && !rows[index].trim().is_empty() {
        let text = without_hide_toggle(&rows[index]).trim();
        if !text.is_empty() {
            subject.push(' ');
            subject.push_str(text);
        }
        index += 1;
    }
    (subject, index)
}

/// The `N: label` pairs `key_row` holds, when its row and the rows wrapping
/// under it offer at least two pairs in all; `None` for a row that starts no
/// key row, so a lone pair inside the notice's text is not one.
fn heads_up_key_row(rows: &[String], key_row: usize) -> Option<Vec<ChatOption>> {
    let options = key_pairs_any(&rows[key_row])?;
    let wrapped: usize = rows[key_row + 1..]
        .iter()
        .map_while(|row| key_pairs_any(row))
        .map(|more| more.len())
        .sum();
    (options.len() + wrapped >= 2).then_some(options)
}

/// The `N: label` pairs in a row (`0: Dismiss`), or `None` for a row that
/// has none: pairs three spaces apart.
fn key_pairs_any(row: &str) -> Option<Vec<ChatOption>> {
    let options: Option<Vec<ChatOption>> = row
        .trim()
        .split("   ")
        .filter(|part| !part.trim().is_empty())
        .map(|part| {
            let (number, label) = part.trim().split_once(": ")?;
            let label = label.trim();
            (!label.is_empty()).then_some(())?;
            Some(ChatOption {
                number: number.parse().ok()?,
                label: label.to_owned(),
                description: None,
                selected: false,
            })
        })
        .collect();
    options.filter(|options| !options.is_empty())
}
