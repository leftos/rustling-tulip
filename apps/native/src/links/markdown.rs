//! The Markdown links a line holds as raw text: `[label](target)`. The whole
//! of one is a single link whose target is what opens, so a bare file name
//! there is a link and no other pattern links a part of it.

use std::path::Path;

use super::{
    LinkKind, Segment, TerminalLink, TerminalLinkCandidate, build_link, file_uri_path,
    fragment_position, has_letter_extension, is_file_uri, names_a_file, percent_decode,
    split_path_position, web_address,
};
use crate::open::is_web_page;

/// The most characters a label may hold.
const LABEL_LIMIT: usize = 300;
/// The most characters scanned past a label for its target and closing
/// parenthesis, which keeps the scan linear in the line's length.
const TARGET_LIMIT: usize = 2048;

/// Where one link stands in the line and the target it names.
struct Span {
    /// The index of the label's `[`.
    start: usize,
    /// The index past the closing `)`.
    end: usize,
    target: String,
}

/// Every Markdown link of the assembled line holding `chars`, which
/// `segments` spell out, in order.
pub(super) fn links(chars: &[char], segments: &[Segment]) -> Vec<TerminalLink> {
    let mut links = Vec::new();
    let mut open = Vec::new();
    let mut closed = None;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        match c {
            '[' => open.push(at),
            ']' => {
                let start = link_start(open.pop(), closed, at);
                closed = Some(at);
                let found = start.and_then(|start| span(chars, start, at));
                if let Some(found) = found
                    && let Some(link) = link(chars, &found, segments)
                {
                    at = found.end;
                    links.push(link);
                    continue;
                }
            }
            _ => {}
        }
        at += 1;
    }
    links
}

/// Where the link whose label the `]` at `close` ends starts: at its `[`, or
/// at the `]` itself when no `[` within reach is on the line, as after a label
/// wrapped onto a row of its own. `None` for a label holding a `]`, the last
/// of which was at `closed`.
fn link_start(open: Option<usize>, closed: Option<usize>, close: usize) -> Option<usize> {
    match open {
        Some(open) if close - open - 1 <= LABEL_LIMIT => {
            closed.is_none_or(|closed| closed < open).then_some(open)
        }
        _ => Some(close),
    }
}

/// The link from `start` whose label ends at the `]` at `close`.
fn span(chars: &[char], start: usize, close: usize) -> Option<Span> {
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let from = close + 2;
    let window = chars.get(from..chars.len().min(from + TARGET_LIMIT))?;
    let (target, after) = if window.first() == Some(&'<') {
        bracketed(window)?
    } else {
        bare(window)
    };
    Some(Span {
        start,
        end: from + closing(window, after)?,
        target,
    })
}

/// A `<target>`, which may hold spaces, and the index past its `>`.
fn bracketed(text: &[char]) -> Option<(String, usize)> {
    let close = 1 + text.get(1..)?.iter().position(|c| matches!(c, '<' | '>'))?;
    (text.get(close) == Some(&'>')).then(|| (text.iter().take(close).skip(1).collect(), close + 1))
}

/// A target ending at whitespace or at a `)` no `(` of its own opened, and
/// its length.
fn bare(text: &[char]) -> (String, usize) {
    let mut depth = 0_usize;
    let length = text
        .iter()
        .position(|&c| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' if depth == 0 => true,
            ')' => {
                depth -= 1;
                false
            }
            _ => c.is_whitespace(),
        })
        .unwrap_or(text.len());
    (text.iter().take(length).collect(), length)
}

/// The index past the `)` that closes a link whose target ends at `from`, an
/// optional quoted title between them.
fn closing(text: &[char], from: usize) -> Option<usize> {
    let past_space = |at: usize| {
        at + text
            .iter()
            .skip(at)
            .take_while(|c| c.is_whitespace())
            .count()
    };
    let mut at = past_space(from);
    if at > from
        && let Some(&quote @ ('"' | '\'')) = text.get(at)
    {
        let inside = text.get(at + 1..)?.iter().position(|&c| c == quote)?;
        at = past_space(at + inside + 2);
    }
    (text.get(at) == Some(&')')).then_some(at + 1)
}

