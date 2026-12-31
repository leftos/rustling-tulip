//! The links a terminal grid holds: URLs, and file paths, bare or as a
//! `file://` URI, with an optional `:line:column` suffix.
//!
//! A row arrives as the text of its cells — the spacer cell behind a wide
//! glyph left out, the blank cells past the row's text kept as spaces — with a
//! map of the grid column each character starts in, so that a wide glyph
//! leaves character indices and columns as two different things. Rows are
//! grouped into the logical lines a link can span: a soft wrap joins the row
//! below as it is, except a row that opens with a box frame, which `ConPTY`
//! can flag as wrapped when it repaints a program's rows as one run; that row
//! is stitched like a hard break. A hard line break a TUI emitted mid-path is
//! stitched back together when both sides of the break look like one path.
//! Every stitch is a boundary a reading of the path can stop at, so an
//! over-eager stitch degrades into the fragment that was on screen.

use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::open::is_web_page;

mod markdown;

/// What a link points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Url,
    Path,
    /// A Linear issue: a bare identifier of one of the host's teams, or an
    /// `http(s)://linear.app/{workspace}/issue/{ID}` URL.
    Issue,
}

/// One grid row as the detector sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalRow {
    /// The row's characters in order, one per cell that holds a glyph.
    pub text: String,
    /// The grid column each character of `text` starts in, one entry each.
    pub columns: Vec<u16>,
    /// The OSC 8 hyperlink each character of `text` carries, one entry each.
    pub hyperlinks: Vec<Option<String>>,
    /// This row continues the one above it — a soft wrap.
    pub is_wrapped: bool,
}

/// One reading of a detected path: the whole stitched path, or a fragment of
/// it that stops at a stitch boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLinkCandidate {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// The `?query` and `#fragment` cut off the path's last component, with
    /// its leading `?` or `#`; `None` on every reading that was not cut.
    pub suffix: Option<String>,
}

/// One link, as the rows it was matched in describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLink {
    pub kind: LinkKind,
    /// The matched text, stitching included.
    pub text: String,
    /// `candidates[0].path` — the longest reading.
    pub target: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    /// The readings a caller may open, longest first. One entry unless the
    /// link crosses a hard stitch; each extra entry truncates at one stitch
    /// boundary.
    pub candidates: Vec<TerminalLinkCandidate>,
    /// Character offsets into the assembled line the link was matched in.
    pub start_index: usize,
    pub end_index: usize,
    /// Row indices into the `rows` array the link was matched in. A caller
    /// reading the grid gets grid lines instead, where a line in the history
    /// is negative. Columns are 0-based, `end_column` exclusive.
    pub start_row: i32,
    pub start_column: usize,
    pub end_row: i32,
    pub end_column: usize,
    /// The cells the link's own characters take, one run per row it
    /// touches, top first. A hard-stitched row's box border and padding are
    /// not in them.
    pub segments: Vec<LinkSegment>,
    /// The longer readings text alone cannot confirm, longest kind first:
    /// the path stitched across a [`Stitch::Candidate`] break (on each half's
    /// link), then the whole quoted run a quote before the path
    /// opens, then an absolute path run on over the space-separated words
    /// after it, one reading ending on each of those words. Text alone
    /// cannot tell `C:\Program Files\x` from prose, so one is taken only once
    /// a caller finds it exists; until then the link is the path as the
    /// space or the row break split it.
    pub spaced: Vec<TerminalLink>,
    /// The link is an OSC 8 hyperlink rather than text the detector matched.
    pub hyperlink: bool,
    /// The link is a Markdown `[label](target)` written out as text: its
    /// readings are its target's, and a path none of them finds may be looked
    /// up by its ending.
    pub markdown: bool,
}

/// The cells of one row a link's characters take: columns `start_column`
/// up to `end_column`, exclusive, of row `row` (counted as the link's other
/// rows are).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSegment {
    pub row: i32,
    pub start_column: usize,
    pub end_column: usize,
}

impl TerminalLink {
    /// Whether the link's own characters take column `col` of row `row`.
    #[must_use]
    pub fn covers(&self, row: i32, col: usize) -> bool {
        self.segments.iter().any(|segment| {
            segment.row == row && segment.start_column <= col && col < segment.end_column
        })
    }

    /// Moves the link down `offset` rows, as a window of rows starting at
    /// grid line `offset` reads it on the grid.
    pub fn shift_rows(&mut self, offset: i32) {
        self.start_row += offset;
        self.end_row += offset;
        for segment in &mut self.segments {
            segment.row += offset;
        }
        for reading in &mut self.spaced {
            reading.shift_rows(offset);
        }
    }
}

static URL_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| compile(r#"(?i)(?-u:\b)https?://[^\s<>"'`{}|\\^]+"#));
/// A `file://` URI in plain text; it never starts inside a longer scheme, such
/// as `vscode-file://`, or inside another address, as in `a.com/x?u=file://`.
static FILE_URI_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| compile(r#"(?i)(?:^|[^a-z0-9_+.\-=/?&#%])(file://[^\s<>"'`|]+)"#));
static PATH_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r#"(^['"`]?|[\s(\[{<]['"`]?)((?:[A-Za-z]:[\\/]|\\\\[^\s\\/:*?"<>|]+[\\/][^\s\\/:*?"<>|]+[\\/]|\/|\.{1,2}[\\/]|[A-Za-z0-9_.-]+[\\/])[^\s<>"'`|]*)"#,
    )
});
static BARE_NAME_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(^|[\s(\[{<])([A-Za-z_][A-Za-z0-9_.-]*\.[A-Za-z0-9]{1,10}\b(?::[1-9][0-9]{0,6}(?::[1-9][0-9]{0,6})?)?)",
    )
});
static TRAILING_PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| compile(r"[),.;!?}\]]+$"));
static LINE_COLUMN_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| compile(r"^(.*?)(?::([1-9][0-9]{0,6})(?::([1-9][0-9]{0,6}))?)$"));

/// Compiles one of this module's patterns.
#[expect(
    clippy::expect_used,
    reason = "the patterns are literals, and this module's tests match every one of them"
)]
fn compile(source: &str) -> Regex {
    Regex::new(source).expect("link pattern compiles")
}

/// Everything that can sit between a TUI box's edge and its content, plus the
/// pad spaces a row carries past its text.
fn is_frame(c: char) -> bool {
    c.is_whitespace() || is_border(c)
}

/// The frame characters that are an actual drawn border rather than padding.
fn is_border(c: char) -> bool {
    matches!(
        c,
        '│' | '┃' | '║' | '╎' | '╏' | '┆' | '┇' | '┊' | '┋' | '▌' | '▐' | '|'
    )
}

/// A path run continues across a row break only if both sides of the break
/// are characters a path is made of.
fn is_path_continuation(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '_' | '.' | '-' | '\\' | '/' | '~' | '$' | '%' | '+' | '@' | '#'
        )
}

/// The words after an absolute path a spaced reading may run on over.
const SPACED_WORDS: usize = 8;

/// A character no spaced reading runs on past.
fn ends_spaced_reading(c: char) -> bool {
    matches!(c, '<' | '>' | '"' | '\'' | '`' | '|')
}

/// How far short of its wrap column a row may stop and still count as wrapped.
const STITCH_TOLERANCE: usize = 4;
/// Hard stitches allowed in one logical line. Soft wraps are uncapped — the
/// grid already calls those one line.
const STITCH_LIMIT: usize = 4;

/// A row's content with the frame around it removed.
struct Frame<'a> {
    content: &'a str,
    /// Character index in the row where the content starts.
    start: usize,
    /// Character index in the row just past the content.
    end: usize,
}

/// A piece of one row's text as it appears in an assembled logical line.
struct Segment {
    row_index: usize,
    /// Character index in the row where `text` starts.
    char_offset: usize,
    text: String,
    /// The grid column each character of `text` starts in, plus the column
    /// just past its last character.
    columns: Vec<u16>,
    /// This piece was joined on by a hard stitch, so its start is a boundary
    /// a candidate can truncate at.
    stitched: bool,
}

impl Segment {
    /// How many characters the piece contributes.
    fn chars(&self) -> usize {
        self.columns.len().saturating_sub(1)
    }

    /// The grid column character `index` of the piece starts in.
    fn column(&self, index: usize) -> usize {
        self.columns
            .get(index)
            .map_or_else(|| self.end_column(), |column| usize::from(*column))
    }

    /// The grid column just past character `index` of the piece.
    fn column_after(&self, index: usize) -> usize {
        self.columns
            .get(index + 1)
            .map_or_else(|| self.end_column(), |column| usize::from(*column))
    }

    /// The grid column just past the piece's last character.
    fn end_column(&self) -> usize {
        self.columns.last().map_or(0, |column| usize::from(*column))
    }
}

/// Where a character index of an assembled line falls.
struct Location {
    row: usize,
    /// The grid column the character there starts in.
    column: usize,
    /// The grid column just past that character.
    after: usize,
}

/// A column as a [`TerminalRow`] map stores it.
pub(crate) fn column_limit(column: usize) -> u16 {
    u16::try_from(column).unwrap_or(u16::MAX)
}

/// The grid column a character index of `row` starts in, or `cols` one past
/// the row's end.
fn column_of(row: &TerminalRow, index: usize, cols: usize) -> usize {
    row.columns
        .get(index)
        .map_or(cols, |column| usize::from(*column))
}

/// The grid column just past the character at `index` of `row`, which is the
/// second cell of a wide glyph.
fn column_after(row: &TerminalRow, index: usize, cols: usize) -> usize {
    row.columns
        .get(index + 1)
        .map_or(cols, |column| usize::from(*column))
}

/// A whole row's columns, plus the column just past its text.
fn row_columns(row: &TerminalRow, cols: usize) -> Vec<u16> {
    slice_columns(row, 0, row.columns.len(), cols)
}

/// The columns of the characters `start..end` of `row`, plus the column just
/// past them.
fn slice_columns(row: &TerminalRow, start: usize, end: usize, cols: usize) -> Vec<u16> {
    let mut columns = row.columns.get(start..end).unwrap_or_default().to_vec();
    columns.push(column_limit(column_after(row, end.saturating_sub(1), cols)));
    columns
}

/// What decides whether a Ctrl+click on `link` follows its file in a tab.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FollowFacts<'a> {
    pub(crate) link: &'a TerminalLink,
    /// The link's files are another computer's.
    pub(crate) remote: bool,
    /// The host follows files for the session the link is of.
    pub(crate) followable: bool,
    /// The client is the desktop app, which has follow tabs.
    pub(crate) desktop: bool,
}

/// Whether a Ctrl+click follows the link in a tab rather than opening it: a
/// remote host's log, named without a line, that the host can follow.
pub(crate) fn click_follows(facts: &FollowFacts<'_>) -> bool {
    facts.remote && facts.followable && facts.desktop && names_a_log(facts.link)
}

/// Whether `link`'s first reading is a path ending in `.log`, `.out` or
/// `.output`, in any case, with no line.
fn names_a_log(link: &TerminalLink) -> bool {
    let first = link
        .candidates
        .first()
        .filter(|_| link.kind == LinkKind::Path && link.line.is_none());
    first.is_some_and(|reading| reading.line.is_none() && is_log(&reading.path))
}

/// Whether `path` ends in one of [`LOG_EXTENSIONS`], in any case.
pub(crate) fn is_log(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            LOG_EXTENSIONS
                .iter()
                .any(|log| extension.eq_ignore_ascii_case(log))
        })
}

/// The extensions of the files a Ctrl+click follows on a remote host.
const LOG_EXTENSIONS: [&str; 3] = ["log", "out", "output"];

/// What the tip over a hovered link of `kind` says, in a terminal or a
/// transcript: a path opens, or with `follows` is followed in a tab, or
/// offers its menu; a URL only opens.
#[must_use]
pub fn tip_text(kind: LinkKind, follows: bool) -> &'static str {
    match kind {
        LinkKind::Path if follows => "Ctrl+click to follow · Ctrl+Shift+click for options",
        LinkKind::Path => "Ctrl+click to open · Ctrl+Shift+click for options",
        LinkKind::Url | LinkKind::Issue => "Ctrl+click to open",
    }
}

/// Every link in one line of text: a single row, or the logical line a group
/// of rows assembles into. A followed run's or subagent's transcript reads
/// each of its lines through it; the terminal reads rows through
/// [`detect_window_links`].
#[must_use]
pub fn detect_links(text: &str) -> Vec<TerminalLink> {
    let chars = chars_len(text);
    detect_segment_links(&[Segment {
        row_index: 0,
        char_offset: 0,
        text: text.to_owned(),
        columns: (0..=chars).map(column_limit).collect(),
        stitched: false,
    }])
}

/// Every link in `rows`, whose text is padded to `cols`.
#[cfg(test)]
#[must_use]
pub fn detect_row_links(rows: &[TerminalRow], cols: usize) -> Vec<TerminalLink> {
    let mut edges = RowEdges::new(rows, cols);
    detect_grouped_links(rows, cols, &mut |at| edges.edge(at))
}

/// Every link in `rows`, as `detect_row_links` finds them, but with each
/// row's box text edge given rather than read from `rows`: `edges[at]` is
/// the edge of row `at`'s box as the caller read it from the rows around
/// the window, `None` where it read none.
#[must_use]
pub fn detect_window_links(
    rows: &[TerminalRow],
    cols: usize,
    edges: &[Option<usize>],
) -> Vec<TerminalLink> {
    detect_grouped_links(rows, cols, &mut |at| edges.get(at).copied().flatten())
}

/// Every link in `rows`. A link that would run across a
/// [`Stitch::Candidate`] break is not one: it rides as the first spaced
/// readings of every link it shares a cell with, so either half opens it.
fn detect_grouped_links(
    rows: &[TerminalRow],
    cols: usize,
    edge_of: &mut dyn FnMut(usize) -> Option<usize>,
) -> Vec<TerminalLink> {
    let (groups, candidates) = group_rows_with(rows, cols, edge_of, false);
    let mut links: Vec<TerminalLink> = groups
        .iter()
        .flat_map(|group| detect_segment_links(group))
        .collect();
    if candidates.is_empty() {
        return links;
    }
    let touches = |reading: &TerminalLink, row: usize| {
        reading
            .segments
            .iter()
            .any(|segment| segment.row == row_index(row))
    };
    let (joined, _) = group_rows_with(rows, cols, edge_of, true);
    let crosses = |reading: &TerminalLink| {
        candidates
            .iter()
            .any(|upper| touches(reading, *upper) && touches(reading, upper + 1))
    };
    // A Markdown link is unambiguous text, so one across a break is a link
    // with no disk check, in place of the links its halves made.
    let (markdown, others): (Vec<TerminalLink>, Vec<TerminalLink>) = joined
        .iter()
        .flat_map(|group| detect_segment_links(group))
        .filter(crosses)
        .partition(|reading| reading.markdown);
    links.retain(|link| !markdown.iter().any(|whole| shares_a_cell(whole, link)));
    let mut stitched: Vec<(usize, TerminalLink)> = Vec::new();
    for mut reading in others {
        reading.spaced = Vec::new();
        for (carrier, link) in links.iter().enumerate() {
            if shares_a_cell(link, &reading) {
                stitched.push((carrier, reading.clone()));
            }
        }
    }
    for (carrier, reading) in stitched.into_iter().rev() {
        if let Some(link) = links.get_mut(carrier) {
            link.spaced.insert(0, reading);
        }
    }
    links.extend(markdown);
    links.sort_by_key(|link| (link.start_row, link.start_column));
    links
}

/// Whether two links take any cell in common.
fn shares_a_cell(a: &TerminalLink, b: &TerminalLink) -> bool {
    a.segments.iter().any(|first| {
        b.segments.iter().any(|second| {
            first.row == second.row
                && first.start_column < second.end_column
                && second.start_column < first.end_column
        })
    })
}

/// The Linear context issue links are read against: the team keys a bare
/// identifier must carry and the workspace its web address is built from.
/// A bare identifier counts only when the host has a key configured and
/// knows its workspace; a `linear.app` issue URL counts whatever the keys.
/// While Linear is off on the host nothing is an issue link: an issue URL
/// is only the web link every URL is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueContext {
    team_keys: Vec<String>,
    workspace: Option<String>,
    enabled: bool,
}

impl Default for IssueContext {
    /// No teams and no workspace, on: an older daemon never says Linear is
    /// off.
    fn default() -> Self {
        Self {
            team_keys: Vec::new(),
            workspace: None,
            enabled: true,
        }
    }
}

impl IssueContext {
    /// The context a host's `LinearContext` describes.
    #[must_use]
    pub fn new(team_keys: &[String], workspace: Option<&str>, key_configured: bool) -> Self {
        let workspace = workspace
            .filter(|workspace| !workspace.is_empty())
            .map(str::to_owned);
        let team_keys = if key_configured && workspace.is_some() {
            team_keys.to_vec()
        } else {
            Vec::new()
        };
        Self {
            team_keys,
            workspace,
            enabled: true,
        }
    }

    /// The workspace's team keys; empty until the host read them.
    #[must_use]
    pub fn team_keys(&self) -> &[String] {
        &self.team_keys
    }

    /// The context with Linear on (`enabled`) or off on its host.
    #[must_use]
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Whether Linear is on on the context's host.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// The web address bare `identifier` opens, when its team is one of the
    /// context's and Linear is on.
    #[must_use]
    pub fn bare_address(&self, identifier: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let key = team_key(identifier)?;
        let workspace = self.workspace.as_deref()?;
        self.team_keys
            .iter()
            .any(|team| team == key)
            .then(|| issue_web_address(workspace, identifier))
    }
}

/// The identifier of issue link `link`, such as `RT-12`: a bare
/// identifier's own text, or the identifier in a `linear.app` issue URL.
/// `None` for a link that is no issue link.
#[must_use]
pub fn issue_identifier(link: &TerminalLink) -> Option<String> {
    if link.kind != LinkKind::Issue {
        return None;
    }
    let text = if is_issue_url(&link.text) {
        issue_url_identifier(&link.text)?
    } else {
        link.text.as_str()
    };
    let end = identifier_at(text, 0)?;
    text.get(..end).map(str::to_owned)
}

/// The web address of issue `identifier` in Linear workspace `workspace`.
#[must_use]
pub fn issue_web_address(workspace: &str, identifier: &str) -> String {
    format!("https://linear.app/{workspace}/issue/{identifier}")
}

/// What a session title's chip names: the title's first bare identifier of
/// one of `context`'s teams outside any URL, and the title with it cut out
/// (see [`title_rest`]). `None` when the title names no such identifier, as
/// with a context of no teams; any further identifier stays in the text.
#[must_use]
pub fn title_issue(title: &str, context: &IssueContext) -> Option<(String, String)> {
    let urls: Vec<std::ops::Range<usize>> = URL_PATTERN
        .find_iter(title)
        .map(|found| found.range())
        .collect();
    let (start, identifier) = bare_identifiers(title).find(|(start, identifier)| {
        context.bare_address(identifier).is_some() && !urls.iter().any(|url| url.contains(start))
    })?;
    let end = start + identifier.len();
    Some((
        identifier.to_owned(),
        title_rest(&title[..start], &title[end..]),
    ))
}

/// The separators that stand between two parts of a title.
const TITLE_SEPARATORS: [char; 6] = [':', '-', '–', '—', '·', '|'];

/// The characters trimmed from either end of a title's rest: the
/// separators, `,` and `;`.
const TITLE_TRIMMED: [char; 8] = [':', '-', '–', '—', '·', '|', ',', ';'];

/// The characters that follow the text before them with no space.
const TIGHT_AFTER: [char; 8] = [':', ',', ';', '.', '?', '!', ')', ']'];

