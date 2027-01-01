//! A narrated reply read off the screen. The agent writes a message's records
//! only once its calls return, and sends no live line for a reply it narrates,
//! so while a script after such a reply runs, the screen alone holds its text.
//! Claude Code ends these replies, and no others, in `· summary`.

use crate::dialogs::left_of_side_panel;

/// What a narrated reply's last row ends in, or is when that row was full.
const MARK: &str = "\u{b7} summary";
/// What the first row of a message opens with; the second is the Mac's.
const BULLETS: [&str; 2] = ["\u{25cf} ", "\u{23fa} "];
/// What each later row of a message opens with.
const INDENT: &str = "  ";
/// What a tool's output opens with, under its call's row.
const OUTPUT: char = '\u{23bf}';
/// What a list item opens with, a numbered one apart.
const ITEM_MARKS: [&str; 3] = ["- ", "* ", "\u{2022} "];

/// The text of the lowest narrated reply `rows`, a screen's rows top to
/// bottom, show whole: its rows joined, with its paragraphs and list items on
/// lines of their own. A marked row that ends no whole reply, since the mark
/// stands in something else or the reply's first row scrolled off, is passed
/// over for the next one above it; `None` when none is left. A right-hand side
/// panel is cut off first.
pub(crate) fn narrated_reply(rows: &[String]) -> Option<String> {
    let left = left_of_side_panel(rows);
    let rows = left.as_deref().unwrap_or(rows);
    (0..rows.len())
        .rev()
        .filter(|&end| unmarked(&rows[end]).is_some())
        .find_map(|end| reply_ending(&rows[..=end]))
}

/// The text of the reply the last of `rows`, a marked one, ends; `None` when
/// it ends no whole reply or one with no text.
fn reply_ending(rows: &[String]) -> Option<String> {
    let (start, first) = rows
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, row)| Some((at, first_line(row)?)))?;
    let mut lines = vec![first];
    for row in &rows[start + 1..] {
        lines.push(later_line(row)?);
    }
    let last = lines.pop()?;
    lines.push(unmarked(last)?);
    let text = joined(&lines);
    (!text.is_empty()).then_some(text)
}

/// `row` without the mark it ends in and the space before that; `None` when
/// it ends in none.
fn unmarked(row: &str) -> Option<&str> {
    let rest = row.trim_end().strip_suffix(MARK)?;
    (rest.is_empty() || rest.ends_with(' ')).then_some(rest.trim_end())
}

/// What a message's first row holds of its text; `None` for any other row.
fn first_line(row: &str) -> Option<&str> {
    BULLETS.iter().find_map(|bullet| row.strip_prefix(bullet))
}

/// What a row under a message's first one holds of its text, empty for a
/// blank row; `None` for a row that is no part of a message, a tool's output
/// among them.
fn later_line(row: &str) -> Option<&str> {
    if row.trim().is_empty() {
        return Some("");
    }
    let line = row.strip_prefix(INDENT)?;
    (!line.trim_start().starts_with(OUTPUT)).then_some(line)
}

/// `lines` as one text: a wrapped line joins the one before it with a space,
/// a blank one breaks the paragraph and a list item starts a line, keeping its
/// indent.
fn joined(lines: &[&str]) -> String {
    let mut text = String::new();
    let mut blank = false;
    for line in lines {
        if line.trim().is_empty() {
            blank = true;
            continue;
        }
        let item = opens_item(line.trim_start());
        if !text.is_empty() {
            text.push_str(match (blank, item) {
                (true, _) => "\n\n",
                (false, true) => "\n",
                (false, false) => " ",
            });
        }
        blank = false;
        text.push_str(if item { line.trim_end() } else { line.trim() });
    }
    text
}