/// The link `found` makes, `None` when its target is nothing that opens.
fn link(chars: &[char], found: &Span, segments: &[Segment]) -> Option<TerminalLink> {
    let text: String = chars.get(found.start..found.end)?.iter().collect();
    let (kind, candidates) = readings(&found.target)?;
    let primary = candidates.first()?.clone();
    let mut link = build_link(kind, found.start, &text, segments);
    link.target = primary.path;
    link.line = primary.line;
    link.column = primary.column;
    link.candidates = candidates;
    link.markdown = true;
    Some(link)
}

/// What `target` is: a web address, or the readings of a file's path.
fn readings(target: &str) -> Option<(LinkKind, Vec<TerminalLinkCandidate>)> {
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some((LinkKind::Url, vec![plain_reading(target.to_owned())]));
    }
    if web_address(target) {
        let url = format!("https://{target}");
        return Some((LinkKind::Url, vec![plain_reading(url)]));
    }
    Some((LinkKind::Path, path_readings(target)?))
}

fn plain_reading(path: String) -> TerminalLinkCandidate {
    TerminalLinkCandidate {
        path,
        line: None,
        column: None,
        suffix: None,
    }
}

/// The readings of the file `target` names, duplicates dropped: the target
/// uncut, then cut at its first `?` or `#` into path and suffix, then each of
/// those with its `%XX` escapes decoded. `None` when it names no file: a
/// fragment alone, another scheme, or a word with no separator and no
/// extension.
fn path_readings(target: &str) -> Option<Vec<TerminalLinkCandidate>> {
    if target.starts_with('#') {
        return None;
    }
    let cut = target.find(['?', '#']).and_then(|mark| {
        let (path, suffix) = target.split_at(mark);
        file_reading(path, suffix)
    });
    let written: Vec<_> = file_reading(target, "").into_iter().chain(cut).collect();
    // A `file://` URI's path comes out of it already decoded.
    let decoded = written
        .iter()
        .filter(|_| !is_file_uri(target))
        .map(|reading| TerminalLinkCandidate {
            path: percent_decode(&reading.path),
            ..reading.clone()
        });
    let mut readings: Vec<TerminalLinkCandidate> = Vec::new();
    for reading in written.iter().cloned().chain(decoded) {
        if !readings.contains(&reading) {
            readings.push(reading);
        }
    }
    (!readings.is_empty()).then_some(readings)
}

/// `written` as one file's path, at its `:line:column` or else at the line
/// `suffix` names; `None` when it names no file.
fn file_reading(written: &str, suffix: &str) -> Option<TerminalLinkCandidate> {
    let path = if is_file_uri(written) {
        Some(file_uri_path(written)).filter(|path| names_a_file(path))?
    } else {
        written.to_owned()
    };
    let position = split_path_position(&path);
    if !names_a_path(&position.path) {
        return None;
    }
    let mut reading = TerminalLinkCandidate {
        suffix: (!suffix.is_empty()).then(|| suffix.to_owned()),
        ..position
    };
    if reading.line.is_none()
        && !is_web_page(Path::new(&reading.path))
        && let Some((line, column)) = fragment_position(suffix)
    {
        reading.line = Some(line);
        reading.column = column;
    }
    Some(reading)
}

/// Whether `path` reads as a file's: no colon but a drive's, and a separator
/// or an extension holding a letter.
fn names_a_path(path: &str) -> bool {
    let drive = path.as_bytes().get(1) == Some(&b':')
        && path.starts_with(|c: char| c.is_ascii_alphabetic());
    let past_drive = if drive {
        path.get(2..).unwrap_or_default()
    } else {
        path
    };
    !past_drive.contains(':') && (path.contains(['/', '\\']) || has_letter_extension(path))
}

#[cfg(test)]
mod tests {
    use super::super::{
        LinkKind, LinkSegment, Stitch, TerminalLink, TerminalRow, detect_links, detect_row_links,
        stitch,
    };

    /// A row of ASCII `text` padded to `cols`.
    fn row(text: &str, cols: usize, is_wrapped: bool) -> TerminalRow {
        let padded = format!("{text:<cols$}");
        let columns = (0..padded.len())
            .map(|column| u16::try_from(column).unwrap_or(u16::MAX))
            .collect();
        let hyperlinks = vec![None; padded.len()];
        TerminalRow {
            text: padded,
            columns,
            hyperlinks,
            is_wrapped,
        }
    }