/// The title text left around a cut identifier, `before` it and `after` it,
/// tidied only at the cut: the `[]` or `()` pair that surrounded the
/// identifier dropped, one of two separators meeting at the cut kept, the
/// halves joined by one space or none (before punctuation or a closing
/// bracket, after an opening one), whitespace runs collapsed to one space,
/// and whitespace, separators, `,` and `;` trimmed from the rest's start
/// and end.
fn title_rest(before: &str, after: &str) -> String {
    let (before, after) = unwrap_cut(before.trim_end(), after.trim_start());
    let after = one_separator(before, after);
    let tight = after.starts_with(TIGHT_AFTER) || before.ends_with(['(', '[']);
    let joined = if before.is_empty() || after.is_empty() || tight {
        format!("{before}{after}")
    } else {
        format!("{before} {after}")
    };
    collapse_spaces(&joined)
        .trim_matches(|c: char| c.is_whitespace() || TITLE_TRIMMED.contains(&c))
        .to_owned()
}

/// `after` without its leading separator when `before` ends in one, so the
/// two meeting at the cut leave one.
fn one_separator<'a>(before: &str, after: &'a str) -> &'a str {
    if !before.ends_with(TITLE_SEPARATORS) {
        return after;
    }
    after
        .strip_prefix(TITLE_SEPARATORS)
        .map_or(after, str::trim_start)
}

/// `before` and `after` a cut without the `[]` or `()` pair that held the
/// cut identifier and nothing else, when they had one.
fn unwrap_cut<'a>(before: &'a str, after: &'a str) -> (&'a str, &'a str) {
    for (open, close) in [('[', ']'), ('(', ')')] {
        if let (Some(before), Some(after)) = (before.strip_suffix(open), after.strip_prefix(close))
        {
            return (before.trim_end(), after.trim_start());
        }
    }
    (before, after)
}

/// `text` with each whitespace run one space and none at either end.
fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every Linear issue link in `rows`, grouped into logical lines as
/// [`detect_window_links`] groups them, `edges` as it takes them: each
/// `http(s)://linear.app/{workspace}/issue/{ID}` URL, which opens as
/// written, and each bare identifier of one of `context`'s teams, which opens
/// its web address. The caller merges them with the other links through
/// [`merge_issue_links`].
#[must_use]
pub fn issue_links(
    rows: &[TerminalRow],
    cols: usize,
    edges: &[Option<usize>],
    context: &IssueContext,
) -> Vec<TerminalLink> {
    let (groups, _) = group_rows_with(
        rows,
        cols,
        &mut |at| edges.get(at).copied().flatten(),
        false,
    );
    groups
        .iter()
        .flat_map(|group| issue_segment_links(group, context))
        .collect()
}

/// `detected` with `issues` merged in: a `linear.app` issue URL takes the
/// place of the URL link the detector read it as, and a bare identifier
/// sharing a cell with a detected link, as in `docs/RT-12/notes.md`, is left
/// out, so the longer link keeps its cells.
#[must_use]
pub fn merge_issue_links(
    mut detected: Vec<TerminalLink>,
    issues: Vec<TerminalLink>,
) -> Vec<TerminalLink> {
    let (urls, bare): (Vec<TerminalLink>, Vec<TerminalLink>) = issues
        .into_iter()
        .partition(|issue| issue.text.contains("://"));
    detected.retain(|link| !urls.iter().any(|url| shares_a_cell(url, link)));
    let kept: Vec<TerminalLink> = bare
        .into_iter()
        .filter(|issue| !detected.iter().any(|link| shares_a_cell(link, issue)))
        .collect();
    detected.extend(urls);
    detected.extend(kept);
    detected
}

/// The issue links of one logical line: its `linear.app` issue URLs, then
/// the bare identifiers outside them; none while Linear is off.
fn issue_segment_links(segments: &[Segment], context: &IssueContext) -> Vec<TerminalLink> {
    if !context.is_enabled() {
        return Vec::new();
    }
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    let indices = CharIndices::of(&text);
    let mut links: Vec<TerminalLink> = Vec::new();
    for found in URL_PATTERN.find_iter(&text) {
        let trimmed = trim_link_candidate(found.as_str());
        if is_issue_url(&trimmed) {
            let start_index = indices.at(found.start());
            links.push(build_link(LinkKind::Issue, start_index, &trimmed, segments));
        }
    }
    for (start, identifier) in bare_identifiers(&text) {
        let start_index = indices.at(start);
        let end_index = start_index + chars_len(identifier);
        let Some(address) = context.bare_address(identifier) else {
            continue;
        };
        if overlaps_existing_link(start_index, end_index, &links) {
            continue;
        }
        let mut link = build_link(LinkKind::Issue, start_index, identifier, segments);
        link.target.clone_from(&address);
        link.candidates = vec![TerminalLinkCandidate {
            path: address,
            line: None,
            column: None,
            suffix: None,
        }];
        links.push(link);
    }
    links.sort_by_key(|link| link.start_index);
    links
}

/// The identifier of `url`, a `linear.app` issue URL, such as `RT-12`.
fn issue_url_identifier(url: &str) -> Option<&str> {
    let at = url.find(ISSUE_URL_PATH)? + ISSUE_URL_PATH.len();
    let text = url.get(at..)?;
    text.get(..identifier_at(text, 0)?)
}

/// The text before the workspace in a Linear issue URL.
const ISSUE_URL_HOST: &str = "linear.app/";
/// The text between the workspace and the identifier in a Linear issue URL.
const ISSUE_URL_PATH: &str = "/issue/";

/// Whether `url` is an `http(s)://linear.app/{workspace}/issue/{ID}` address,
/// with anything after the identifier past a `/`, `?` or `#`.
fn is_issue_url(url: &str) -> bool {
    let rest = ["https://", "http://"]
        .iter()
        .filter(|scheme| starts_with_ignore_case(url, scheme))
        .find_map(|scheme| url.get(scheme.len()..));
    let Some(rest) = rest.and_then(|rest| rest.strip_prefix(ISSUE_URL_HOST)) else {
        return false;
    };
    let workspace = rest
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-' || *byte == b'_')
        .count();
    let Some(path) = rest.get(workspace..).filter(|_| workspace > 0) else {
        return false;
    };
    let Some(identifier) = path.strip_prefix(ISSUE_URL_PATH) else {
        return false;
    };
    identifier_at(identifier, 0).is_some_and(|end| {
        identifier
            .get(end..)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(['/', '?', '#']))
    })
}

// The identifier matcher below mirrors `identifiers_in` in
// `crates/daemon/src/linear.rs`, so the client links exactly the identifiers
// the daemon would fetch; the two test lists pin the same look-alikes.

/// The team key of `identifier`, the text before its `-`.
fn team_key(identifier: &str) -> Option<&str> {
    identifier.split_once('-').map(|(key, _)| key)
}

/// Every `KEY-123` in `text` with no word character on either side, with
/// the byte where it starts.
fn bare_identifiers(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut next = 0;
    std::iter::from_fn(move || {
        while next < text.len() {
            let start = next;
            if !word_before(text, start)
                && let Some(end) = identifier_at(text, start)
            {
                next = end;
                return Some((start, &text[start..end]));
            }
            next += text[start..].chars().next().map_or(1, char::len_utf8);
        }
        None
    })
}

/// Where a `KEY-123` that starts at byte `start` ends: an uppercase letter,
/// then uppercase letters and digits, a `-`, at least one digit, and no word
/// character after it.
fn identifier_at(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if !bytes.get(start)?.is_ascii_uppercase() {
        return None;
    }
    let key_end = start
        + bytes[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
            .count();
    if bytes.get(key_end) != Some(&b'-') {
        return None;
    }
    let digits = bytes[key_end + 1..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let end = key_end + 1 + digits;
    (digits > 0 && !word_at(text, end)).then_some(end)
}

/// Whether the character just before byte `at` is a word character.
fn word_before(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(is_word)
}

/// Whether the character at byte `at` is a word character.
fn word_at(text: &str, at: usize) -> bool {
    text[at..].chars().next().is_some_and(is_word)
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Every OSC 8 hyperlink in `rows`: one link per maximal run of consecutive
/// characters on one row carrying the same URI. A run never continues across
/// a row, wrapped or not.
#[must_use]
pub fn hyperlink_links(rows: &[TerminalRow], cols: usize) -> Vec<TerminalLink> {
    let mut links = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let count = row.text.chars().count();
        let mut index = 0;
        while index < count {
            let Some(uri) = row.hyperlinks.get(index).and_then(Option::as_deref) else {
                index += 1;
                continue;
            };
            let start = index;
            while index < count && row.hyperlinks.get(index).and_then(Option::as_deref) == Some(uri)
            {
                index += 1;
            }
            let Some(kind) = hyperlink_kind(uri) else {
                continue;
            };
            links.push(build_hyperlink_link(kind, uri, at, row, start, index, cols));
        }
    }
    links
}

/// What a hyperlink URI points at: `http` and `https` are a URL, `file` a
/// path, and every other scheme is left alone.
fn hyperlink_kind(uri: &str) -> Option<LinkKind> {
    if starts_with_ignore_case(uri, "http://") || starts_with_ignore_case(uri, "https://") {
        Some(LinkKind::Url)
    } else if is_file_uri(uri) {
        Some(LinkKind::Path)
    } else {
        None
    }
}

/// Whether `value` opens with the `file://` scheme.
pub(crate) fn is_file_uri(value: &str) -> bool {
    starts_with_ignore_case(value, "file://")
}

fn starts_with_ignore_case(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// The path a `file:` URI names: the scheme, an optional host and the
/// percent escapes off the front, with the slash a drive-rooted path starts
/// with dropped so Windows reads it as absolute.
///
/// A `localhost` host says the same machine; any other host is a UNC share,
/// whose path takes backslashes.
pub(crate) fn file_uri_path(uri: &str) -> String {
    let rest = uri.get("file://".len()..).unwrap_or(uri);
    // `file://C:/x` puts a drive where the host goes; it names no share.
    if opens_with_root(rest) && !rest.starts_with('/') {
        return percent_decode(rest);
    }
    let (host, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => ("", rest),
    };
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        let path = percent_decode(path).replace('/', "\\");
        return format!("\\\\{host}{path}");
    }
    strip_uri_root(&percent_decode(path))
}

/// `/C:/x` is the drive-rooted path `C:/x`: the leading slash is the URI's
/// separator, not a root.
fn strip_uri_root(path: &str) -> String {
    let bytes = path.as_bytes();
    let drive_rooted = bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || matches!(bytes[3], b'/' | b'\\'));
    if drive_rooted {
        path.get(1..).unwrap_or(path).to_owned()
    } else {
        path.to_owned()
    }
}

/// `%20`-style escapes decoded as bytes, so a multi-byte character spelled as
/// several escapes comes back whole. An escape that is not two hex digits is
/// kept as the text it was.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = bytes.get(index + 1..index + 3).and_then(hex_pair)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_pair(escape: &[u8]) -> Option<u8> {
    let high = char::from(*escape.first()?).to_digit(16)?;
    let low = char::from(*escape.get(1)?).to_digit(16)?;
    u8::try_from(high * 16 + low).ok()
}

/// One hyperlink run as a link: its characters, its URI, and the cells it
/// takes on its row.
fn build_hyperlink_link(
    kind: LinkKind,
    uri: &str,
    at: usize,
    row: &TerminalRow,
    start: usize,
    end: usize,
    cols: usize,
) -> TerminalLink {
    let target = match kind {
        LinkKind::Url | LinkKind::Issue => uri.to_owned(),
        LinkKind::Path => file_uri_path(uri),
    };
    // The run's last cell ends where the next character starts; at the row's
    // end there is no next character, so it reaches the row's width, as the
    // spacer cell behind a trailing wide glyph is never in the row's text.
    let start_column = column_of(row, start, cols);
    let end_column = column_after(row, end.saturating_sub(1), cols);
    TerminalLink {
        kind,
        text: row.text.chars().skip(start).take(end - start).collect(),
        target: target.clone(),
        line: None,
        column: None,
        candidates: vec![TerminalLinkCandidate {
            path: target,
            line: None,
            column: None,
            suffix: None,
        }],
        start_index: start,
        end_index: end,
        start_row: row_index(at),
        start_column,
        end_row: row_index(at),
        end_column,
        segments: vec![LinkSegment {
            row: row_index(at),
            start_column,
            end_column,
        }],
        spaced: Vec::new(),
        hyperlink: true,
        markdown: false,
    }
}

/// The grid columns of a row's left and right border glyphs, when its first
/// and its last non-blank characters are both a border.
#[must_use]
pub fn box_border(row: &TerminalRow, cols: usize) -> Option<(usize, usize)> {
    let glyphs: Vec<(usize, char)> = row
        .text
        .chars()
        .enumerate()
        .filter(|(_, c)| !c.is_whitespace())
        .collect();
    let (left, left_glyph) = *glyphs.first()?;
    let (right, right_glyph) = *glyphs.last()?;
    if left == right {
        return None;
    }
    (is_border(left_glyph) && is_border(right_glyph))
        .then(|| (column_of(row, left, cols), column_of(row, right, cols)))
}

/// The column just past a row's framed content; `None` when it holds none.
fn content_end(row: &TerminalRow, cols: usize) -> Option<usize> {
    let frame = strip_frame(&row.text);
    (!frame.content.is_empty()).then(|| column_after(row, frame.end.saturating_sub(1), cols))
}

/// A run of consecutive rows whose left and right border glyphs sit in the
/// same columns: one box, as far as its rows go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxRun {
    /// The indices of the run's first and last rows.
    pub first: usize,
    pub last: usize,
    /// The column the box's text reaches: the widest content end among its
    /// rows, `None` when every row is blank. A box that caps its text short
    /// of its right border breaks a long path at that cap, not at the border.
    pub edge: Option<usize>,
}

/// The box run `rows[at]` sits in; `None` when `rows[at]` has no border on
/// both sides.
#[must_use]
pub fn box_run(rows: &[TerminalRow], at: usize, cols: usize) -> Option<BoxRun> {
    let border = box_border(rows.get(at)?, cols)?;
    let same = |index: &usize| {
        rows.get(*index)
            .is_some_and(|row| box_border(row, cols) == Some(border))
    };
    let first = (0..at).rev().take_while(same).last().unwrap_or(at);
    let last = (at + 1..rows.len()).take_while(same).last().unwrap_or(at);
    let edge = rows
        .get(first..=last)?
        .iter()
        .filter_map(|row| content_end(row, cols))
        .max();
    Some(BoxRun { first, last, edge })
}

/// How a hard line break joins the row above it to the row below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stitch {
    /// The upper row runs to its wrap column: a link runs on across the
    /// break.
    Join,
    /// The upper row stops short of its right border but reaches its box's
    /// text edge. A box that caps its text breaks a long path there, but a
    /// short row of the box ends there just as well, so a link across the
    /// break is only a reading to confirm on disk.
    Candidate,
}

/// Whether the grid's soft wrap into `row` is the terminal's own: a row
/// that opens with a box frame was drawn by the program, which `ConPTY` can
/// still flag as wrapped when it repaints the program's rows as one run.
fn soft_wrapped(row: &TerminalRow) -> bool {
    row.is_wrapped && strip_frame(&row.text).start == 0
}

/// How `below` continues `above` across a hard line break — a real newline
/// a TUI emitted rather than a soft wrap the grid flagged — if it does.
/// `edge` gives the text edge of the box `above` sits in; it is asked only
/// once every cheaper check passed and `above` falls short of its border.
pub fn stitch(
    above: &TerminalRow,
    below: &TerminalRow,
    cols: usize,
    edge: impl FnOnce() -> Option<usize>,
) -> Option<Stitch> {
    if soft_wrapped(below) {
        return None;
    }
    let a = strip_frame(&above.text);
    let b = strip_frame(&below.text);
    if a.content.is_empty() || b.content.is_empty() {
        return None;
    }
    let tail = a.content.chars().next_back();
    let head = b.content.chars().next();
    if !tail.is_some_and(is_path_continuation) || !head.is_some_and(is_path_continuation) {
        return None;
    }
    // A full row wraps; a row longer than the one above it is not its tail.
    if chars_len(b.content) > chars_len(a.content) {
        return None;
    }
    // A TUI only breaks a row because it ran out of width, so a row that
    // stops well short of its wrap column ended rather than wrapped.
    let content_end = column_after(above, a.end.saturating_sub(1), cols);
    if content_end >= wrap_column(above, cols).saturating_sub(STITCH_TOLERANCE) {
        return Some(if ambiguous_break(below, &a, &b, cols) {
            Stitch::Candidate
        } else {
            Stitch::Join
        });
    }
    let reaches_edge = box_border(above, cols).is_some()
        && edge().is_some_and(|edge| content_end >= edge.saturating_sub(STITCH_TOLERANCE));
    reaches_edge.then_some(Stitch::Candidate)
}

/// Whether `content` opens with a path root: `/`, `\`, `~`, `./`, `../`
/// (or their `\` forms) or a drive (`X:/`, `X:\`, never a scheme's `s://`).
fn opens_with_root(content: &str) -> bool {
    if content.starts_with(['/', '\\', '~'])
        || ["./", ".\\", "../", "..\\"]
            .iter()
            .any(|lead| content.starts_with(lead))
    {
        return true;
    }
    let mut chars = content.chars();
    let (letter, colon, slash) = (chars.next(), chars.next(), chars.next());
    letter.is_some_and(|c| c.is_ascii_alphabetic())
        && colon == Some(':')
        && (slash == Some('\\') || (slash == Some('/') && chars.next() != Some('/')))
}

/// Whether a full upper row's hard break into `below` may as well be a
/// shell's own line end as a TUI breaking one path: `below` opens with a
/// root, or its first word holds no path character and the row stops short
/// of its wrap column. A URL across the break (the upper row's last word and
/// the lower row's first, joined) is never one: a URL has no readings. A
/// `file://` URI `below` opens with is a fresh path, as a root is.
fn ambiguous_break(below: &TerminalRow, a: &Frame<'_>, b: &Frame<'_>, cols: usize) -> bool {
    let tail = a
        .content
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default();
    let word = b
        .content
        .split(char::is_whitespace)
        .next()
        .unwrap_or_default();
    if is_file_uri(word) {
        return true;
    }
    let joined = format!("{tail}{word}");
    if joined.contains("://") || web_address(&joined) {
        return false;
    }
    if opens_with_root(b.content) {
        return true;
    }
    if word.contains(['.', '/', '\\', ':']) {
        return false;
    }
    let content_end = column_after(below, b.end.saturating_sub(1), cols);
    content_end < wrap_column(below, cols).saturating_sub(STITCH_TOLERANCE)
}

/// Whether `below` continues `above` across a hard line break as one link.
#[cfg(test)]
#[must_use]
pub fn can_stitch(above: &TerminalRow, below: &TerminalRow, cols: usize) -> bool {
    stitch(above, below, cols, || None) == Some(Stitch::Join)
}

/// The text edge of each row's box, read from the rows themselves, one box
/// run at a time.
#[cfg(test)]
struct RowEdges<'a> {
    rows: &'a [TerminalRow],
    cols: usize,
    run: Option<BoxRun>,
}

#[cfg(test)]
impl<'a> RowEdges<'a> {
    fn new(rows: &'a [TerminalRow], cols: usize) -> Self {
        Self {
            rows,
            cols,
            run: None,
        }
    }

    /// The text edge of the box `rows[at]` sits in, worked out once per run.
    fn edge(&mut self, at: usize) -> Option<usize> {
        if let Some(run) = self.run.filter(|run| (run.first..=run.last).contains(&at)) {
            return run.edge;
        }
        self.run = box_run(self.rows, at, self.cols);
        self.run.and_then(|run| run.edge)
    }
}