/// Whether `line` opens a list item: a bullet, or digits and a full stop,
/// then a space.
fn opens_item(line: &str) -> bool {
    let numbered = line
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .starts_with(". ");
    ITEM_MARKS.iter().any(|mark| line.starts_with(mark))
        || (numbered && line.starts_with(|c: char| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::narrated_reply;
    use crate::dialogs::cells;

    const BARE: &str = include_str!("../tests/fixtures/screens/narrated-reply-running-w59.txt");
    const BARE_TEXT: &str = "The old captions are saved, without the blurry ones, and the list now \
                             says which album each picture goes to. Next come the labels, so a \
                             later search finds every picture by its season, and then the albums \
                             can follow.";
    const THEMES: &str =
        include_str!("../tests/fixtures/screens/narrated-reply-running-themes-w120.txt");
    const THEMES_TEXT: &str = "Every season has an album now, and the pictures with no date went to \
                               a folder of their own. I am labelling the spring ones first, \
                               because the summer labels reuse their names";

    fn rows(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    fn read(text: &str) -> Option<String> {
        narrated_reply(&rows(text))
    }

    #[test]
    fn a_marked_reply_above_a_running_script_reads_whole_in_both_looks() {
        assert_eq!(read(BARE).as_deref(), Some(BARE_TEXT));
        assert_eq!(read(THEMES).as_deref(), Some(THEMES_TEXT));
    }

    /// `screen` with a file panel drawn right of it, which quotes a marked
    /// reply on its first row.
    fn beside_file_panel(screen: &[String]) -> Vec<String> {
        let width = |row: &String| row.chars().map(cells).sum::<usize>();
        let edge = screen.iter().map(width).max().unwrap_or(0) + 2;
        screen
            .iter()
            .enumerate()
            .map(|(at, row)| {
                let pad = " ".repeat(edge - width(row));
                let quoted = if at == 0 {
                    " \u{25cf} notes \u{b7} summary"
                } else {
                    ""
                };
                format!("{row}{pad}\u{2502}{quoted}")
            })
            .collect()
    }

    #[test]
    fn a_marked_reply_beside_a_file_panel_reads_the_same() {
        for (screen, text) in [(BARE, BARE_TEXT), (THEMES, THEMES_TEXT)] {
            let beside = beside_file_panel(&rows(screen));
            assert_eq!(narrated_reply(&beside).as_deref(), Some(text));
        }
    }

    #[test]
    fn of_two_marked_replies_the_lower_one_is_read() {
        let two = format!("\u{25cf} An earlier reply \u{b7} summary\n\n{BARE}");
        assert_eq!(read(&two).as_deref(), Some(BARE_TEXT));
    }

    #[test]
    fn a_marked_reply_under_the_mac_bullet_reads_the_same() {
        for (screen, text) in [(BARE, BARE_TEXT), (THEMES, THEMES_TEXT)] {
            let mac = screen.replace('\u{25cf}', "\u{23fa}");
            assert_eq!(read(&mac).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_marked_reply_above_a_row_that_quotes_the_mark_is_read() {
        for quoted in [
            "\u{25cf} Running cat notes.txt\n  \u{23bf}  report.txt \u{b7} summary",
            "\u{276f} notes \u{b7} summary",
        ] {
            let screen = format!("\u{25cf} The notes are\n  saved. \u{b7} summary\n\n{quoted}\n");
            assert_eq!(
                read(&screen).as_deref(),
                Some("The notes are saved."),
                "{quoted}"
            );
        }
    }

    #[test]
    fn a_reply_whose_first_row_scrolled_off_is_not_read() {
        let first = BARE.lines().position(|row| row.starts_with('\u{25cf}'));
        let below = rows(BARE).split_off(first.map_or(0, |at| at + 1));
        assert!(below.iter().any(|row| row.ends_with("\u{b7} summary")));
        assert_eq!(narrated_reply(&below), None);
    }

    #[test]
    fn a_reply_without_the_mark_is_not_read() {
        assert_eq!(read(&BARE.replace("  \u{b7} summary\n", "")), None);
        assert_eq!(read("\u{25cf} A short summary"), None);
        assert_eq!(read("\u{25cf} A long\u{b7} summary"), None);
    }

    #[test]
    fn the_mark_quoted_in_a_tools_output_or_a_box_is_no_reply() {
        for quoted in [
            "\u{25cf} Running cat notes.txt\n  \u{23bf}  One reply \u{b7} summary",
            "\u{25cf} Running cat notes.txt\n  \u{23bf}  One\n     reply \u{b7} summary",
            "\u{25cf} Look at this\n\u{2502} One reply \u{b7} summary",
            "\u{25cf} Look at this\n\u{2502} One reply \u{b7} summary \u{2502}",
        ] {
            assert_eq!(read(quoted), None, "{quoted}");
        }
    }

    #[test]
    fn paragraphs_and_list_items_keep_their_breaks() {
        let screen = "\u{25cf} Two things are\n  left:\n\n  - the spring\n    labels\n  \u{2022} the list\n  \
                      12. the albums\n\n  Then it is\n  done. \u{b7} summary\n";
        assert_eq!(
            read(screen).as_deref(),
            Some(
                "Two things are left:\n\n- the spring labels\n\u{2022} the list\n12. the \
                 albums\n\nThen it is done."
            )
        );
    }

    #[test]
    fn a_marked_reply_with_no_text_is_not_read() {
        assert_eq!(read("\u{25cf} \u{b7} summary"), None);
        assert_eq!(read("\u{25cf} \n  \u{b7} summary"), None);
    }
}