    /// The one link of `text`, which spans all of it.
    fn whole(text: &str) -> TerminalLink {
        let links = detect_links(text);
        assert_eq!(links.len(), 1, "{text}: {links:?}");
        let link = links.into_iter().next().unwrap_or_else(|| unreachable!());
        assert_eq!(
            (link.start_index, link.end_index),
            (0, text.len()),
            "{text}"
        );
        assert_eq!(link.text, text);
        link
    }

    fn path_target(text: &str) -> (String, Option<u32>, Option<String>) {
        let link = whole(text);
        assert_eq!(link.kind, LinkKind::Path, "{text}");
        let suffix = link
            .candidates
            .first()
            .and_then(|first| first.suffix.clone());
        (link.target, link.line, suffix)
    }

    fn plain(target: &str) -> (String, Option<u32>, Option<String>) {
        (target.to_owned(), None, None)
    }

    /// A candidate's path, line and suffix.
    type Reading = (String, Option<u32>, Option<String>);

    fn readings_of(text: &str) -> Vec<Reading> {
        whole(text)
            .candidates
            .into_iter()
            .map(|reading| (reading.path, reading.line, reading.suffix))
            .collect()
    }

    fn reading(path: &str, line: Option<u32>, suffix: Option<&str>) -> Reading {
        (path.to_owned(), line, suffix.map(str::to_owned))
    }

    fn run(row: i32, start_column: usize, end_column: usize) -> LinkSegment {
        LinkSegment {
            row,
            start_column,
            end_column,
        }
    }

    #[test]
    fn a_label_and_a_path_are_one_link() {
        assert_eq!(path_target("[a/b.md](a/b.md)"), plain("a/b.md"));
    }

    #[test]
    fn a_fragment_is_read_uncut_then_cut_as_the_targets_suffix() {
        assert_eq!(
            readings_of("[the plan](docs/plan.md#steps)"),
            [
                reading("docs/plan.md#steps", None, None),
                reading("docs/plan.md", None, Some("#steps")),
            ]
        );
    }

    #[test]
    fn a_line_fragment_or_position_names_the_line() {
        assert_eq!(
            readings_of("[x](src/a.rs#L4)"),
            [
                reading("src/a.rs#L4", None, None),
                reading("src/a.rs", Some(4), Some("#L4")),
            ]
        );
        assert_eq!(
            readings_of("[x](src/a.rs:4)"),
            [reading("src/a.rs", Some(4), None)]
        );
    }

    #[test]
    fn a_bare_name_is_a_link_in_a_target() {
        assert_eq!(path_target("[x](README.md)"), plain("README.md"));
    }

    #[test]
    fn angle_brackets_hold_a_path_with_spaces() {
        assert_eq!(
            path_target("[x](<my notes/a b.md>)"),
            plain("my notes/a b.md")
        );
    }