/// Split a row into the content a link can live in and the frame around it.
///
/// The trailing run of frame characters — a box's right border plus the pad
/// spaces past the text — always goes. The leading run only goes when it holds
/// a border glyph, which makes it a box's left edge and its padding; a bare
/// run of spaces is indentation that belongs to the content, and keeping it is
/// what lets an indented row read as a fresh line rather than a continuation.
fn strip_frame(text: &str) -> Frame<'_> {
    let mut end = chars_len(text);
    let mut end_byte = text.len();
    for (byte, c) in text.char_indices().rev() {
        if !is_frame(c) {
            break;
        }
        end_byte = byte;
        end -= 1;
    }
    let mut start = 0;
    let mut start_byte = 0;
    let mut bordered = false;
    for (byte, c) in text.char_indices() {
        if byte >= end_byte || !is_frame(c) {
            break;
        }
        start_byte = byte + c.len_utf8();
        start += 1;
        bordered |= is_border(c);
    }
    if !bordered {
        start = 0;
        start_byte = 0;
    }
    Frame {
        content: &text[start_byte..end_byte],
        start,
        end,
    }
}

/// The column a row would have wrapped at: a box's right border if it has one,
/// otherwise the terminal width.
fn wrap_column(row: &TerminalRow, cols: usize) -> usize {
    let mut index = chars_len(&row.text);
    for c in row.text.chars().rev() {
        index -= 1;
        if !c.is_whitespace() {
            return if is_border(c) {
                column_of(row, index, cols)
            } else {
                cols
            };
        }
    }
    cols
}

/// The number of characters `text` holds.
fn chars_len(text: &str) -> usize {
    text.chars().count()
}

/// A segment's position in its group as a link reports it.
fn row_index(row: usize) -> i32 {
    i32::try_from(row).unwrap_or(i32::MAX)
}

/// The rows of `rows`, grouped into the logical lines a link can span.
#[cfg(test)]
fn group_rows(rows: &[TerminalRow], cols: usize) -> Vec<Vec<Segment>> {
    let mut edges = RowEdges::new(rows, cols);
    group_rows_with(rows, cols, &mut |at| edges.edge(at), false).0
}

/// The rows of `rows`, grouped into the logical lines a link can span, and
/// the index of the upper row of each [`Stitch::Candidate`] break. Such a
/// break joins the rows only when `join_candidates` is set. `edge_of` gives
/// the text edge of row `at`'s box.
fn group_rows_with(
    rows: &[TerminalRow],
    cols: usize,
    edge_of: &mut dyn FnMut(usize) -> Option<usize>,
    join_candidates: bool,
) -> (Vec<Vec<Segment>>, Vec<usize>) {
    let mut groups: Vec<Vec<Segment>> = Vec::new();
    let mut candidates: Vec<usize> = Vec::new();
    let mut current: Vec<Segment> = Vec::new();
    let mut stitches = 0;
    for (index, row) in rows.iter().enumerate() {
        if current.is_empty() {
            current.push(whole_row(index, row, cols));
            stitches = 0;
            continue;
        }
        if soft_wrapped(row) {
            current.push(whole_row(index, row, cols));
            continue;
        }
        let joined = index
            .checked_sub(1)
            .filter(|_| stitches < STITCH_LIMIT)
            .and_then(|above| Some((above, rows.get(above)?)))
            .and_then(|(above, previous)| stitch(previous, row, cols, || edge_of(above)));
        let continues = match joined {
            Some(Stitch::Join) => true,
            Some(Stitch::Candidate) => {
                candidates.push(index - 1);
                join_candidates
            }
            None => false,
        };
        if continues {
            // The row above keeps only its framed content: its border and pad
            // spaces would otherwise land between the halves of the path.
            truncate_to_content(&mut current, rows);
            let framed = strip_frame(&row.text);
            current.push(Segment {
                row_index: index,
                char_offset: framed.start,
                text: framed.content.to_owned(),
                columns: slice_columns(row, framed.start, framed.end, cols),
                stitched: true,
            });
            stitches += 1;
            continue;
        }
        groups.push(std::mem::take(&mut current));
        current = vec![whole_row(index, row, cols)];
        stitches = 0;
    }
    if !current.is_empty() {
        groups.push(current);
    }
    (groups, candidates)
}

fn whole_row(index: usize, row: &TerminalRow, cols: usize) -> Segment {
    Segment {
        row_index: index,
        char_offset: 0,
        text: row.text.clone(),
        columns: row_columns(row, cols),
        stitched: false,
    }
}

/// Cuts the last segment back to the content of its row.
fn truncate_to_content(segments: &mut [Segment], rows: &[TerminalRow]) {
    let Some(last) = segments.last_mut() else {
        return;
    };
    let Some(row) = rows.get(last.row_index) else {
        return;
    };
    let keep = strip_frame(&row.text).end.saturating_sub(last.char_offset);
    if keep < last.chars() {
        last.text = last.text.chars().take(keep).collect();
        last.columns.truncate(keep + 1);
    }
}

fn detect_segment_links(segments: &[Segment]) -> Vec<TerminalLink> {
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect();
    let indices = CharIndices::of(&text);
    let chars: Vec<char> = text.chars().collect();
    // Markdown links go first, so no other pattern links a part of one.
    let mut links = markdown::links(&chars, segments);

    for captures in URL_PATTERN.captures_iter(&text) {
        let Some(found) = captures.get(0) else {
            continue;
        };
        let start_index = indices.at(found.start());
        let trimmed = trim_link_candidate(found.as_str());
        let end_index = start_index + chars_len(&trimmed);
        if trimmed.is_empty() || overlaps_existing_link(start_index, end_index, &links) {
            continue;
        }
        links.push(build_link(LinkKind::Url, start_index, &trimmed, segments));
    }

    for link in file_uri_links(&text, &chars, &indices, segments) {
        if !overlaps_existing_link(link.start_index, link.end_index, &links) {
            links.push(link);
        }
    }

    for captures in PATH_PATTERN.captures_iter(&text) {
        let Some(path) = captures.get(2) else {
            continue;
        };
        let start_index = indices.at(path.start());
        let trimmed = trim_link_candidate(path.as_str());
        let end_index = start_index + chars_len(&trimmed);
        if trimmed.is_empty()
            || overlaps_existing_link(start_index, end_index, &links)
            || is_slash_command_like(&trimmed)
        {
            continue;
        }
        // A host name with a path after it is a web address, whatever files
        // share its name, so a Ctrl+click always opens the browser.
        if web_address(&trimmed) && !stitch_in_host(&trimmed, start_index, segments) {
            links.push(web_link(start_index, &trimmed, segments));
            continue;
        }
        let readings = longer_readings(&chars, start_index, end_index, is_absolute_path(&trimmed));
        let mut link = build_link(LinkKind::Path, start_index, &trimmed, segments);
        link.spaced = readings
            .iter()
            .map(|reading| build_link(LinkKind::Path, start_index, reading, segments))
            .collect();
        links.push(link);
    }

    // A bare name is a link only after an absolute path on the same line that
    // names a folder: that folder is the one the name is read against.
    for captures in BARE_NAME_PATTERN.captures_iter(&text) {
        let Some(name) = captures.get(2) else {
            continue;
        };
        let start_index = indices.at(name.start());
        let trimmed = trim_link_candidate(name.as_str());
        let end_index = start_index + chars_len(&trimmed);
        if !has_letter_extension(&trimmed)
            || overlaps_existing_link(start_index, end_index, &links)
            || !has_base_before(&links, start_index)
        {
            continue;
        }
        links.push(build_link(LinkKind::Path, start_index, &trimmed, segments));
    }

    links.sort_by_key(|link| link.start_index);
    add_absolute_base_readings(&mut links);
    links
}

/// The longer readings of the path at characters `start..end` of `chars`: a
/// path in matching quotes may be the whole quoted text, spaces and all, and an
/// `absolute` one may run on over the words after it; text alone cannot tell
/// either from prose.
fn longer_readings(chars: &[char], start: usize, end: usize, absolute: bool) -> Vec<String> {
    let mut readings: Vec<String> = quoted_text(chars, start)
        .filter(|quoted| chars_len(quoted) > end - start)
        .into_iter()
        .collect();
    if absolute {
        for reading in spaced_readings(chars, start, end) {
            if !readings.contains(&reading) {
                readings.push(reading);
            }
        }
    }
    readings
}

/// Every `file://` URI written in `text`, the logical line `segments`
/// assemble into, as a link to the path it names.
fn file_uri_links(
    text: &str,
    chars: &[char],
    indices: &CharIndices,
    segments: &[Segment],
) -> Vec<TerminalLink> {
    FILE_URI_PATTERN
        .captures_iter(text)
        .filter_map(|captures| {
            let found = captures.get(1)?;
            let trimmed = trim_link_candidate(found.as_str());
            let start_index = indices.at(found.start());
            let end_index = start_index + chars_len(&trimmed);
            let mut link = file_uri_link(start_index, &trimmed, segments)?;
            link.spaced = longer_readings(chars, start_index, end_index, true)
                .iter()
                .filter_map(|reading| file_uri_link(start_index, reading, segments))
                .collect();
            Some(link)
        })
        .collect()
}

/// The link for `file://` URI `uri` at character `start_index`: its text as
/// matched, each reading the path that reading of the URI names. A reading cut
/// inside the scheme, or that names nothing under its root, is dropped, and
/// `None` is a link left with no reading.
fn file_uri_link(start_index: usize, uri: &str, segments: &[Segment]) -> Option<TerminalLink> {
    let mut link = build_link(LinkKind::Path, start_index, uri, segments);
    link.candidates
        .retain(|candidate| is_file_uri(&candidate.path));
    for candidate in &mut link.candidates {
        candidate.path = file_uri_path(&candidate.path);
    }
    link.candidates
        .retain(|candidate| names_a_file(&candidate.path));
    link.target.clone_from(&link.candidates.first()?.path);
    Some(link)
}

/// Whether `path` holds anything but separators.
fn names_a_file(path: &str) -> bool {
    !path.chars().all(is_path_separator)
}

/// The top-level domains a scheme-less `host.tld/...` token may end its host
/// in to be read as a web address. `app` and `dev` are left out: a macOS
/// bundle, a .NET project or a workspace folder ends its name in them.
const WEB_TLDS: &[&str] = &[
    "ai", "au", "be", "biz", "ca", "ch", "cloud", "co", "com", "de", "edu", "es", "eu", "fi", "fr",
    "gg", "gov", "info", "io", "it", "jp", "me", "net", "nl", "no", "org", "page", "pl", "se",
    "site", "so", "tech", "to", "tv", "uk", "us", "xyz",
];

/// File extensions a first component may end in that make it a file name,
/// never a host.
const FILE_EXTENSIONS: &[&str] = &[
    "md", "rs", "py", "js", "ts", "sh", "txt", "log", "json", "toml", "yaml", "yml", "html",
];

/// Whether a path-shaped token is a web address without its scheme: its first
/// component is a host name ending in a known top-level domain (any letters
/// after `www.`), and a `/`, `?` or `#` follows it.
fn web_address(token: &str) -> bool {
    // A drive, `./`, `~` or `\` lead leaves a first component no host label
    // takes, so only the characters a label allows are checked.
    let Some(end) = token.find(['/', '?', '#']) else {
        return false;
    };
    let host = &token[..end];
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|label| host_label(label)) {
        return false;
    }
    let tld = labels[labels.len() - 1].to_ascii_lowercase();
    if FILE_EXTENSIONS.contains(&tld.as_str()) {
        return false;
    }
    if labels[0].eq_ignore_ascii_case("www") {
        return tld.len() >= 2 && tld.bytes().all(|byte| byte.is_ascii_alphabetic());
    }
    WEB_TLDS.contains(&tld.as_str())
}

/// One label of a host name: letters, digits and hyphens, not digits alone.
fn host_label(label: &str) -> bool {
    !label.is_empty()
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !label.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether a hard stitch joins rows inside the host of `token`, which starts
/// at character `start_index`: the upper row's last word may then be glued
/// onto the host, so the token is read as a path. A stitch where the host
/// ends, or after it, leaves the host whole.
fn stitch_in_host(token: &str, start_index: usize, segments: &[Segment]) -> bool {
    let host = token
        .find(['/', '?', '#'])
        .map_or(token, |end| &token[..end]);
    let host_end = start_index + chars_len(host);
    let mut offset = 0;
    segments.iter().any(|segment| {
        let at = offset;
        offset += segment.chars();
        segment.stitched && at > start_index && at < host_end
    })
}

/// The link for web address `token` at character `start_index`: its text as
/// matched, opened as `https://` plus the token, with no other reading.
fn web_link(start_index: usize, token: &str, segments: &[Segment]) -> TerminalLink {
    let mut link = build_link(LinkKind::Url, start_index, token, segments);
    let target = format!("https://{token}");
    for candidate in &mut link.candidates {
        candidate.path.clone_from(&target);
    }
    link.target = target;
    link
}

/// The text between the quote (`'`, `"` or a backtick) just before character
/// `start` of `chars` and
/// the matching quote after it, trimmed as a link is; `None` when no quote
/// leads the path or none closes it.
fn quoted_text(chars: &[char], start: usize) -> Option<String> {
    let quote = *chars.get(start.checked_sub(1)?)?;
    if !matches!(quote, '\'' | '"' | '`') {
        return None;
    }
    let close = start + chars.get(start..)?.iter().position(|c| *c == quote)?;
    let inner: String = chars.get(start..close)?.iter().collect();
    Some(trim_link_candidate(&inner))
}

/// The spaced readings of the path at characters `start..end` of `chars`,
/// longest first: the path run on over each of the next [`SPACED_WORDS`]
/// words, each a single space after the last; a reading may end on any of
/// them, and the caller's disk check is what tells a real path from prose. A
/// double space, a word that starts no word, and any of ``<>"'`|`` end the run;
/// a word is cut at the stop character it holds.
fn spaced_readings(chars: &[char], start: usize, end: usize) -> Vec<String> {
    let mut readings: Vec<String> = Vec::new();
    let mut at = end;
    for _ in 0..SPACED_WORDS {
        if chars.get(at) != Some(&' ') {
            break;
        }
        let word_start = at + 1;
        let mut word_end = word_start;
        while chars
            .get(word_end)
            .is_some_and(|c| !c.is_whitespace() && !ends_spaced_reading(*c))
        {
            word_end += 1;
        }
        if word_end == word_start {
            break;
        }
        let text: String = chars
            .get(start..word_end)
            .unwrap_or_default()
            .iter()
            .collect();
        let reading = trim_reading(&text);
        if chars_len(&reading) > end - start
            && !reading.ends_with(char::is_whitespace)
            && !readings.contains(&reading)
        {
            readings.push(reading);
        }
        if chars.get(word_end).is_some_and(|c| ends_spaced_reading(*c)) {
            break;
        }
        at = word_end;
    }
    readings.reverse();
    readings
}

/// The selection's `text` read as one path, its grid cells from `start` to
/// `end` (line, column; `end` inclusive): a Ctrl+click inside a selection
/// opens what detection could not find. `None` for text over more than one
/// line, a URL, or nothing left once quotes and trailing punctuation go.
#[must_use]
pub fn selection_link(text: &str, start: (i32, usize), end: (i32, usize)) -> Option<TerminalLink> {
    let text = selection_path_text(text)?;
    let position = split_path_position(&trim_reading(&text));
    let mut path = trim_reading(&position.path);
    if is_file_uri(&path) {
        path = Some(file_uri_path(&path)).filter(|path| names_a_file(path))?;
    }
    if path.is_empty() {
        return None;
    }
    let candidate = TerminalLinkCandidate {
        path: path.clone(),
        line: position.line,
        column: position.column,
        suffix: None,
    };
    Some(TerminalLink {
        kind: LinkKind::Path,
        end_index: chars_len(&text),
        text,
        target: path,
        line: position.line,
        column: position.column,
        candidates: vec![candidate],
        start_index: 0,
        start_row: start.0,
        start_column: start.1,
        end_row: end.0,
        end_column: end.1 + 1,
        segments: selection_segments(start, end),
        spaced: Vec::new(),
        hyperlink: false,
        markdown: false,
    })
}

/// Whether a selection from `start` to `end` (inclusive) takes a cell
/// outside `link`, a detected path that is no hyperlink; `false` for any
/// other link, which a selection inside or around it never replaces.
#[must_use]
pub fn selection_reaches_beyond(
    link: &TerminalLink,
    start: (i32, usize),
    end: (i32, usize),
) -> bool {
    if link.kind != LinkKind::Path || link.hyperlink {
        return false;
    }
    start < (link.start_row, link.start_column) || end >= (link.end_row, link.end_column)
}

/// A selection's text with its surrounding whitespace and one pair of
/// matching quotes gone; `None` when it is blank, spans lines or is a URL.
fn selection_path_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains(['\n', '\r']) {
        return None;
    }
    let unquoted = strip_matching_quotes(trimmed).trim();
    let lower = unquoted.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return None;
    }
    Some(unquoted.to_owned())
}

/// `text` without the quote (`'`, `"` or a backtick) it starts with and the
/// same quote it ends on; `text` itself when no such pair surrounds it.
fn strip_matching_quotes(text: &str) -> &str {
    let Some(quote) = text
        .chars()
        .next()
        .filter(|c| matches!(c, '\'' | '"' | '`'))
    else {
        return text;
    };
    text.get(1..)
        .and_then(|rest| rest.strip_suffix(quote))
        .unwrap_or(text)
}

/// One segment per grid line from `start` to `end`: the first from the
/// start column, the last to just past the end column, the rows between
/// whole (their width is not known here).
fn selection_segments(start: (i32, usize), end: (i32, usize)) -> Vec<LinkSegment> {
    (start.0..=end.0)
        .map(|row| LinkSegment {
            row,
            start_column: if row == start.0 { start.1 } else { 0 },
            end_column: if row == end.0 { end.1 + 1 } else { usize::MAX },
        })
        .collect()
}

/// Gives each relative path, and each bare name, that follows an absolute
/// path on the same line one extra first reading: the name joined to the
/// folder of the nearest absolute path before it. Its other readings stay as
/// they are.
fn add_absolute_base_readings(links: &mut [TerminalLink]) {
    for index in 0..links.len() {
        if links[index].kind != LinkKind::Path || is_absolute_path(&links[index].target) {
            continue;
        }
        let Some((folder, separator)) = nearest_base_folder(&links[..index]) else {
            continue;
        };
        let Some(primary) = links[index].candidates.first().cloned() else {
            continue;
        };
        let joined = TerminalLinkCandidate {
            path: format!("{folder}{separator}{}", primary.path),
            line: primary.line,
            column: primary.column,
            suffix: primary.suffix,
        };
        links[index].target.clone_from(&joined.path);
        links[index].line = joined.line;
        links[index].column = joined.column;
        links[index].candidates.insert(0, joined);
    }
}

/// Whether a path link that ends at or before `index` gives a base folder.
fn has_base_before(links: &[TerminalLink], index: usize) -> bool {
    links.iter().any(|link| {
        link.kind == LinkKind::Path
            && link.end_index <= index
            && base_folder(&link.target).is_some()
    })
}

/// The folder of the nearest path link in `links` that gives one, `links`
/// being in line order, and the separator that path uses.
fn nearest_base_folder(links: &[TerminalLink]) -> Option<(String, char)> {
    links
        .iter()
        .rev()
        .filter(|link| link.kind == LinkKind::Path)
        .find_map(|link| base_folder(&link.target))
}

/// Where each character of an assembled line starts, so a byte offset a
/// pattern reports can be turned into the character index the links use.
struct CharIndices {
    offsets: Vec<usize>,
}

impl CharIndices {
    fn of(text: &str) -> Self {
        Self {
            offsets: text.char_indices().map(|(byte, _)| byte).collect(),
        }
    }

    /// The character index at byte offset `byte`.
    fn at(&self, byte: usize) -> usize {
        self.offsets.partition_point(|offset| *offset < byte)
    }
}

fn build_link(
    kind: LinkKind,
    start_index: usize,
    text: &str,
    segments: &[Segment],
) -> TerminalLink {
    let end_index = start_index + chars_len(text);
    let start = locate(segments, start_index);
    let end = locate(segments, end_index.saturating_sub(1));
    // A browser cannot verify a URL the way the filesystem verifies a path, so
    // there is nothing to fall back to: one candidate, always.
    let candidates = if kind == LinkKind::Path {
        build_candidates(text, start_index, end_index, segments)
    } else {
        vec![TerminalLinkCandidate {
            path: text.to_owned(),
            line: None,
            column: None,
            suffix: None,
        }]
    };
    let primary = candidates
        .first()
        .cloned()
        .unwrap_or_else(|| TerminalLinkCandidate {
            path: text.to_owned(),
            line: None,
            column: None,
            suffix: None,
        });
    TerminalLink {
        kind,
        text: text.to_owned(),
        target: primary.path.clone(),
        line: primary.line,
        column: primary.column,
        candidates,
        start_index,
        end_index,
        start_row: row_index(start.row),
        start_column: start.column,
        end_row: row_index(end.row),
        end_column: end.after,
        segments: link_segments(segments, start_index, end_index),
        spaced: Vec::new(),
        hyperlink: false,
        markdown: false,
    }
}

/// The run of cells characters `start_index..end_index` of the assembled
/// line take in each piece they touch. A stitched piece holds only its row's
/// framed content, so the frame never lands in a run.
fn link_segments(segments: &[Segment], start_index: usize, end_index: usize) -> Vec<LinkSegment> {
    let mut runs = Vec::new();
    let mut offset = 0;
    for segment in segments {
        let next = offset + segment.chars();
        let from = start_index.max(offset);
        let to = end_index.min(next);
        if from < to {
            runs.push(LinkSegment {
                row: row_index(segment.row_index),
                start_column: segment.column(from - offset),
                end_column: segment.column_after(to - offset - 1),
            });
        }
        offset = next;
    }
    runs
}

/// The readings of a path, longest first: the whole match, then the match cut
/// back to each hard-stitch boundary inside it, from the last to the first.
fn build_candidates(
    text: &str,
    start_index: usize,
    end_index: usize,
    segments: &[Segment],
) -> Vec<TerminalLinkCandidate> {
    let mut readings: Vec<String> = vec![text.to_owned()];
    let mut boundaries: Vec<usize> = Vec::new();
    let mut offset = 0;
    for segment in segments {
        if segment.stitched && offset > start_index && offset < end_index {
            boundaries.push(offset);
        }
        offset += segment.chars();
    }
    for boundary in boundaries.iter().rev() {
        readings.push(text.chars().take(boundary - start_index).collect());
    }

    let mut candidates: Vec<TerminalLinkCandidate> = Vec::new();
    // Every uncut reading comes before any `?query`/`#fragment` cut, so a
    // file whose name holds the mark wins over the page it might be.
    let uncut = readings.iter().map(|reading| (reading.as_str(), None));
    let cuts = readings
        .iter()
        .filter_map(|reading| without_suffix(reading))
        .map(|(path, suffix)| (path, Some(suffix)));
    for (reading, suffix) in uncut.chain(cuts) {
        if reading.is_empty() {
            continue;
        }
        let mut split = TerminalLinkCandidate {
            suffix: suffix.map(str::to_owned),
            ..split_path_position(reading)
        };
        if split.line.is_none()
            && !is_web_page(Path::new(&split.path))
            && let Some((line, column)) = suffix.and_then(fragment_position)
        {
            split.line = Some(line);
            split.column = column;
        }
        if split.path.is_empty() || candidates.contains(&split) {
            continue;
        }
        candidates.push(split);
    }
    candidates
}

/// `reading` cut at its first `?` or `#` that no `\` follows, and the text cut off (`/` may follow it, as in `#/route`); `None` when
/// there is none, the cut would end on a separator, or either side of it
/// holds the space prose has.
fn without_suffix(reading: &str) -> Option<(&str, &str)> {
    let tail_start = reading.rfind('\\').map_or(0, |slash| slash + 1);
    let mark = tail_start + reading[tail_start..].find(['?', '#'])?;
    let (path, suffix) = reading.split_at(mark);
    let prose = suffix.contains(char::is_whitespace) || path.ends_with(char::is_whitespace);
    (!path.is_empty() && !path.ends_with(['/', '\\']) && !prose).then_some((path, suffix))
}

/// The readings a click on a link with `spaced` readings may open, each with
/// the index of the spaced reading it came from: every reading's first
/// candidate in order, then each one's `?query`/`#fragment` cut in the same
/// order.
#[must_use]
pub fn spaced_candidates(spaced: &[TerminalLink]) -> Vec<(usize, TerminalLinkCandidate)> {
    let first = spaced.iter().enumerate().filter_map(|(index, reading)| {
        reading
            .candidates
            .first()
            .map(|candidate| (index, candidate.clone()))
    });
    let cuts = spaced.iter().enumerate().filter_map(|(index, reading)| {
        reading
            .candidates
            .iter()
            .find(|candidate| candidate.suffix.is_some())
            .map(|candidate| (index, candidate.clone()))
    });
    first.chain(cuts).collect()
}

/// Where `index` falls in the assembled line.
fn locate(segments: &[Segment], index: usize) -> Location {
    let mut offset = 0;
    for segment in segments {
        let next = offset + segment.chars();
        if index < next {
            let inner = index - offset;
            return Location {
                row: segment.row_index,
                column: segment.column(inner),
                after: segment.column_after(inner),
            };
        }
        offset = next;
    }
    match segments.last() {
        Some(last) => Location {
            row: last.row_index,
            column: last.end_column(),
            after: last.end_column(),
        },
        None => Location {
            row: 0,
            column: index,
            after: index + 1,
        },
    }
}

/// Whether a path match reads as a slash command such as `/reload-plugins`
/// rather than a path: it starts with `/`, holds that one `/` and no `\`,
/// has a `-` and no `.`. `/tmp` and `/etc/hosts` stay paths.
pub(crate) fn is_slash_command_like(value: &str) -> bool {
    value.starts_with('/')
        && value.matches('/').count() == 1
        && !value.contains('\\')
        && value.contains('-')
        && !value.contains('.')
}

/// A link found in plain text such as a chat answer's prose or a card's
/// line: its byte range in the text and its kind, a web address or a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextLink {
    pub(crate) range: std::ops::Range<usize>,
    pub(crate) kind: LinkKind,
}

/// The links in plain `text`, in order: each web address when `urls` is
/// set, and each path that names its own root: a POSIX path of two
/// segments or more (`/a/b`), a drive path (`X:\a`, `X:/a`), a `file://` URI
/// naming either, or one from the current folder (`./a`, `../a`). A bare
/// name, a relative `a/b`, a one-segment word such as `/compact` or `/tmp`, a
/// home path (`~/a`, which nothing expands) and a network path are no link.
pub(crate) fn text_links(text: &str, urls: bool) -> Vec<TextLink> {
    let mut web: Vec<TextLink> = Vec::new();
    for found in URL_PATTERN.find_iter(text) {
        let trimmed = trim_link_candidate(found.as_str());
        if !trimmed.is_empty() {
            web.push(TextLink {
                range: found.start()..found.start() + trimmed.len(),
                kind: LinkKind::Url,
            });
        }
    }
    let mut paths = text_file_uris(text);
    paths.retain(|link| {
        !web.iter()
            .any(|url| overlaps_any(std::slice::from_ref(&url.range), &link.range))
    });
    for captures in PATH_PATTERN.captures_iter(text) {
        let Some(found) = captures.get(2) else {
            continue;
        };
        let trimmed = trim_link_candidate(found.as_str());
        let range = found.start()..found.start() + trimmed.len();
        let overlaps =
            |link: &TextLink| link.range.start < range.end && range.start < link.range.end;
        if is_rooted_path(&trimmed) && !web.iter().chain(&paths).any(overlaps) {
            paths.push(TextLink {
                range,
                kind: LinkKind::Path,
            });
        }
    }
    let mut links = if urls { web } else { Vec::new() };
    links.extend(paths);
    links.sort_by_key(|link| link.range.start);
    links
}

/// Each `file://` URI in plain `text` that names a path [`is_rooted_path`]
/// takes, so one naming a network share is no link.
fn text_file_uris(text: &str) -> Vec<TextLink> {
    FILE_URI_PATTERN
        .captures_iter(text)
        .filter_map(|captures| {
            let found = captures.get(1)?;
            let trimmed = trim_link_candidate(found.as_str());
            is_rooted_path(&file_uri_path(&trimmed)).then(|| TextLink {
                range: found.start()..found.start() + trimmed.len(),
                kind: LinkKind::Path,
            })
        })
        .collect()
}

/// Every Linear issue link in plain `text`, in order: each `linear.app` issue
/// URL as the address it is written as, and each bare identifier of one of
/// `context`'s teams as the address it opens; none at all while Linear is
/// off. A URL of any other kind is no link, an identifier a URL covers is no
/// second link, and neither is one between two path separators, which a path
/// or a branch name holds.
pub(crate) fn text_issue_links(
    text: &str,
    context: &IssueContext,
) -> Vec<(Range<usize>, String, String)> {
    if !context.is_enabled() {
        return Vec::new();
    }
    let urls: Vec<Range<usize>> = URL_PATTERN
        .find_iter(text)
        .map(|found| {
            let trimmed = trim_link_candidate(found.as_str());
            found.start()..found.start() + trimmed.len()
        })
        .collect();
    let mut links: Vec<(Range<usize>, String, String)> = urls
        .iter()
        .filter_map(|range| {
            let (identifier, web_url) = issue_url_link(text, range)?;
            Some((range.clone(), identifier, web_url))
        })
        .collect();
    for (start, identifier) in bare_identifiers(text) {
        let range = start..start + identifier.len();
        if in_a_path(text, &range) || overlaps_any(&urls, &range) {
            continue;
        }
        let Some(web_url) = context.bare_address(identifier) else {
            continue;
        };
        links.push((range, identifier.to_owned(), web_url));
    }
    links.sort_by_key(|(range, ..)| range.start);
    links
}

/// `range` of `text` as an issue link, when it is a `linear.app` issue URL:
/// its identifier and the address it is written as.
fn issue_url_link(text: &str, range: &Range<usize>) -> Option<(String, String)> {
    let url = text.get(range.clone())?;
    if !is_issue_url(url) {
        return None;
    }
    let identifier = issue_url_identifier(url)?;
    Some((identifier.to_owned(), url.to_owned()))
}

/// Whether `range` overlaps any of `ranges`.
fn overlaps_any(ranges: &[Range<usize>], range: &Range<usize>) -> bool {
    ranges
        .iter()
        .any(|other| other.start < range.end && range.start < other.end)
}

/// Whether `range` of `text` sits inside a path or a branch name: a `/` or a
/// `\` just before it or just after it.
fn in_a_path(text: &str, range: &Range<usize>) -> bool {
    let before = text
        .get(..range.start)
        .and_then(|rest| rest.chars().next_back());
    let after = text.get(range.end..).and_then(|rest| rest.chars().next());
    before.is_some_and(is_path_separator) || after.is_some_and(is_path_separator)
}

/// Whether `character` separates the parts of a path or a branch name.
fn is_path_separator(character: char) -> bool {
    matches!(character, '/' | '\\')
}

/// Whether `value` is a path [`text_links`] links: a drive or current-folder
/// path with something under its root, or a POSIX path of two segments or
/// more, so a one-segment word (`/compact`, `/tmp`) stays plain.
fn is_rooted_path(value: &str) -> bool {
    let mut chars = value.chars();
    let drive = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('/' | '\\')) if letter.is_ascii_alphabetic()
    );
    let under = |rest: &str| !rest.is_empty() && !rest.starts_with(['/', '\\']);
    if drive {
        return value.get(3..).is_some_and(under);
    }
    if let Some(rest) = ["../", "..\\", "./", ".\\"]
        .iter()
        .find_map(|root| value.strip_prefix(root))
    {
        return under(rest);
    }
    value.strip_prefix('/').is_some_and(|rest| {
        under(rest)
            && rest
                .split(['/', '\\'])
                .filter(|segment| !segment.is_empty())
                .count()
                >= 2
    })
}

/// The match with the punctuation a sentence ends on stripped off it.
fn trim_link_candidate(value: &str) -> String {
    let mut next = value;
    loop {
        if let Some(found) = TRAILING_PUNCTUATION.find(next) {
            next = &next[..found.start()];
            continue;
        }
        if let Some(without_colon) = next.strip_suffix(':')
            && !is_bare_drive(next)
        {
            next = without_colon;
            continue;
        }
        break;
    }
    next.to_owned()
}

/// A spaced or selected reading with the punctuation a sentence ends on
/// stripped off it, as [`trim_link_candidate`] strips it, except that a
/// closing `)` or `]` that closes an opener of its kind in the kept text
/// stays: `C:\Program Files (x86)`.
fn trim_reading(text: &str) -> String {
    let mut kept = text;
    while let Some(last) = kept.chars().next_back() {
        let strip = match last {
            ')' | ']' => !closes_an_opener(kept),
            ',' | '.' | ';' | '!' | '?' | '}' => true,
            ':' => !is_bare_drive(kept),
            _ => false,
        };
        if !strip {
            break;
        }
        kept = &kept[..kept.len() - last.len_utf8()];
    }
    kept.to_owned()
}

/// Whether the `)` or `]` `text` ends on closes an opener of its kind:
/// `text` holds at least as many openers of it as closers.
fn closes_an_opener(text: &str) -> bool {
    let Some(close) = text.chars().next_back() else {
        return false;
    };
    let open = if close == ')' { '(' } else { '[' };
    let count = |wanted: char| text.chars().filter(|c| *c == wanted).count();
    count(open) >= count(close)
}

/// `X:` — a drive a link may name on its own, whose colon is not a separator.
fn is_bare_drive(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.next() == Some(':')
        && chars.next().is_none()
}

/// Whether a bare name's extension, the text after its last dot, holds a
/// letter: `v1.2` and `1.5` are versions, not files.
fn has_letter_extension(value: &str) -> bool {
    let name = value.split(':').next().unwrap_or(value);
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.chars().any(|c| c.is_ascii_alphabetic()))
}

/// Whether a path is absolute on either platform: a drive path, a UNC path, or
/// a POSIX path from the root.
fn is_absolute_path(value: &str) -> bool {
    if value.starts_with('/') || value.starts_with(r"\\") {
        return true;
    }
    let mut chars = value.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(drive), Some(':'), Some('/' | '\\')) if drive.is_ascii_alphabetic()
    )
}

/// The folder an absolute path gives a bare or relative name, and the
/// separator that path uses. A UNC path gives none: a reading joined onto it
/// would be checked against the hosts `open.rs` allows before any lookup. A
/// POSIX path gives none without a separator past its first character, so a
/// slash command names no folder.
fn base_folder(value: &str) -> Option<(String, char)> {
    if !is_absolute_path(value) || value.starts_with(r"\\") {
        return None;
    }
    let (folder, separator) = path_folder(value)?;
    if folder.is_empty() || folder == "/" {
        return None;
    }
    Some((folder, separator))
}

/// The part of `value` before its last `/` or `\`, and that separator.
fn path_folder(value: &str) -> Option<(String, char)> {
    let at = value.rfind(['/', '\\'])?;
    let separator = if value.as_bytes().get(at) == Some(&b'/') {
        '/'
    } else {
        '\\'
    };
    Some((value[..at].to_owned(), separator))
}

/// The path and its `:line:column` suffix, if it has one.
pub(crate) fn split_path_position(value: &str) -> TerminalLinkCandidate {
    let Some(captures) = LINE_COLUMN_SUFFIX.captures(value) else {
        return TerminalLinkCandidate {
            path: value.to_owned(),
            line: None,
            column: None,
            suffix: None,
        };
    };
    TerminalLinkCandidate {
        path: captures
            .get(1)
            .map_or("", |group| group.as_str())
            .to_owned(),
        line: captures
            .get(2)
            .and_then(|group| group.as_str().parse::<u32>().ok()),
        column: captures
            .get(3)
            .and_then(|group| group.as_str().parse::<u32>().ok()),
        suffix: None,
    }
}

fn overlaps_existing_link(start_index: usize, end_index: usize, links: &[TerminalLink]) -> bool {
    links
        .iter()
        .any(|link| start_index < link.end_index && end_index > link.start_index)
}

/// A path link to `path` at `line` and `column`, as a link that came from no
/// grid (a chat answer's file link): one reading, no cells.
#[must_use]
pub(crate) fn path_link(path: &str, line: Option<u32>, column: Option<u32>) -> TerminalLink {
    TerminalLink {
        kind: LinkKind::Path,
        text: path.to_owned(),
        target: path.to_owned(),
        line,
        column,
        candidates: vec![TerminalLinkCandidate {
            path: path.to_owned(),
            line,
            column,
            suffix: None,
        }],
        start_index: 0,
        end_index: 0,
        start_row: 0,
        start_column: 0,
        end_row: 0,
        end_column: 0,
        segments: Vec::new(),
        spaced: Vec::new(),
        hyperlink: false,
        markdown: false,
    }
}

/// The line and column a suffix's `#fragment` names when it is a GitHub-style
/// line fragment: the text after the first `#`, as `L<n>` with an optional
/// `C<n>` column, then optionally `-L<n>` with an optional `C<n>` of its own
/// for a range whose end is ignored. Every number counts from 1. `None` for
/// any other fragment, and for a suffix with no `#`.
#[must_use]
pub(crate) fn fragment_position(suffix: &str) -> Option<(u32, Option<u32>)> {
    let (_, fragment) = suffix.split_once('#')?;
    let (start, end) = match fragment.split_once('-') {
        Some((start, end)) => (start, Some(end)),
        None => (fragment, None),
    };
    let (line, column) = line_with_column(start)?;
    if let Some(end) = end {
        line_with_column(end)?;
    }
    Some((line, column))
}

/// `text` as `L<n>` with an optional `C<n>` after it, both from 1 up.
fn line_with_column(text: &str) -> Option<(u32, Option<u32>)> {
    let digits = text.strip_prefix('L').or_else(|| text.strip_prefix('l'))?;
    let (line, column) = match digits.find(['C', 'c']) {
        Some(at) => (&digits[..at], Some(&digits[at + 1..])),
        None => (digits, None),
    };
    let column = match column {
        Some(column) => Some(positive_number(column)?),
        None => None,
    };
    Some((positive_number(line)?, column))
}

/// The line a link's `#L<digits>` anchor names (`L12` is line 12, and so is
/// `l12`, since a Markdown link's fragment arrives lowercased); `None` for
/// any other anchor, and for line 0, since lines count from 1.
#[must_use]
pub(crate) fn anchor_line(anchor: &str) -> Option<u32> {
    fragment_position(&format!("#{anchor}")).map(|(line, _)| line)
}

/// `text` as a number from 1 up, when it is only ASCII digits.
fn positive_number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|number| *number > 0)
}