    #[test]
    fn a_title_is_not_part_of_the_target() {
        assert_eq!(path_target(r#"[x](a.md "Title")"#), plain("a.md"));
    }

    #[test]
    fn balanced_parentheses_belong_to_the_target() {
        assert_eq!(path_target("[x](docs/a_(b).md)"), plain("docs/a_(b).md"));
    }

    #[test]
    fn percent_escapes_give_a_second_reading() {
        let link = whole("[x](docs/my%20notes.md)");
        let readings: Vec<&str> = link.candidates.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(readings, ["docs/my%20notes.md", "docs/my notes.md"]);
    }

    #[test]
    fn a_web_address_target_is_a_url() {
        let link = whole("[x](https://a.com/b)");
        assert_eq!(link.kind, LinkKind::Url);
        assert_eq!(link.target, "https://a.com/b");
    }

    #[test]
    fn an_image_is_a_link_to_its_file() {
        let links = detect_links("![shot](img/a.png)");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target, "img/a.png");
        assert_eq!((links[0].start_index, links[0].end_index), (1, 18));
    }

    #[test]
    fn a_fragment_an_empty_target_mail_and_a_space_are_no_link() {
        for text in ["[x](#heading)", "[x]()", "[x](mailto:a@b.c)", "[x] (a.md)"] {
            assert_eq!(detect_links(text), [], "{text}");
        }
    }

    #[test]
    fn a_target_that_looks_like_no_file_is_no_link() {
        for text in ["arr[i](x)", "foo[0](bar)"] {
            assert_eq!(detect_links(text), [], "{text}");
        }
    }

    #[test]
    fn two_links_on_a_line_are_two_links() {
        let links = detect_links("[a](b.md) and [c](d.md)");
        let targets: Vec<&str> = links.iter().map(|link| link.target.as_str()).collect();
        assert_eq!(targets, ["b.md", "d.md"]);
    }

    #[test]
    fn a_label_over_three_hundred_characters_is_no_link() {
        let label = "l".repeat(300);
        let longer = "l".repeat(301);
        assert_eq!(detect_links(&format!("[{label}](a.md)")).len(), 1);
        let links = detect_links(&format!("[{longer}](a.md)"));
        let starts: Vec<usize> = links.iter().map(|link| link.start_index).collect();
        assert_eq!(starts, [302], "only the target's own link is left");
    }

    #[test]
    fn a_target_whose_label_is_on_no_line_is_a_link_of_its_own() {
        let links = detect_links("part two](design/a.md) end");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!((links[0].start_index, links[0].end_index), (8, 22));
        assert_eq!(links[0].text, "](design/a.md)");
        assert!(links[0].markdown);
        assert_eq!(detect_links("x](y) end"), []);
    }

    #[test]
    fn a_label_wrapped_at_a_word_is_one_link() {
        let rows = [
            row("please see [the design docu", 30, false),
            row("ment name](design/a.md)", 30, false),
        ];
        assert_eq!(
            stitch(&rows[0], &rows[1], 30, || None),
            Some(Stitch::Candidate)
        );
        let links = detect_row_links(&rows, 30);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target, "design/a.md");
        assert_eq!(links[0].segments, [run(0, 11, 27), run(1, 0, 23)]);
    }

    #[test]
    fn a_label_on_rows_that_do_not_stitch_leaves_the_targets_link() {
        let rows = [
            row("see [the design docs,", 30, false),
            row("part two](design/a.md)", 30, false),
        ];
        assert_eq!(stitch(&rows[0], &rows[1], 30, || None), None);
        let links = detect_row_links(&rows, 30);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].segments, [run(1, 8, 22)]);
    }

    #[test]
    fn a_candidate_break_inside_a_plain_path_stays_a_reading_to_confirm() {
        let rows = [
            row("see C:/very/long/folder/nam", 30, false),
            row("more words", 30, false),
        ];
        assert_eq!(
            stitch(&rows[0], &rows[1], 30, || None),
            Some(Stitch::Candidate)
        );
        let links = detect_row_links(&rows, 30);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target, "C:/very/long/folder/nam");
        assert_eq!(links[0].spaced[0].target, "C:/very/long/folder/nammore");
    }

    #[test]
    fn a_link_wrapped_over_rows_covers_its_cells_on_each() {
        let cut_label = ["see [designdocumentx", "y](a/b.md)"];
        let cut_target = ["see [x](docs/de/aaaa", "bbbb.md) end"];
        for soft in [false, true] {
            for (rows, target, end) in [
                (cut_label, "a/b.md", 10),
                (cut_target, "docs/de/aaaabbbb.md", 8),
            ] {
                let grid = [row(rows[0], 20, false), row(rows[1], 20, soft)];
                let links = detect_row_links(&grid, 20);
                assert_eq!(links.len(), 1, "soft {soft}: {links:?}");
                assert_eq!(links[0].target, target);
                assert_eq!(links[0].segments, [run(0, 4, 20), run(1, 0, end)]);
            }
        }
    }

    #[test]
    fn the_owners_two_rows_are_one_link() {
        let rows = [
            row(
                "- [design/balance-checks.md](design/balance-checks.md): the running list of what to",
                84,
                false,
            ),
            row(
                "check for balance once the gameplay features are in, a table a system; a feature add",
                84,
                false,
            ),
        ];
        let links = detect_row_links(&rows, 84);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(links[0].target, "design/balance-checks.md");
        assert_eq!(links[0].segments, [run(0, 2, 54)]);
    }
}