/// `path` with a trailing `:<line>` or `:<line>:<column>` (each from 1 up)
/// split off its last component, and the line and column it named; `path`
/// whole, with neither, when it ends in no such suffix.
#[must_use]
pub(crate) fn split_line_suffix(path: &str) -> (&str, Option<u32>, Option<u32>) {
    let names_a_file = |head: &str| !head.is_empty() && !head.ends_with(['/', '\\']);
    let Some((rest, last)) = path.rsplit_once(':') else {
        return (path, None, None);
    };
    let Some(last) = positive_number(last) else {
        return (path, None, None);
    };
    if let Some((head, middle)) = rest.rsplit_once(':')
        && let Some(line) = positive_number(middle)
        && names_a_file(head)
    {
        return (head, Some(line), Some(last));
    }
    if names_a_file(rest) {
        (rest, Some(last), None)
    } else {
        (path, None, None)
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use super::{
        IssueContext, LinkKind, LinkSegment, TerminalLink, TerminalLinkCandidate, TerminalRow,
        can_stitch, detect_links, detect_row_links, group_rows, hyperlink_links, issue_identifier,
        issue_links, issue_web_address, merge_issue_links, spaced_candidates, trim_link_candidate,
        web_address,
    };

    /// A row of `text` padded to `cols`, with each character of `two_column`
    /// taking two columns.
    fn row_with(text: &str, cols: usize, is_wrapped: bool, two_column: &[char]) -> TerminalRow {
        let at = |column: usize| u16::try_from(column).unwrap_or(u16::MAX);
        let mut padded = String::new();
        let mut columns = Vec::new();
        let mut column = 0;
        for c in text.chars() {
            padded.push(c);
            columns.push(at(column));
            column += if two_column.contains(&c) { 2 } else { 1 };
        }
        while column < cols {
            padded.push(' ');
            columns.push(at(column));
            column += 1;
        }
        let hyperlinks = vec![None; padded.chars().count()];
        TerminalRow {
            text: padded,
            columns,
            hyperlinks,
            is_wrapped,
        }
    }

    /// A row of `text` padded to `cols`, one column to a character.
    fn row(text: &str, cols: usize, is_wrapped: bool) -> TerminalRow {
        row_with(text, cols, is_wrapped, &[])
    }

    /// A row of `text` padded to `cols` whose characters in each `(range,
    /// uri)` entry carry that OSC 8 hyperlink.
    fn linked_row(text: &str, cols: usize, linked: &[(Range<usize>, &str)]) -> TerminalRow {
        let mut row = row(text, cols, false);
        let count = row.text.chars().count();
        row.hyperlinks = (0..count)
            .map(|index| {
                linked
                    .iter()
                    .find(|(range, _)| range.contains(&index))
                    .map(|(_, uri)| (*uri).to_owned())
            })
            .collect();
        row
    }

    #[test]
    fn hyperlink_run_becomes_one_url_link() {
        let rows = [linked_row(
            "see click",
            12,
            &[(4..9, "https://example.com")],
        )];

        let links = hyperlink_links(&rows, 12);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Url);
        assert_eq!(links[0].text, "click");
        assert_eq!(links[0].target, "https://example.com");
        assert_eq!(
            links[0].candidates,
            vec![candidate("https://example.com", None, None)]
        );
        assert_eq!(links[0].start_row, 0);
        assert_eq!(links[0].end_row, 0);
        assert_eq!(links[0].start_index, 4);
        assert_eq!(links[0].end_index, 9);
        assert_eq!(links[0].start_column, 4);
        assert_eq!(links[0].end_column, 9);
        assert_eq!(
            links[0].segments,
            vec![LinkSegment {
                row: 0,
                start_column: 4,
                end_column: 9,
            }]
        );
    }

    #[test]
    fn file_hyperlink_becomes_a_path() {
        let rows = [linked_row(
            "ab",
            4,
            &[
                (0..1, "file:///C:/a%20b/x.rs"),
                (1..2, "file://localhost/C:/x"),
            ],
        )];

        let links = hyperlink_links(&rows, 4);

        assert_eq!(links.len(), 2);
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(links[0].target, "C:/a b/x.rs");
        assert_eq!(links[0].line, None);
        assert_eq!(
            links[0].candidates,
            vec![candidate("C:/a b/x.rs", None, None)]
        );
        assert_eq!(links[1].target, "C:/x");
    }

    #[test]
    fn a_plain_text_file_uri_is_a_path_link_to_its_file() {
        for (uri, path) in [
            (
                "file:///X:/dev/airport-life/.tmp/mocks/c172/moving-parts.html",
                "X:/dev/airport-life/.tmp/mocks/c172/moving-parts.html",
            ),
            ("FILE:///C:/a%20b/x.rs", "C:/a b/x.rs"),
            (r"file:///C:\a\x.rs", r"C:\a\x.rs"),
            ("file://localhost/C:/x.rs", "C:/x.rs"),
            ("file://C:/a%20b/x.rs", "C:/a b/x.rs"),
            (r"file://C:\a/x.rs", r"C:\a/x.rs"),
            ("file:///home/u/x.rs", "/home/u/x.rs"),
            ("file://server/share/x.rs", r"\\server\share\x.rs"),
        ] {
            for text in [
                uri.to_owned(),
                format!("open ({uri}), then"),
                format!("at `{uri}`."),
            ] {
                let links = detect_links(&text);
                assert_eq!(links.len(), 1, "{text}: {links:?}");
                assert_eq!(links[0].kind, LinkKind::Path, "{text}");
                assert_eq!(links[0].text, uri, "{text}");
                assert_eq!(links[0].target, path, "{text}");
                assert_eq!(links[0].candidates, [candidate(path, None, None)], "{text}");
                assert!(!links[0].hyperlink, "{text}");
            }
        }
    }

    #[test]
    fn a_file_uri_keeps_its_position_and_its_fragment() {
        let links = detect_links("at file:///X:/a%23b/x.rs:12:3 now");
        assert_eq!(
            links[0].candidates,
            [candidate("X:/a#b/x.rs", Some(12), Some(3))]
        );
        let links = detect_links("open file:///X:/a%23b/x.html#q1 now");
        assert_eq!(
            links[0].candidates,
            [
                candidate("X:/a#b/x.html#q1", None, None),
                cut("X:/a#b/x.html", "#q1"),
            ]
        );
    }

    #[test]
    fn a_file_uri_with_a_space_reads_on_over_the_words_after_it() {
        let links = detect_links("open file:///X:/my docs/x.html");
        assert_eq!(links[0].target, "X:/my");
        assert_eq!(targets(&links[0].spaced), ["X:/my docs/x.html"]);
        let links = detect_links(r#"open "file:///X:/my docs/x.html" now"#);
        assert_eq!(targets(&links[0].spaced), ["X:/my docs/x.html"]);
    }

    #[test]
    fn a_file_uri_wrapped_onto_the_next_row_is_one_link() {
        let rows = [
            row("file:///X:/dev/mocks", 20, false),
            row("/parts.html", 20, true),
        ];
        let links = detect_row_links(&rows, 20);
        assert_eq!(targets(&links), ["X:/dev/mocks/parts.html"]);
        assert_eq!(links[0].segments.len(), 2, "{links:?}");
    }

    #[test]
    fn a_file_uri_broken_inside_its_scheme_has_only_the_whole_reading() {
        let rows = [
            row("open the page at file:/", 23, false),
            row("//X:/dev/x.html", 23, false),
        ];
        let links = detect_row_links(&rows, 23);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [candidate("X:/dev/x.html", None, None)]
        );
    }

    #[test]
    fn a_file_uri_under_a_full_row_is_its_own_link() {
        let rows = [
            row("Open the mock page here", 23, false),
            row("file:///X:/a/page.html", 23, false),
            row("file:///X:/b/page.html", 23, false),
        ];
        let links = detect_row_links(&rows, 23);
        assert_eq!(targets(&links), ["X:/a/page.html", "X:/b/page.html"]);
    }

    #[test]
    fn a_file_uri_that_names_no_file_or_sits_in_another_address_is_no_path_link() {
        for text in [
            "file://",
            "file:///",
            "file://.",
            "see profile://x/y",
            "vscode-file://vscode-app/c/x.js",
        ] {
            assert_eq!(detect_links(text), [], "{text}");
            assert_eq!(super::text_links(text, true), [], "{text} in prose");
        }
        for (text, url) in [
            (
                "https://example.com/?u=file:///C:/x",
                "https://example.com/?u=file:///C:/x",
            ),
            (
                "example.com/open?u=file:///C:/x",
                "https://example.com/open?u=file:///C:/x",
            ),
        ] {
            let links = detect_links(text);
            assert_eq!(links.len(), 1, "{links:?}");
            assert_eq!(links[0].kind, LinkKind::Url, "{text}");
            assert_eq!(links[0].target, url, "{text}");
        }
    }

    #[test]
    fn a_selected_file_uri_reads_as_its_path() {
        let link = super::selection_link("\"file:///X:/my docs/x.rs:4\"", (0, 0), (0, 27));
        assert_eq!(
            link.map(|link| link.candidates),
            Some(vec![candidate("X:/my docs/x.rs", Some(4), None)])
        );
        assert_eq!(super::selection_link("file:///", (0, 0), (0, 7)), None);
    }

    #[test]
    fn wide_glyph_hyperlink_at_row_end_covers_both_cells() {
        let mut row = row_with("        漢", 10, false, &['漢']);
        let last = row.text.chars().count() - 1;
        row.hyperlinks[last] = Some("https://example.com".to_owned());

        let links = hyperlink_links(&[row], 10);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].text, "漢");
        assert_eq!(
            links[0].segments,
            vec![LinkSegment {
                row: 0,
                start_column: 8,
                end_column: 10,
            }],
            "the glyph's two cells, to the row's end"
        );
    }

    #[test]
    fn unc_file_hyperlink_becomes_a_unc_path() {
        let rows = [linked_row("ab", 4, &[(0..1, "file://server/share/x")])];

        let links = hyperlink_links(&rows, 4);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(links[0].target, r"\\server\share\x");
    }

    #[test]
    fn unknown_scheme_hyperlink_is_ignored() {
        let rows = [linked_row("mail", 6, &[(0..4, "mailto:a@b")])];

        assert_eq!(hyperlink_links(&rows, 6), Vec::<TerminalLink>::new());
    }

    #[test]
    fn adjacent_runs_with_different_uris_split() {
        let rows = [linked_row(
            "abcdef",
            8,
            &[(0..3, "https://a.test"), (3..6, "https://b.test")],
        )];

        let links = hyperlink_links(&rows, 8);

        assert_eq!(targets(&links), ["https://a.test", "https://b.test"]);
        assert_eq!(links[1].text, "def");
        assert_eq!(links[1].start_index, 3);
        assert_eq!(links[1].end_index, 6);
        assert_eq!(
            (links[1].start_column, links[1].end_column),
            (3, 6),
            "the second run's columns"
        );
    }

    fn candidate(path: &str, line: Option<u32>, column: Option<u32>) -> TerminalLinkCandidate {
        TerminalLinkCandidate {
            path: path.to_owned(),
            line,
            column,
            suffix: None,
        }
    }

    /// A reading cut off before `suffix`, a `?query` and/or `#fragment`.
    fn cut(path: &str, suffix: &str) -> TerminalLinkCandidate {
        TerminalLinkCandidate {
            suffix: Some(suffix.to_owned()),
            ..candidate(path, None, None)
        }
    }

    /// A reading cut off before `suffix`, whose fragment names `line` and
    /// `column`.
    fn cut_at(path: &str, suffix: &str, line: u32, column: Option<u32>) -> TerminalLinkCandidate {
        TerminalLinkCandidate {
            suffix: Some(suffix.to_owned()),
            ..candidate(path, Some(line), column)
        }
    }

    fn targets(links: &[TerminalLink]) -> Vec<&str> {
        links.iter().map(|link| link.target.as_str()).collect()
    }

    #[test]
    fn a_path_ending_in_a_fragment_also_reads_without_it() {
        let links = detect_links(r"open X:\dir\index.html#q1 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target, r"X:\dir\index.html#q1");
        assert_eq!(
            links[0].candidates,
            [
                candidate(r"X:\dir\index.html#q1", None, None),
                cut(r"X:\dir\index.html", "#q1"),
            ]
        );
    }

    #[test]
    fn a_line_fragment_sets_the_cut_readings_line() {
        let links = detect_links("open src/a.rs#L4C2 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate("src/a.rs#L4C2", None, None),
                cut_at("src/a.rs", "#L4C2", 4, Some(2)),
            ]
        );
    }

    #[test]
    fn a_query_then_line_fragment_sets_the_line() {
        let links = detect_links("open src/a.rs?run=3#L4 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate("src/a.rs?run=3#L4", None, None),
                cut_at("src/a.rs", "?run=3#L4", 4, None),
            ]
        );
    }

    #[test]
    fn a_named_fragment_leaves_the_cut_reading_lineless() {
        let links = detect_links("open src/a.rs#intro now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate("src/a.rs#intro", None, None),
                cut("src/a.rs", "#intro"),
            ]
        );
    }

    #[test]
    fn a_web_pages_line_fragment_sets_no_line() {
        let links = detect_links(r"open X:\dir\timings.html#L4 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate(r"X:\dir\timings.html#L4", None, None),
                cut(r"X:\dir\timings.html", "#L4"),
            ],
            "a page may use the fragment as an id, so it keeps it and takes no line"
        );
    }

    #[test]
    fn a_path_with_a_query_and_fragment_reads_both_ways() {
        let links = detect_links(r"open X:\dir\index.html?a=1&b=2#q1 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target, r"X:\dir\index.html?a=1&b=2#q1");
        assert_eq!(
            links[0].candidates,
            [
                candidate(r"X:\dir\index.html?a=1&b=2#q1", None, None),
                cut(r"X:\dir\index.html", "?a=1&b=2#q1"),
            ]
        );
    }

    #[test]
    fn a_fragment_with_a_slash_is_cut() {
        let links = detect_links(r"open X:\dir\index.html#/route now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate(r"X:\dir\index.html#/route", None, None),
                cut(r"X:\dir\index.html", "#/route"),
            ]
        );
    }

    #[test]
    fn a_query_with_a_slash_is_cut_at_its_start() {
        let links = detect_links(r"open X:\sb\index.html?path=/story/x#q1 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate(r"X:\sb\index.html?path=/story/x#q1", None, None),
                cut(r"X:\sb\index.html", "?path=/story/x#q1"),
            ]
        );
    }

    #[test]
    fn uncut_readings_come_before_every_suffix_cut() {
        let cols = 20;
        let head = "./dd/aa.html#q1/bbbb";
        let rows = [row(head, cols, false), row("cc.html#q2", cols, false)];
        assert!(can_stitch(&rows[0], &rows[1], cols));

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate(&format!("{head}cc.html#q2"), None, None),
                candidate(head, None, None),
                cut("./dd/aa.html", "#q1/bbbbcc.html#q2"),
                cut("./dd/aa.html", "#q1/bbbb"),
            ]
        );
    }

    #[test]
    fn a_fragment_before_prose_is_never_cut_with_the_prose() {
        let links = detect_links(r"See C:\dev\x\docs\testing.md#live-e2e for the steps");
        let cuts: Vec<String> = spaced_candidates(&links[0].spaced)
            .into_iter()
            .filter_map(|(_, candidate)| candidate.suffix)
            .collect();
        assert!(
            cuts.iter()
                .all(|suffix| !suffix.contains(char::is_whitespace)),
            "{cuts:?}"
        );
        assert_eq!(
            links[0].candidates,
            [
                candidate(r"C:\dev\x\docs\testing.md#live-e2e", None, None),
                cut(r"C:\dev\x\docs\testing.md", "#live-e2e"),
            ]
        );
    }

    #[test]
    fn a_reading_never_ends_in_a_space() {
        for text in [r"C:\x\a.txt ?", r"C:\x\a.txt , and"] {
            let links = detect_links(text);
            assert!(
                spaced(&links[0])
                    .iter()
                    .all(|reading| !reading.ends_with(char::is_whitespace)),
                "{text}: {:?}",
                spaced(&links[0])
            );
        }
        let links = detect_links(r"C:\x\notes.md #install");
        assert!(
            spaced_candidates(&links[0].spaced)
                .iter()
                .all(|(_, candidate)| candidate.path != r"C:\x\notes.md "),
            "{:?}",
            spaced_candidates(&links[0].spaced)
        );
    }

    #[test]
    fn a_spaced_path_with_a_fragment_opens_the_page() {
        let links = detect_links(r"open X:\my docs\index.html#q1 now");
        assert_eq!(links[0].target, r"X:\my", "{links:?}");
        assert_eq!(
            spaced_candidates(&links[0].spaced),
            [
                (0, candidate(r"X:\my docs\index.html#q1 now", None, None)),
                (1, candidate(r"X:\my docs\index.html#q1", None, None)),
                (1, cut(r"X:\my docs\index.html", "#q1")),
            ],
            "a spaced reading's cut is offered after every uncut reading"
        );

        let cols = 140;
        let folder = r"X:\dev\rustling-tulip.wt\rt-929\apps\native\tests\ui\fixtures\links\a-long-folder-name-to-wrap\";
        let rows = [
            row(&format!("\u{2502}{:138}\u{2502}", ""), cols, false),
            row(
                &format!("\u{2502}  {:<136}\u{2502}", format!("Read {folder}")),
                cols,
                false,
            ),
            row(
                &format!(
                    "\u{2502}  {:<136}\u{2502}",
                    r"another-folder\page.html#q1 first."
                ),
                cols,
                false,
            ),
            row(&format!("\u{2502}{:138}\u{2502}", ""), cols, false),
        ];
        let links = detect_row_links(&rows, cols);
        assert_eq!(
            spaced_candidates(&links[0].spaced),
            [
                (
                    0,
                    candidate(&format!(r"{folder}another-folder\page.html#q1"), None, None)
                ),
                (0, cut(&format!(r"{folder}another-folder\page.html"), "#q1")),
            ],
            "a box-split reading's cut is offered too"
        );
    }

    #[test]
    fn a_question_mark_ending_a_sentence_is_not_a_query() {
        let links = detect_links(r"see X:\dir\index.html?");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [candidate(r"X:\dir\index.html", None, None)]
        );
    }

    #[test]
    fn a_hash_in_a_folder_name_is_not_cut() {
        let links = detect_links(r"open X:\a#b\file.txt now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [candidate(r"X:\a#b\file.txt", None, None)]
        );
    }

    #[test]
    fn an_explicit_line_wins_over_a_fragment() {
        let links = detect_links("open src/a.rs:12#L4 now");
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].candidates,
            [
                candidate("src/a.rs:12#L4", None, None),
                cut_at("src/a.rs", "#L4", 12, None),
            ]
        );
    }

    #[test]
    fn url_drops_trailing_punctuation() {
        let links = detect_links("see https://example.com/a, ok");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Url);
        assert_eq!(links[0].target, "https://example.com/a");
        assert_eq!(
            links[0].candidates,
            vec![candidate("https://example.com/a", None, None)]
        );
        assert_eq!(links[0].start_row, 0);
        assert_eq!(links[0].end_row, 0);
        assert_eq!(links[0].start_column, links[0].start_index);
        assert_eq!(links[0].end_column, links[0].end_index);
    }

    #[test]
    fn path_with_line_and_column_reference() {
        let links = detect_links("at src/main.rs:42:7 failed");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(links[0].target, "src/main.rs");
        assert_eq!(links[0].line, Some(42));
        assert_eq!(links[0].column, Some(7));
        assert_eq!(
            links[0].candidates,
            vec![candidate("src/main.rs", Some(42), Some(7))]
        );
    }

    #[test]
    fn parenthesised_path_drops_trailing_punctuation() {
        let links = detect_links("(see ./docs/plan.md).");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "./docs/plan.md");
        assert_eq!(links[0].line, None);
        assert_eq!(links[0].column, None);
    }

    #[test]
    fn a_parenthesised_path_before_a_colon_drops_both() {
        let path = r"X:\dev\delve-the-dungeon\.tmp\mocks\combat-intuition-1031\index.html";
        let links = detect_links(&format!("in the mock ({path}): at Combat Intuition 1"));
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, path);
        assert_eq!(links[0].candidates, vec![candidate(path, None, None)]);
        assert_eq!(trim_link_candidate("X:/a.rs:12):"), "X:/a.rs:12");
    }

    #[test]
    fn a_url_in_parentheses_before_a_colon_drops_both() {
        let links = detect_links("see (https://example.com/a):");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "https://example.com/a");
    }

    #[test]
    fn soft_wrap_merges_a_path() {
        let cols = 20;
        let rows = [
            row("See X:/dev/project/l", cols, false),
            row("ong/name/file.ts:12", cols, true),
        ];

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "X:/dev/project/long/name/file.ts");
        assert_eq!(links[0].line, Some(12));
        assert_eq!(links[0].candidates.len(), 1);
        assert_eq!(links[0].start_row, 0);
        assert_eq!(links[0].start_column, 4);
        assert_eq!(links[0].end_row, 1);
        assert_eq!(links[0].end_column, 19);
    }

    #[test]
    fn box_hard_wrap_merges_and_keeps_a_fallback() {
        let cols = 28;
        let rows = [
            row("│ X:/dev/proj/notes-file │", cols, false),
            row("│ le.txt:7:3             │", cols, false),
        ];

        assert!(can_stitch(&rows[0], &rows[1], cols));

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "X:/dev/proj/notes-filele.txt");
        assert_eq!(
            links[0].candidates,
            vec![
                candidate("X:/dev/proj/notes-filele.txt", Some(7), Some(3)),
                candidate("X:/dev/proj/notes-file", None, None),
            ]
        );
        assert_eq!(links[0].start_row, 0);
        assert_eq!(links[0].start_column, 2);
        assert_eq!(links[0].end_row, 1);
        assert_eq!(links[0].end_column, 12);
    }

    #[test]
    fn a_boxed_link_covers_only_its_own_cells() {
        let cols = 28;
        let rows = [
            row("│ X:/dev/proj/notes-file │", cols, false),
            row("│ le.txt:7:3             │", cols, false),
        ];

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        let link = &links[0];
        assert_eq!(
            link.segments,
            vec![
                LinkSegment {
                    row: 0,
                    start_column: 2,
                    end_column: 24,
                },
                LinkSegment {
                    row: 1,
                    start_column: 2,
                    end_column: 12,
                },
            ]
        );
        for (row, col, why) in [
            (0, 0, "the left border"),
            (0, 1, "the left padding"),
            (0, 24, "the right padding"),
            (0, 25, "the right border"),
            (1, 0, "the left border below"),
            (1, 1, "the left padding below"),
            (1, 12, "the padding past the tail"),
        ] {
            assert!(!link.covers(row, col), "{why} is not the link");
        }
        for (row, col) in [(0, 2), (0, 23), (1, 2), (1, 11)] {
            assert!(link.covers(row, col), "row {row}, column {col}");
        }
    }

    #[test]
    fn a_soft_wrapped_link_runs_to_the_row_end() {
        let cols = 20;
        let rows = [
            row("See X:/dev/project/l", cols, false),
            row("ong/name/file.ts:12", cols, true),
        ];

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].segments,
            vec![
                LinkSegment {
                    row: 0,
                    start_column: 4,
                    end_column: 20,
                },
                LinkSegment {
                    row: 1,
                    start_column: 0,
                    end_column: 19,
                },
            ]
        );
    }

    #[test]
    fn short_row_does_not_stitch() {
        let cols = 40;
        let rows = [
            row("Wrote to ./output.txt", cols, false),
            row("done", cols, false),
        ];

        assert!(!can_stitch(&rows[0], &rows[1], cols));

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "./output.txt");
        assert_eq!(links[0].candidates.len(), 1);
    }

    #[test]
    #[expect(clippy::expect_used, reason = "a missing link fails the test")]
    fn a_framed_row_conpty_painted_as_a_soft_wrap_stitches_like_a_hard_break() {
        // ConPTY repaints a dialog's rows as one autowrapped run, so
        // the grid flags each row soft-wrapped even though the program drew its
        // left frame again at the start of each one. The frame on the lower row
        // must not land between the halves of the path.
        let cols = 101;
        let rows = [
            row(
                "  │ DRIVE-376, re-shot with props: a parked car on each side at about 62°, poles and balls at the",
                cols,
                false,
            ),
            row(
                r"  │ edges, one pole and one ball in the centre for comparison. The page in the repo: X:\dev\career-dr",
                cols,
                true,
            ),
            row(
                r"  │ iver.wt\drive-376\career-driver\docs\plans\canvases\drive-376-projection\index.html (the balls",
                cols,
                true,
            ),
            row(
                "  │ read as wide ovals at today's edges and round in the cylindrical lane; the matched lane is too",
                cols,
                true,
            ),
        ];

        let links = detect_row_links(&rows, cols);

        let path = r"X:\dev\career-driver.wt\drive-376\career-driver\docs\plans\canvases\drive-376-projection\index.html";
        let link = links
            .iter()
            .find(|link| link.covers(1, 90))
            .expect("a link under the path's first half");
        assert_eq!(link.target, path);
        assert_eq!(link.candidates[0].path, path);
        assert_eq!(
            link.segments,
            vec![
                LinkSegment {
                    row: 1,
                    start_column: 85,
                    end_column: 101
                },
                LinkSegment {
                    row: 2,
                    start_column: 4,
                    end_column: 87
                },
            ],
            "the lower row's frame is not part of the link"
        );
    }

    #[test]
    fn longer_continuation_does_not_stitch() {
        let cols = 24;
        let rows = [
            row("│ a/b.ts │", cols, false),
            row("│ continuation-here │", cols, false),
        ];

        assert!(!can_stitch(&rows[0], &rows[1], cols));

        let links = detect_row_links(&rows, cols);

        assert_eq!(targets(&links), ["a/b.ts"]);
    }

    #[test]
    fn whitespace_led_continuation_does_not_stitch() {
        let cols = 20;
        let rows = [
            row("Log at /var/log/a.tx", cols, false),
            row("    t-file.log", cols, false),
        ];

        assert!(!can_stitch(&rows[0], &rows[1], cols));

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "/var/log/a.tx");
        assert_eq!(links[0].candidates.len(), 1);
    }

    #[test]
    fn box_edge_stitch_is_offered_as_a_candidate() {
        let cols = 140;
        let rows = [
            row(
                &format!("\u{256D}{}\u{256E}", "\u{2500}".repeat(138)),
                cols,
                false,
            ),
            row(&format!("\u{2502}{:138}\u{2502}", ""), cols, false),
            row(
                &format!(
                    "\u{2502}  {:<136}\u{2502}",
                    r"Read X:\dev\rustling-tulip.wt\rt-929\apps\native\tests\ui\fixtures\links\a-long-folder-name-to-wrap\"
                ),
                cols,
                false,
            ),
            row(
                &format!(
                    "\u{2502}  {:<136}\u{2502}",
                    r"another-folder\the-file.txt first."
                ),
                cols,
                false,
            ),
            row(&format!("\u{2502}{:138}\u{2502}", ""), cols, false),
            row(
                &format!("\u{2570}{}\u{256F}", "\u{2500}".repeat(138)),
                cols,
                false,
            ),
        ];
        assert!(!can_stitch(&rows[2], &rows[3], cols));
        let links = detect_row_links(&rows, cols);
        assert_eq!(
            targets(&links),
            [
                r"X:\dev\rustling-tulip.wt\rt-929\apps\native\tests\ui\fixtures\links\a-long-folder-name-to-wrap\",
                r"another-folder\the-file.txt",
            ],
            "the rows stay two links until the stitched file is found"
        );
        assert_eq!(links[0].spaced.len(), 1, "the stitched reading is offered");
        let stitched = &links[0].spaced[0];
        assert_eq!(
            stitched.target,
            r"X:\dev\rustling-tulip.wt\rt-929\apps\native\tests\ui\fixtures\links\a-long-folder-name-to-wrap\another-folder\the-file.txt"
        );
        assert_eq!(
            stitched.segments,
            vec![
                LinkSegment {
                    row: 2,
                    start_column: 8,
                    end_column: 103,
                },
                LinkSegment {
                    row: 3,
                    start_column: 3,
                    end_column: 30,
                },
            ]
        );
    }

    #[test]
    fn short_rows_in_a_box_do_not_stitch() {
        let cols = 40;
        let rows = [
            row(
                &format!("│ {:<37}│", "apps/native/src/links.rs"),
                cols,
                false,
            ),
            row(
                &format!("│ {:<37}│", "apps/native/src/term.rs"),
                cols,
                false,
            ),
        ];

        let links = detect_row_links(&rows, cols);

        assert_eq!(
            targets(&links),
            ["apps/native/src/links.rs", "apps/native/src/term.rs"]
        );
        assert_eq!((links[0].start_row, links[0].end_row), (0, 0));
        assert_eq!((links[1].start_row, links[1].end_row), (1, 1));
    }

    /// The texts of a link's spaced readings, longest first.
    fn spaced(link: &TerminalLink) -> Vec<&str> {
        link.spaced
            .iter()
            .map(|reading| reading.text.as_str())
            .collect()
    }

    #[test]
    fn spaced_readings_end_on_each_word() {
        let links = detect_links(r"at C:\Program Files\Microsoft Visual Studio\msvs.exe now");

        assert_eq!(links[0].target, r"C:\Program", "the link stays split");
        assert_eq!(
            spaced(&links[0]),
            [
                r"C:\Program Files\Microsoft Visual Studio\msvs.exe now",
                r"C:\Program Files\Microsoft Visual Studio\msvs.exe",
                r"C:\Program Files\Microsoft Visual",
                r"C:\Program Files\Microsoft",
            ]
        );
        let whole = &links[0].spaced[1];
        assert_eq!(
            whole.target,
            r"C:\Program Files\Microsoft Visual Studio\msvs.exe"
        );
        assert_eq!((whole.start_column, whole.end_column), (3, 52));
        assert_eq!(whole.spaced, Vec::<TerminalLink>::new());
    }

    #[test]
    fn spaced_readings_stop_at_double_space_and_quotes() {
        let links = detect_links(r"C:\a b\c  d\e.txt");
        assert_eq!(spaced(&links[0]), [r"C:\a b\c"], "a double space ends it");

        let links = detect_links(r"C:\a b\c|d\e.txt");
        assert_eq!(spaced(&links[0]), [r"C:\a b\c"], "a pipe ends it");

        let links = detect_links(r#"C:\a b"c\d.txt"#);
        assert_eq!(spaced(&links[0]), [r"C:\a b"], "a quote ends it");

        let links = detect_links(r"C:\a b<c\d.txt");
        assert_eq!(spaced(&links[0]), [r"C:\a b"], "an angle bracket ends it");

        let links = detect_links(r"C:\a 1 2 3 4 5 6 7 8\x.txt");
        assert_eq!(
            spaced(&links[0]),
            [
                r"C:\a 1 2 3 4 5 6 7 8\x.txt",
                r"C:\a 1 2 3 4 5 6 7",
                r"C:\a 1 2 3 4 5 6",
                r"C:\a 1 2 3 4 5",
                r"C:\a 1 2 3 4",
                r"C:\a 1 2 3",
                r"C:\a 1 2",
                r"C:\a 1",
            ]
        );

        let links = detect_links(r"C:\a 1 2 3 4 5 6 7 8 9\x.txt");
        assert_eq!(
            spaced(&links[0]),
            [
                r"C:\a 1 2 3 4 5 6 7 8",
                r"C:\a 1 2 3 4 5 6 7",
                r"C:\a 1 2 3 4 5 6",
                r"C:\a 1 2 3 4 5",
                r"C:\a 1 2 3 4",
                r"C:\a 1 2 3",
                r"C:\a 1 2",
                r"C:\a 1",
            ],
            "no more than 8 words"
        );

        let links = detect_links("see src/a.rs and b/c.rs");
        assert!(spaced(&links[0]).is_empty(), "a relative path has none");
    }

    #[test]
    fn spaced_reading_ends_on_a_file_name_with_spaces() {
        let links = detect_links(concat!(
            r"I've made a levelled copy: C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1 (levelled).mp4.",
            " The speech no longer gets quieter as the video goes on.",
        ));

        assert_eq!(links[0].target, r"C:\Users\lefto\Videos\SFO");
        assert_eq!(
            spaced(&links[0]),
            [
                r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1 (levelled).mp4. The speech",
                r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1 (levelled).mp4. The",
                r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1 (levelled).mp4",
                r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1",
                r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft",
                r"C:\Users\lefto\Videos\SFO LCL Fam Video",
                r"C:\Users\lefto\Videos\SFO LCL Fam",
                r"C:\Users\lefto\Videos\SFO LCL",
            ]
        );
    }

    const OWNER_FILE: &str = r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1 (levelled).mp4";

    #[test]
    fn a_selected_path_is_one_link() {
        let link = super::selection_link(OWNER_FILE, (0, 0), (0, 63));
        assert_eq!(
            link.map(|link| (link.kind, link.target, link.hyperlink)),
            Some((LinkKind::Path, OWNER_FILE.to_owned(), false))
        );
    }

    #[test]
    fn a_selected_path_drops_trailing_punctuation_and_spaces() {
        let text = format!("  {OWNER_FILE}. ");
        let link = super::selection_link(&text, (0, 0), (0, 67));
        assert_eq!(link.map(|link| link.target), Some(OWNER_FILE.to_owned()));
    }

    #[test]
    fn a_selected_path_drops_its_quotes() {
        let link = super::selection_link(r#""C:\a b\c.txt""#, (0, 0), (0, 13));
        assert_eq!(
            link.map(|link| link.target),
            Some(r"C:\a b\c.txt".to_owned())
        );
    }

    #[test]
    fn a_selected_path_keeps_its_line_and_column() {
        let link = super::selection_link("`src/a b.rs:12:3`", (0, 0), (0, 16));
        assert_eq!(
            link.map(|link| (link.target, link.line, link.column)),
            Some(("src/a b.rs".to_owned(), Some(12), Some(3)))
        );
    }

    #[test]
    fn a_selected_path_trims_before_its_line_and_column() {
        let at = |text: &str| {
            super::selection_link(text, (0, 0), (0, 10))
                .map(|link| (link.target, link.line, link.column))
        };
        assert_eq!(
            at("src/a.rs:12."),
            Some(("src/a.rs".to_owned(), Some(12), None))
        );
        assert_eq!(
            at("src/a.rs:12)"),
            Some(("src/a.rs".to_owned(), Some(12), None))
        );
        assert_eq!(
            at("src/a.rs:12:3:"),
            Some(("src/a.rs".to_owned(), Some(12), Some(3)))
        );
        assert_eq!(
            at(r"C:\Program Files (x86)"),
            Some((r"C:\Program Files (x86)".to_owned(), None, None))
        );
    }

    /// A link of `kind` taking cells `start` up to `end`, exclusive, on one
    /// or more rows.
    fn spanning(
        kind: LinkKind,
        start: (i32, usize),
        end: (i32, usize),
        hyperlink: bool,
    ) -> Option<TerminalLink> {
        let mut link = super::selection_link("x", start, (end.0, end.1 - 1))?;
        link.kind = kind;
        link.hyperlink = hyperlink;
        Some(link)
    }

    fn reaches(link: Option<TerminalLink>, start: (i32, usize), end: (i32, usize)) -> Option<bool> {
        link.map(|link| super::selection_reaches_beyond(&link, start, end))
    }

    #[test]
    fn a_selection_inside_a_path_does_not_reach_beyond_it() {
        let path = || spanning(LinkKind::Path, (0, 4), (0, 20), false);
        assert_eq!(reaches(path(), (0, 6), (0, 10)), Some(false));
    }

    #[test]
    fn a_selection_of_a_whole_path_does_not_reach_beyond_it() {
        let path = || spanning(LinkKind::Path, (0, 4), (0, 20), false);
        assert_eq!(reaches(path(), (0, 4), (0, 19)), Some(false));
    }

    #[test]
    fn a_selection_starting_before_a_path_reaches_beyond_it() {
        let path = || spanning(LinkKind::Path, (0, 4), (0, 20), false);
        assert_eq!(reaches(path(), (0, 2), (0, 10)), Some(true));
    }

    #[test]
    fn a_selection_ending_after_a_path_reaches_beyond_it() {
        let path = || spanning(LinkKind::Path, (0, 4), (0, 20), false);
        assert_eq!(reaches(path(), (0, 6), (0, 25)), Some(true));
    }

    #[test]
    fn a_selection_ending_on_a_later_row_reaches_beyond_a_path() {
        let path = || spanning(LinkKind::Path, (0, 4), (0, 20), false);
        assert_eq!(reaches(path(), (0, 4), (1, 3)), Some(true));
    }

    #[test]
    fn a_selection_never_reaches_beyond_a_url() {
        let url = spanning(LinkKind::Url, (0, 4), (0, 20), false);
        assert_eq!(reaches(url, (0, 2), (0, 30)), Some(false));
    }

    #[test]
    fn a_selection_never_reaches_beyond_an_issue() {
        let issue = spanning(LinkKind::Issue, (0, 4), (0, 20), false);
        assert_eq!(reaches(issue, (0, 2), (0, 30)), Some(false));
    }

    #[test]
    fn a_selection_never_reaches_beyond_a_hyperlink() {
        let hyperlink = spanning(LinkKind::Path, (0, 4), (0, 20), true);
        assert_eq!(reaches(hyperlink, (0, 2), (0, 30)), Some(false));
    }

    #[test]
    fn a_reading_keeps_a_balanced_closing_bracket() {
        let links = detect_links(r"found MSBuild under C:\Program Files (x86) now");
        assert_eq!(
            spaced(&links[0]),
            [
                r"C:\Program Files (x86) now",
                r"C:\Program Files (x86)",
                r"C:\Program Files",
            ]
        );
        let links = detect_links(r"(see C:\x\a b.txt)");
        assert!(
            spaced(&links[0])
                .iter()
                .all(|reading| !reading.ends_with(')')),
            "{:?}",
            spaced(&links[0])
        );
    }

    #[test]
    fn a_selection_over_two_lines_is_no_link() {
        assert_eq!(super::selection_link("a\nb", (0, 0), (1, 0)), None);
    }

    #[test]
    fn a_blank_selection_is_no_link() {
        assert_eq!(super::selection_link("   ", (0, 0), (0, 2)), None);
    }

    #[test]
    fn a_selected_url_is_no_link() {
        assert_eq!(
            super::selection_link("https://example.com/a b", (0, 0), (0, 22)),
            None
        );
    }

    #[test]
    fn a_selected_path_takes_the_selection_bounds() {
        let link = super::selection_link(r"C:\a b\c.txt", (2, 4), (3, 7));
        assert_eq!(
            link.map(|link| (
                link.start_row,
                link.start_column,
                link.end_row,
                link.end_column
            )),
            Some((2, 4, 3, 8))
        );
    }

    #[test]
    fn quoted_path_with_spaces_is_a_spaced_reading() {
        let links = detect_links(r#"open "C:\Program Files\x.txt" now"#);
        assert_eq!(links[0].target, r"C:\Program", "the link stays split");
        assert_eq!(spaced(&links[0]), [r"C:\Program Files\x.txt"]);
        let quoted = &links[0].spaced[0];
        assert_eq!((quoted.start_column, quoted.end_column), (6, 28));

        let links = detect_links(r"open 'X:\a b\c d.txt', then");
        assert_eq!(links[0].target, r"X:\a");
        assert_eq!(spaced(&links[0]), [r"X:\a b\c d.txt", r"X:\a b\c"]);
    }

    #[test]
    fn quoted_prose_is_not_one_link() {
        let links = detect_links(r#"he said "yes/no questions are fine""#);
        assert_eq!(targets(&links), ["yes/no"]);
        assert_eq!(spaced(&links[0]), ["yes/no questions are fine"]);

        let links = detect_links(r#""src/a.rs:10: expected ';' here""#);
        assert_eq!(targets(&links), ["src/a.rs"]);
        assert_eq!(links[0].text, "src/a.rs:10");
        assert_eq!(spaced(&links[0]), ["src/a.rs:10: expected ';' here"]);

        let links = detect_links("see 'src/a.rs and the user's config");
        assert_eq!(targets(&links), ["src/a.rs"]);
        assert_eq!(spaced(&links[0]), ["src/a.rs and the user"]);
    }

    #[test]
    fn quote_leads_a_path() {
        let links = detect_links(r"'C:\Program Files\nope\x.txt'");
        assert_eq!(links[0].target, r"C:\Program");
        assert_eq!(spaced(&links[0]), [r"C:\Program Files\nope\x.txt"]);

        let links = detect_links(r"'C:\nope\x.txt");
        assert_eq!(targets(&links), [r"C:\nope\x.txt"], "no closing quote");

        let links = detect_links("isn't/wasn't");
        assert_eq!(
            targets(&links),
            Vec::<&str>::new(),
            "a quote inside a word leads nothing"
        );
    }

    #[test]
    fn a_backticked_path_links() {
        let links = detect_links("see `C:\\foo\\bar.md` now");
        assert_eq!(targets(&links), [r"C:\foo\bar.md"]);
        assert_eq!(links[0].kind, LinkKind::Path);
    }

    #[test]
    fn a_backticked_spaced_path_offers_the_whole_path() {
        let links = detect_links("open `C:\\Program Files\\Git\\x.md` now");
        assert_eq!(links[0].target, r"C:\Program");
        assert_eq!(spaced(&links[0]), [r"C:\Program Files\Git\x.md"]);

        let quoted = detect_links("open \"C:\\Program Files\\Git\\x.md\" now");
        assert_eq!(
            spaced(&quoted[0]),
            [r"C:\Program Files\Git\x.md"],
            "the double-quoted form reads the same"
        );
    }

    #[test]
    fn unc_path_is_detected() {
        let links = detect_links(r"\\server\share\file.txt");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(links[0].target, r"\\server\share\file.txt");
        assert_eq!(links[0].line, None);
    }

    #[test]
    fn parent_relative_path_with_line_is_detected() {
        let links = detect_links("../x/y.rs:3");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "../x/y.rs");
        assert_eq!(links[0].line, Some(3));
        assert_eq!(links[0].column, None);
    }

    #[test]
    fn drive_letter_alone_is_not_a_path() {
        assert_eq!(detect_links("X:"), [] as [crate::links::TerminalLink; 0]);
        assert_eq!(trim_link_candidate("X:"), "X:");
        assert_eq!(trim_link_candidate("X:/a:"), "X:/a");
    }

    #[test]
    fn path_overlapping_a_url_is_skipped() {
        let links = detect_links("https://example.com/a(b/c.rs");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Url);
        assert_eq!(links[0].target, "https://example.com/a(b/c.rs");
    }

    #[test]
    fn fifth_hard_stitch_is_refused() {
        let cols = 20;
        let full = "aaaaaaaaaaaaaaaaaaaa";
        let rows = [
            row("X:/dir/aaaaaaaaaaaaa", cols, false),
            row(full, cols, false),
            row(full, cols, false),
            row(full, cols, false),
            row(full, cols, false),
            row("bbbbbbbbbbbbbbbbbbbb", cols, false),
        ];

        assert!(can_stitch(&rows[3], &rows[4], cols));
        assert!(can_stitch(&rows[4], &rows[5], cols));
        let groups = group_rows(&rows, cols);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 5);
        assert_eq!(groups[1].len(), 1);

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].end_row, 4);
        assert_eq!(
            links[0].target,
            format!("X:/dir/{}{}", "a".repeat(13), "a".repeat(80))
        );
    }

    #[test]
    fn a_hard_stitch_glued_onto_a_host_is_no_web_address() {
        let cols = 40;
        let rows = [
            row("The page is published and live now at", cols, false),
            row("claude.ai/public/x", cols, false),
        ];

        assert!(can_stitch(&rows[0], &rows[1], cols));
        let links = detect_row_links(&rows, cols);

        assert_eq!(targets(&links), ["atclaude.ai/public/x"]);
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(
            links[0].candidates,
            vec![
                candidate("atclaude.ai/public/x", None, None),
                candidate("at", None, None),
            ]
        );
    }

    #[test]
    fn a_host_cut_by_a_hard_stitch_stays_a_path() {
        let cols = 20;
        let rows = [
            row("now see the claude.", cols, false),
            row("ai/x", cols, false),
        ];

        assert!(can_stitch(&rows[0], &rows[1], cols));
        let links = detect_row_links(&rows, cols);

        assert_eq!(targets(&links), ["claude.ai/x"]);
        assert_eq!(links[0].kind, LinkKind::Path);
        assert_eq!(
            links[0].candidates,
            vec![
                candidate("claude.ai/x", None, None),
                candidate("claude.", None, None),
            ]
        );
    }

    #[test]
    fn a_stitch_after_the_host_keeps_one_web_address() {
        let cols = 20;
        for wrapped in [true, false] {
            let rows = [
                row("now see claude.ai/pu", cols, false),
                row("blic/x", cols, wrapped),
            ];

            let links = detect_row_links(&rows, cols);

            assert_eq!(links.len(), 1, "wrapped {wrapped}");
            assert_eq!(links[0].kind, LinkKind::Url, "wrapped {wrapped}");
            assert_eq!(links[0].target, "https://claude.ai/public/x");
            assert_eq!(links[0].end_row, 1);
        }
    }

    #[test]
    fn fallbacks_are_ordered_longest_first_with_two_stitches() {
        let cols = 20;
        let head = "./aaaa/bbbb/cccc.ttt";
        let middle = "u".repeat(20);
        let rows = [
            row(head, cols, false),
            row(&middle, cols, false),
            row("vvv.rs:9:2", cols, false),
        ];

        assert!(can_stitch(&rows[0], &rows[1], cols));
        assert!(can_stitch(&rows[1], &rows[2], cols));

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].text, format!("{head}{middle}vvv.rs:9:2"));
        assert_eq!(
            links[0].candidates,
            vec![
                candidate(&format!("{head}{middle}vvv.rs"), Some(9), Some(2)),
                candidate(&format!("{head}{middle}"), None, None),
                candidate(head, None, None),
            ]
        );
    }

    #[test]
    fn cjk_inside_a_path_is_opened_by_its_real_name() {
        let cols = 30;
        let rows = [row_with(
            "C:/Users/田中/notes.txt",
            cols,
            false,
            &['田', '中'],
        )];

        let links = detect_row_links(&rows, cols);

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "C:/Users/田中/notes.txt");
        assert_eq!(links[0].line, None);
        assert_eq!(links[0].start_column, 0);
        assert_eq!(links[0].end_column, 23);
    }

    #[test]
    fn accented_letter_before_a_url_still_detects_it() {
        let links = detect_links("caféhttps://example.com/a");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Url);
        assert_eq!(links[0].target, "https://example.com/a");
        assert_eq!(links[0].start_index, 4);
    }

    #[test]
    fn non_ascii_digits_are_not_a_line_number() {
        let links = detect_links("src/main.rs:4٢");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "src/main.rs:4٢");
        assert_eq!(links[0].line, None);
        assert_eq!(links[0].column, None);
    }

    #[test]
    fn a_bare_name_after_an_absolute_path_reads_against_its_folder() {
        let links = detect_links("see x:/a/b/c.html and d.html");

        assert_eq!(targets(&links), ["x:/a/b/c.html", "x:/a/b/d.html"]);
        assert_eq!(links[1].text, "d.html");
        assert_eq!(
            links[1].candidates,
            vec![
                candidate("x:/a/b/d.html", None, None),
                candidate("d.html", None, None),
            ]
        );
    }

    #[test]
    fn a_bare_name_after_a_backslash_path_joins_with_a_backslash() {
        let links = detect_links(r"x:\a\b\c.html then d.html");

        assert_eq!(targets(&links), [r"x:\a\b\c.html", r"x:\a\b\d.html"]);
        assert_eq!(
            links[1].candidates,
            vec![
                candidate(r"x:\a\b\d.html", None, None),
                candidate("d.html", None, None),
            ]
        );
    }

    #[test]
    fn the_nearest_absolute_path_gives_the_folder() {
        let links = detect_links("x:/a/c.html y:/p/q.txt d.html");

        assert_eq!(
            targets(&links),
            ["x:/a/c.html", "y:/p/q.txt", "y:/p/d.html"]
        );
    }

    #[test]
    fn a_relative_path_after_an_absolute_path_reads_against_its_folder() {
        let links = detect_links("x:/a/b/c.html sub/d.html");

        assert_eq!(targets(&links), ["x:/a/b/c.html", "x:/a/b/sub/d.html"]);
        assert_eq!(
            links[1].candidates,
            vec![
                candidate("x:/a/b/sub/d.html", None, None),
                candidate("sub/d.html", None, None),
            ]
        );
    }

    #[test]
    fn a_bare_name_keeps_its_line_reference() {
        let links = detect_links("x:/a/b/c.html:12 d.html:3");

        assert_eq!(targets(&links), ["x:/a/b/c.html", "x:/a/b/d.html"]);
        assert_eq!(links[1].line, Some(3));
        assert_eq!(
            links[1].candidates,
            vec![
                candidate("x:/a/b/d.html", Some(3), None),
                candidate("d.html", Some(3), None),
            ]
        );
    }

    #[test]
    fn a_posix_path_gives_its_folder() {
        let links = detect_links("/home/u/a.md and d.html");

        assert_eq!(targets(&links), ["/home/u/a.md", "/home/u/d.html"]);
    }

    #[test]
    fn a_bare_name_drops_trailing_punctuation() {
        let links = detect_links("x:/a/b/c.html, d.html.");

        assert_eq!(links[1].text, "d.html");
        assert_eq!(targets(&links), ["x:/a/b/c.html", "x:/a/b/d.html"]);
    }

    #[test]
    fn a_bare_name_without_an_earlier_absolute_path_is_not_a_link() {
        assert_eq!(
            detect_links("d.html alone"),
            [] as [crate::links::TerminalLink; 0]
        );

        let links = detect_links("d.html then x:/a/b/c.html");

        assert_eq!(targets(&links), ["x:/a/b/c.html"]);
    }

    #[test]
    fn version_numbers_are_not_bare_names() {
        let links = detect_links("x:/a/c.html v1.2 1.5");

        assert_eq!(targets(&links), ["x:/a/c.html"]);
    }

    #[test]
    fn a_relative_path_without_an_absolute_one_keeps_its_readings() {
        let links = detect_links("open sub/d.html");

        assert_eq!(links.len(), 1);
        assert_eq!(
            links[0].candidates,
            vec![candidate("sub/d.html", None, None)]
        );
    }

    #[test]
    fn a_unc_path_gives_no_base_folder() {
        let links = detect_links(r"copied \\nas\share\x\a.txt to src/main.rs");

        assert_eq!(targets(&links), [r"\\nas\share\x\a.txt", "src/main.rs"]);
        assert_eq!(
            links[1].candidates,
            vec![candidate("src/main.rs", None, None)]
        );

        let links = detect_links(r"\\nas\share\x\a.txt d.html");

        assert_eq!(targets(&links), [r"\\nas\share\x\a.txt"]);
    }

    #[test]
    fn durations_and_sizes_are_not_bare_names() {
        let links = detect_links("x:/a/lib.rs Finished in 3.21s, 1.2GB, 2.0beta");

        assert_eq!(targets(&links), ["x:/a/lib.rs"]);
    }

    #[test]
    fn a_long_extension_is_not_cut() {
        let links = detect_links("x:/a/b.c README.markdown");

        assert_eq!(targets(&links), ["x:/a/b.c", "x:/a/README.markdown"]);
        assert_eq!(links[1].text, "README.markdown");
        assert_eq!(
            links[1].candidates,
            vec![
                candidate("x:/a/README.markdown", None, None),
                candidate("README.markdown", None, None),
            ]
        );

        let links = detect_links("x:/a/b.c data.abcdefghijk");

        assert_eq!(targets(&links), ["x:/a/b.c"]);
    }

    #[test]
    fn a_slash_command_is_not_an_absolute_path() {
        let links = detect_links("Run /review on main.rs");

        assert_eq!(targets(&links), ["/review"]);

        let links = detect_links("see /home/u/a.md and d.html");

        assert_eq!(targets(&links), ["/home/u/a.md", "/home/u/d.html"]);
    }

    #[test]
    fn a_scheme_less_web_address_is_a_url() {
        for token in [
            "claude.ai/public/artifacts/abc",
            "github.com/leftos/rustling-tulip",
            "www.example.com/docs",
            "example.co.uk/a?b=1",
            "claude.ai/s/abc#x",
        ] {
            let links = detect_links(&format!("open {token} now"));
            let https = format!("https://{token}");

            assert_eq!(links.len(), 1, "{token}");
            assert_eq!(links[0].kind, LinkKind::Url, "{token}");
            assert_eq!(links[0].text, token);
            assert_eq!(links[0].target, https);
            assert_eq!(links[0].candidates, vec![candidate(&https, None, None)]);
            assert_eq!(links[0].spaced, [] as [TerminalLink; 0], "{token}");
        }
    }

    #[test]
    fn a_web_address_drops_trailing_punctuation() {
        let links = detect_links("see claude.ai/public/artifacts/abc.");

        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Url);
        assert_eq!(links[0].text, "claude.ai/public/artifacts/abc");
        assert_eq!(links[0].target, "https://claude.ai/public/artifacts/abc");
    }

    #[test]
    fn path_shaped_tokens_that_name_no_host_stay_paths() {
        for token in [
            "src/main.rs",
            "docs/README.md",
            "./claude.ai/x",
            "../github.com/x",
            "v1.2/notes.txt",
            "notes.md/x",
            "target/release/app.exe",
            "X:/dev/claude.ai/x",
            "/usr/share/x",
            "foo.zz/x",
            "docs.rs/gpui",
            "Code.app/Contents/Resources/app/bin/code",
            "Yamv.App/Program.cs",
            "leftos.dev/src/x",
        ] {
            let links = detect_links(&format!("open {token} now"));

            assert_eq!(links.len(), 1, "{token}");
            assert_eq!(links[0].kind, LinkKind::Path, "{token}");
            assert_eq!(links[0].text, token);
        }
        assert_eq!(detect_links("open claude.ai now"), [] as [TerminalLink; 0]);
    }

    #[test]
    fn web_address_reads_the_first_component_as_a_host() {
        for token in [
            "claude.ai/x",
            "GitHub.COM/x",
            "WWW.Example.zz/x",
            "example.co.uk/a?b=1",
            "my-site.io#top",
            "claude.ai?q",
        ] {
            assert!(web_address(token), "{token}");
        }
        for token in [
            "foo.zz/x",
            "claude.ai",
            "claude.ai\\x",
            "./claude.ai/x",
            "../claude.ai/x",
            "~/claude.ai/x",
            "/claude.ai/x",
            "\\claude.ai/x",
            "X:/claude.ai/x",
            "notes.md/x",
            "docs.rs/gpui",
            "lib.rs/x",
            "Code.app/Contents/x",
            "RustlingTulip.app/PlugIns/x.appex",
            "leftos.dev/src/x",
            "www.notes.json/x",
            "v1.2/x",
            "1.2.3.com/x",
            "src/main.rs",
            "a..com/x",
            "www.example.1a/x",
        ] {
            assert!(!web_address(token), "{token}");
        }
    }

    #[test]
    fn path_link_is_one_path_candidate() {
        let link = super::path_link("logs/app.log", Some(12), Some(3));
        assert_eq!(
            link,
            TerminalLink {
                kind: LinkKind::Path,
                text: "logs/app.log".to_owned(),
                target: "logs/app.log".to_owned(),
                line: Some(12),
                column: Some(3),
                candidates: vec![TerminalLinkCandidate {
                    path: "logs/app.log".to_owned(),
                    line: Some(12),
                    column: Some(3),
                    suffix: None,
                }],
                start_index: 0,
                end_index: 0,
                start_row: 0,
                start_column: 0,
                end_row: 0,
                end_column: 0,
                segments: Vec::new(),
                spaced: Vec::new(),
                hyperlink: false,
                markdown: false,
            }
        );
    }

    #[test]
    fn anchor_line_reads_only_l_numbers() {
        assert_eq!(super::anchor_line("L12"), Some(12));
        assert_eq!(super::anchor_line("l12"), Some(12));
        for anchor in ["L", "l", "L1x", "heading", "L0", ""] {
            assert_eq!(super::anchor_line(anchor), None, "{anchor}");
        }
    }

    #[test]
    fn fragment_position_reads_github_line_fragments() {
        let position = super::fragment_position;
        assert_eq!(position("#L4"), Some((4, None)));
        assert_eq!(position("#l4"), Some((4, None)));
        assert_eq!(position("#L4-L9"), Some((4, None)));
        assert_eq!(position("#L4C2"), Some((4, Some(2))));
        assert_eq!(position("#L4-L9C3"), Some((4, None)));
        assert_eq!(position("?run=3#L4"), Some((4, None)));
        for suffix in ["#section-name", "#", "#L", "#L0", "#Lx"] {
            assert_eq!(position(suffix), None, "{suffix}");
        }
    }

    #[test]
    fn split_line_suffix_reads_a_trailing_line_and_column() {
        let split = super::split_line_suffix;
        assert_eq!(split("src/main.rs:42"), ("src/main.rs", Some(42), None));
        assert_eq!(
            split("src/main.rs:42:5"),
            ("src/main.rs", Some(42), Some(5))
        );
        assert_eq!(split(r"C:\x\a.rs:3"), (r"C:\x\a.rs", Some(3), None));
        for whole in [
            r"C:\x\a.rs",
            "a.rs:0",
            "a.rs:x",
            "a.rs",
            "a.rs:42:0",
            "dir:3/a.rs",
        ] {
            assert_eq!(split(whole), (whole, None, None), "{whole}");
        }
    }

    /// The identifier of the one issue link in a row of `text`.
    fn identifier_of(text: &str) -> Option<String> {
        let cols = text.chars().count() + 4;
        let links = merged(&[row(text, cols, false)], cols, &teams(&["RT"]));
        let link = links.iter().find(|link| link.kind == LinkKind::Issue)?;
        issue_identifier(link)
    }

    #[test]
    fn an_issue_link_names_its_identifier_bare_or_in_its_url() {
        assert_eq!(identifier_of("see RT-12 now").as_deref(), Some("RT-12"));
        assert_eq!(
            identifier_of("see https://linear.app/acme/issue/RT-12/slug now").as_deref(),
            Some("RT-12")
        );
        let url = detect_links("see https://example.com/RT-12 now");
        assert_eq!(url.len(), 1);
        assert_eq!(issue_identifier(&url[0]), None, "a URL is no issue link");
    }

    /// A context of the teams `keys` in workspace `acme`, a key configured.
    fn teams(keys: &[&str]) -> IssueContext {
        let keys: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        IssueContext::new(&keys, Some("acme"), true)
    }

    /// Every link in the rows `rows`, the issue links merged in as the
    /// terminal merges them.
    fn merged(rows: &[TerminalRow], cols: usize, context: &IssueContext) -> Vec<TerminalLink> {
        merge_issue_links(
            detect_row_links(rows, cols),
            issue_links(rows, cols, &[], context),
        )
    }

    /// The issue links in one row of `text`, as their text and the address
    /// they open.
    fn issues_in(text: &str, context: &IssueContext) -> Vec<(String, String)> {
        let cols = text.chars().count() + 4;
        merged(&[row(text, cols, false)], cols, context)
            .into_iter()
            .filter(|link| link.kind == LinkKind::Issue)
            .map(|link| (link.text, link.target))
            .collect()
    }

    fn opens(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(text, target)| ((*text).to_owned(), (*target).to_owned()))
            .collect()
    }

    #[test]
    fn issue_links_match_an_identifier_of_a_listed_team() {
        let context = teams(&["RT", "OPS"]);
        assert_eq!(
            issues_in("see RT-12 now", &context),
            opens(&[("RT-12", "https://linear.app/acme/issue/RT-12")])
        );
        assert_eq!(
            issues_in("RT-1", &context),
            opens(&[("RT-1", "https://linear.app/acme/issue/RT-1")])
        );
        assert_eq!(
            issues_in("see RT-1, OPS-22.", &context),
            opens(&[
                ("RT-1", "https://linear.app/acme/issue/RT-1"),
                ("OPS-22", "https://linear.app/acme/issue/OPS-22"),
            ])
        );
        let cols = 16;
        let cells: Vec<Vec<LinkSegment>> =
            merged(&[row("see RT-12 now", cols, false)], cols, &context)
                .into_iter()
                .filter(|link| link.kind == LinkKind::Issue)
                .map(|link| link.segments)
                .collect();
        assert_eq!(
            cells,
            [vec![LinkSegment {
                row: 0,
                start_column: 4,
                end_column: 9
            }]]
        );
    }

    #[test]
    fn issue_links_skip_an_identifier_of_an_unlisted_team() {
        assert_eq!(issues_in("see XY-12 now", &teams(&["RT"])), []);
    }

    #[test]
    fn issue_links_skip_the_daemons_look_alikes() {
        let context = teams(&["RT", "OPS"]);
        for text in [
            "UTF-8", "SHA-256", "ISO-8601", "ABC-1", "XRT-1", "RT-1X", "rt-1", "RT-", "_RT-1",
            "RT-12a", "xRT-12",
        ] {
            assert_eq!(issues_in(text, &context), [], "{text} must not match");
        }
        assert_eq!(issues_in("RT-1", &teams(&[])), [], "no team keys");
    }

    #[test]
    fn issue_links_take_a_linear_issue_url_whatever_the_context() {
        let none = IssueContext::default();
        for url in [
            "https://linear.app/acme/issue/RT-12/some-title",
            "https://linear.app/acme/issue/RT-12",
        ] {
            assert_eq!(
                issues_in(&format!("see {url} now"), &none),
                opens(&[(url, url)])
            );
            let cols = url.len() + 8;
            let links = merged(&[row(&format!("see {url} now"), cols, false)], cols, &none);
            assert_eq!(links.len(), 1, "the URL is an issue link, not a URL too");
        }
        assert_eq!(
            issues_in("(https://linear.app/acme/issue/ABC-12)", &teams(&["RT"])),
            opens(&[(
                "https://linear.app/acme/issue/ABC-12",
                "https://linear.app/acme/issue/ABC-12"
            )]),
            "a URL counts whatever its key"
        );
        for plain in [
            "https://linear.app/acme/project/ABC-1",
            "linear.app/acme/issue/RT-12",
            "https://notlinear.app/acme/issue/RT-12",
        ] {
            assert_eq!(issues_in(plain, &none), [], "{plain} is no issue link");
        }
    }

    #[test]
    fn issue_links_need_a_workspace_and_a_key_for_a_bare_identifier() {
        let keys = vec!["RT".to_owned()];
        let no_workspace = IssueContext::new(&keys, None, true);
        assert_eq!(issues_in("see RT-12 now", &no_workspace), []);
        let no_key = IssueContext::new(&keys, Some("acme"), false);
        assert_eq!(issues_in("see RT-12 now", &no_key), []);
    }

    #[test]
    fn a_disabled_context_reads_no_issue_link() {
        let url = "https://linear.app/x/issue/RT-1";
        let on = teams(&["RT"]);
        assert!(on.is_enabled());
        assert!(IssueContext::default().is_enabled(), "on by default");
        assert_eq!(
            issues_in("see RT-1 now", &on),
            opens(&[("RT-1", "https://linear.app/acme/issue/RT-1")])
        );
        assert_eq!(issues_in(&format!("see {url} now"), &on).len(), 1);

        let off = teams(&["RT"]).with_enabled(false);
        assert!(!off.is_enabled());
        assert_eq!(issues_in("see RT-1 now", &off), [], "bare is plain text");
        assert_eq!(issues_in(&format!("see {url} now"), &off), []);
        let text = format!("see {url}");
        let cols = text.chars().count() + 4;
        let kinds: Vec<LinkKind> = merged(&[row(&text, cols, false)], cols, &off)
            .into_iter()
            .map(|link| link.kind)
            .collect();
        assert_eq!(kinds, [LinkKind::Url], "only the ordinary web link");
        assert_eq!(
            crate::links::title_issue("RT-1 x", &off),
            None,
            "and no title chip"
        );
    }

    #[test]
    fn issue_links_open_the_identifiers_web_address() {
        assert_eq!(
            issue_web_address("acme", "RT-12"),
            "https://linear.app/acme/issue/RT-12"
        );
    }

    #[test]
    fn issue_links_leave_a_path_holding_an_identifier_a_path() {
        let context = teams(&["RT"]);
        let cols = 24;
        let links = merged(&[row("see docs/RT-12/x.md", cols, false)], cols, &context);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].kind, LinkKind::Path);
    }

    #[test]
    fn issue_links_join_an_identifier_wrapped_across_rows() {
        let context = teams(&["RT"]);
        let rows = [row("see RT-", 7, false), row("12 ok", 7, true)];
        let links = merged(&rows, 7, &context);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].text, "RT-12");
        assert_eq!(
            links[0].segments,
            [
                LinkSegment {
                    row: 0,
                    start_column: 4,
                    end_column: 7
                },
                LinkSegment {
                    row: 1,
                    start_column: 0,
                    end_column: 2
                },
            ]
        );
    }
}

#[cfg(test)]
mod follow_tests {
    use super::{FollowFacts, click_follows, detect_links, path_link, tip_text};

    /// Whether a click on `path` at `line` follows it, on a remote host that
    /// follows files.
    fn follows(path: &str, line: Option<u32>) -> bool {
        click_follows(&FollowFacts {
            link: &path_link(path, line, None),
            remote: true,
            followable: true,
            desktop: true,
        })
    }

    #[test]
    fn a_click_follows_a_log_an_out_and_an_output_file_in_any_case() {
        for path in ["logs/build.log", "build.OUT", "/tmp/task.output", "a.Log"] {
            assert!(follows(path, None), "{path}");
        }
    }

    #[test]
    fn a_click_follows_no_other_file() {
        for path in [
            "notes.txt",
            "build.log.gz",
            "build",
            "logs.log/a",
            "log",
            ".log",
        ] {
            assert!(!follows(path, None), "{path}");
        }
    }

    #[test]
    fn a_click_follows_no_log_at_a_line() {
        assert!(!follows("build.log", Some(12)));
        let link = &detect_links("see logs/build.log:12")[0];
        assert!(!click_follows(&FollowFacts {
            link,
            remote: true,
            followable: true,
            desktop: true,
        }));
    }

    #[test]
    fn a_click_follows_no_web_address_ending_in_log() {
        let link = &detect_links("see https://example.com/build.log")[0];
        assert!(!click_follows(&FollowFacts {
            link,
            remote: true,
            followable: true,
            desktop: true,
        }));
    }

    #[test]
    fn a_click_follows_a_log_only_with_every_fact() {
        let link = path_link("build.log", None, None);
        let all = FollowFacts {
            link: &link,
            remote: true,
            followable: true,
            desktop: true,
        };
        assert!(click_follows(&all));
        let here = FollowFacts {
            remote: false,
            ..all
        };
        assert!(!click_follows(&here), "a file of This PC");
        let unfollowable = FollowFacts {
            followable: false,
            ..all
        };
        assert!(!click_follows(&unfollowable), "no session or no file_tail");
        let phone = FollowFacts {
            desktop: false,
            ..all
        };
        assert!(!click_follows(&phone), "the phone has no follow tabs");
    }

    #[test]
    fn only_a_path_link_tips_a_follow() {
        use super::LinkKind;
        assert_eq!(
            tip_text(LinkKind::Path, true),
            "Ctrl+click to follow · Ctrl+Shift+click for options"
        );
        assert_eq!(tip_text(LinkKind::Url, true), "Ctrl+click to open");
    }
}

#[cfg(test)]
mod title_tests {
    use super::{IssueContext, LinkKind, detect_links, title_issue};

    /// The context of a host with a key whose workspace `acme` has team `RT`.
    fn rt() -> IssueContext {
        IssueContext::new(&["RT".to_owned()], Some("acme"), true)
    }

    fn split(title: &str) -> Option<(String, String)> {
        title_issue(title, &rt())
    }

    fn chip(identifier: &str, rest: &str) -> (String, String) {
        (identifier.to_owned(), rest.to_owned())
    }

    #[test]
    fn a_leading_identifier_leads_the_rest() {
        assert_eq!(
            split("RT-139 hover card"),
            Some(chip("RT-139", "hover card"))
        );
    }

    #[test]
    fn a_bracketed_identifier_leaves_no_empty_brackets() {
        assert_eq!(split("[RT-12] Fix login"), Some(chip("RT-12", "Fix login")));
        assert_eq!(split("Fix login (RT-12)"), Some(chip("RT-12", "Fix login")));
    }

    #[test]
    fn a_separator_after_the_identifier_is_trimmed() {
        assert_eq!(split("RT-12: Fix login"), Some(chip("RT-12", "Fix login")));
    }

    #[test]
    fn only_the_first_identifier_is_cut_and_spaces_collapse() {
        assert_eq!(
            split("Fix RT-12 and RT-13"),
            Some(chip("RT-12", "Fix and RT-13"))
        );
    }

    #[test]
    fn text_away_from_the_cut_is_left_as_written() {
        assert_eq!(
            split("Fix render() crash RT-140"),
            Some(chip("RT-140", "Fix render() crash"))
        );
        assert_eq!(split("a : b RT-1"), Some(chip("RT-1", "a : b")));
    }

    #[test]
    fn a_comma_after_the_cut_joins_the_text_before_it() {
        assert_eq!(
            split("Fix RT-12, then ship"),
            Some(chip("RT-12", "Fix, then ship"))
        );
    }

    #[test]
    fn punctuation_at_the_cut_joins_or_is_trimmed() {
        for (title, rest) in [
            ("RT-12, fix login", "fix login"),
            ("RT-12; fix", "fix"),
            ("Fix login, RT-12", "Fix login"),
            ("Work on RT-12.", "Work on."),
            ("What about RT-12?", "What about?"),
            ("Fix (see RT-12)", "Fix (see)"),
        ] {
            assert_eq!(split(title), Some(chip("RT-12", rest)), "{title}");
        }
    }

    #[test]
    fn separators_meeting_at_the_cut_keep_one() {
        assert_eq!(
            split("Fix – RT-12 – later"),
            Some(chip("RT-12", "Fix – later"))
        );
    }

    #[test]
    fn a_title_of_only_the_identifier_has_no_rest() {
        assert_eq!(split("RT-12"), Some(chip("RT-12", "")));
    }

    #[test]
    fn an_identifier_of_another_team_is_no_chip() {
        assert_eq!(split("XYZ-12 thing"), None);
    }

    #[test]
    fn an_identifier_inside_an_issue_url_is_no_chip() {
        assert_eq!(split("see https://linear.app/acme/issue/RT-12/x"), None);
    }

    #[test]
    fn a_context_of_no_teams_draws_no_chip() {
        let none = IssueContext::new(&[], Some("acme"), true);
        let no_key = IssueContext::new(&["RT".to_owned()], Some("acme"), false);
        for context in [IssueContext::default(), none, no_key] {
            for title in ["RT-139 hover card", "[RT-12] Fix login", "RT-12"] {
                assert_eq!(title_issue(title, &context), None, "{title}");
            }
        }
    }

    #[test]
    fn a_slash_command_is_no_link() {
        for name in ["/reload-plugins", "/code-review", "/plan-doc-hygiene"] {
            for text in [
                name.to_owned(),
                format!("run {name} now"),
                format!("({name})"),
                format!("{name}."),
                format!("{name}:"),
            ] {
                assert_eq!(detect_links(&text), [], "{text} names a skill, not a path");
                assert_eq!(super::text_links(&text, true), [], "{text} in prose");
            }
        }
    }

    #[test]
    fn a_top_level_path_still_links() {
        for path in [
            "/tmp",
            "/usr",
            "/etc/hosts",
            r"C:\x",
            "X:/a/b",
            "/my-dir/file",
            "/a-b.txt",
        ] {
            let text = format!("see {path} now");
            let links = detect_links(&text);
            assert_eq!(links.len(), 1, "{text}: {links:?}");
            assert_eq!(links[0].kind, LinkKind::Path, "{text}");
            assert_eq!(links[0].text, path, "{text}");
        }
    }

    /// The text each of [`super::text_links`]'s links in `text` covers, with
    /// its kind.
    fn text_links_in(text: &str, urls: bool) -> Vec<(&str, LinkKind)> {
        super::text_links(text, urls)
            .into_iter()
            .map(|link| (&text[link.range], link.kind))
            .collect()
    }

    #[test]
    fn text_links_find_rooted_paths() {
        for path in [
            "/etc/hosts",
            "/a/b",
            r"C:\x",
            r"X:\a",
            "X:/a",
            "X:/a/b",
            r"X:\dev\city-life.wt\city-142-ui-mocks\.tmp\mocks\screens\index.html",
            "./x",
            "../x",
            r"..\x\y.rs",
        ] {
            let text = format!("Open {path}, then look.");
            assert_eq!(
                text_links_in(&text, false),
                [(path, LinkKind::Path)],
                "{text}"
            );
            assert_eq!(
                text_links_in(path, false),
                [(path, LinkKind::Path)],
                "{path} alone"
            );
        }
    }

    #[test]
    fn text_links_find_a_file_uri_that_names_a_rooted_path() {
        for uri in ["file:///X:/a%20b/x.html", "file:///home/u/x.rs"] {
            let text = format!("Open {uri}, then look.");
            assert_eq!(
                text_links_in(&text, false),
                [(uri, LinkKind::Path)],
                "{uri}"
            );
        }
        assert_eq!(text_links_in("see file://server/share/x", true), []);
    }

    #[test]
    fn text_links_leave_names_relative_paths_and_roots_alone() {
        for text in [
            "notes.md",
            "src/main.rs",
            "and/or",
            "either / or",
            "~/",
            "./",
            r"\\host\share\x",
            "//host/x",
            "/reload-plugins",
        ] {
            assert_eq!(text_links_in(text, true), [], "{text}");
        }
    }

    #[test]
    fn text_links_leave_home_paths_and_single_segment_words_alone() {
        for word in ["~/x", r"~\x", "/compact", "/clear", "/model", "/tmp"] {
            let text = format!("Run {word} now.");
            assert_eq!(text_links_in(&text, true), [], "{text}");
            assert_eq!(text_links_in(word, true), [], "{word} alone");
        }
    }

    #[test]
    fn the_terminal_still_links_top_level_paths_but_not_slash_commands() {
        for path in ["/tmp", "/etc/hosts"] {
            let links = detect_links(&format!("see {path} now"));
            assert_eq!(links.len(), 1, "{path}: {links:?}");
            assert_eq!(links[0].text, path, "{path}");
        }
        assert_eq!(detect_links("run /reload-plugins now"), []);
    }

    #[test]
    fn text_links_find_web_addresses_only_when_asked() {
        let text = "See https://example.com/a/b. and /tmp/x";
        assert_eq!(
            text_links_in(text, true),
            [
                ("https://example.com/a/b", LinkKind::Url),
                ("/tmp/x", LinkKind::Path)
            ]
        );
        assert_eq!(text_links_in(text, false), [("/tmp/x", LinkKind::Path)]);
    }

    /// A host's context with Linear on, its team `RT` and workspace `ws`
    /// known.
    fn issue_context() -> super::IssueContext {
        super::IssueContext::new(&["RT".to_owned()], Some("ws"), true)
    }

    /// The text each of [`super::text_issue_links`]'s links in `text` covers,
    /// with its identifier and its web address.
    fn issue_links_in(text: &str) -> Vec<(&str, String, String)> {
        super::text_issue_links(text, &issue_context())
            .into_iter()
            .map(|(range, identifier, web_url)| (&text[range], identifier, web_url))
            .collect()
    }

    #[test]
    fn text_issue_links_find_a_team_identifier_in_prose() {
        let address = |identifier: &str| format!("https://linear.app/ws/issue/{identifier}");
        for text in ["see RT-12 for it", "RT-12", "(RT-12)"] {
            assert_eq!(
                issue_links_in(text),
                [("RT-12", "RT-12".to_owned(), address("RT-12"))],
                "{text}"
            );
        }
    }

    #[test]
    fn text_issue_links_leave_another_teams_identifier_alone() {
        assert_eq!(issue_links_in("see XY-12 for it"), Vec::new());
    }

    #[test]
    fn text_issue_links_find_a_linear_url_and_not_its_identifier_twice() {
        let url = "https://linear.app/ws/issue/RT-12/slug";
        assert_eq!(
            issue_links_in(&format!("see {url} now")),
            [(url, "RT-12".to_owned(), url.to_owned())]
        );
    }

    #[test]
    fn text_issue_links_are_none_while_linear_is_off() {
        let off = issue_context().with_enabled(false);
        for text in ["see RT-12 now", "see https://linear.app/ws/issue/RT-12 now"] {
            let links = super::text_issue_links(text, &off);
            assert_eq!(links, Vec::new(), "{text}");
        }
    }

    #[test]
    fn text_issue_links_leave_an_identifier_in_a_path_alone() {
        for text in [
            "open docs/RT-12/x.md now",
            "on branch feat/RT-12-x now",
            r"open docs\RT-12\x.md now",
        ] {
            assert_eq!(issue_links_in(text), Vec::new(), "{text}");
        }
    }

    #[test]
    fn text_issue_links_leave_a_non_linear_issue_url_alone() {
        let context =
            super::IssueContext::new(&["RT".to_owned(), "RUST".to_owned()], Some("ws"), true);
        for text in [
            "Upstream: https://youtrack.jetbrains.com/issue/RUST-1234",
            "see https://linear.app/ws/issue/RT-12-x now",
        ] {
            assert_eq!(
                super::text_issue_links(text, &context),
                Vec::new(),
                "{text}"
            );
        }
    }

    #[test]
    fn text_issue_links_leave_an_identifier_inside_another_url_alone() {
        for text in [
            "see https://github.com/leftos/rustling-tulip/pulls?q=RT-12 now",
            "see https://example.com/docs#RT-12 now",
        ] {
            assert_eq!(issue_links_in(text), Vec::new(), "{text}");
        }
    }
}
