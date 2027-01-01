//! The paths and web addresses a tool card's texts link: which of them are
//! links, and a memo so each text is read once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use crate::chat_full_result;
use crate::links::{self, LinkKind};
use crate::md_blocks::{self, LinkTarget};
use crate::open::validate_http_url;
use crate::shell_lines;

/// The most texts [`ToolLinks`] holds before it empties.
const MEMO_CAP: usize = 1024;

/// The longest extension a relative path's file name may end in.
const MAX_EXTENSION: usize = 10;

/// How a tool card's text is written, which says what in it may be a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SourceKind {
    /// Command lines and a Result: any path or web address in it.
    Plain,
    /// An Input's JSON: a string value that is a link as a whole.
    Json,
}

/// Each link of a text: its byte range, and what it opens.
pub(crate) type Links = Rc<[(Range<usize>, LinkTarget)]>;

/// The memo's key: the source, the text's length and its hash.
type Key = (SourceKind, usize, u64);

/// The links already found, by the content they were found in, so drawing a
/// card reads each of its texts once and nothing ever invalidates it.
#[derive(Default)]
pub(crate) struct ToolLinks {
    memo: RefCell<HashMap<Key, Links>>,
    #[cfg(test)]
    finds: std::cell::Cell<usize>,
}

impl ToolLinks {
    /// [`find`] of `text`, run only for a text not held.
    pub(crate) fn find(&self, text: &str, source: SourceKind) -> Links {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let key = (source, text.len(), hasher.finish());
        if let Some(links) = self.memo.borrow().get(&key) {
            return Rc::clone(links);
        }
        #[cfg(test)]
        self.finds.set(self.finds.get() + 1);
        let links: Links = find(text, source).into();
        let mut memo = self.memo.borrow_mut();
        if memo.len() >= MEMO_CAP {
            memo.clear();
        }
        memo.insert(key, Rc::clone(&links));
        links
    }
}

/// The links of `text`, in order, never overlapping, on character boundaries.
pub(crate) fn find(text: &str, source: SourceKind) -> Vec<(Range<usize>, LinkTarget)> {
    match source {
        SourceKind::Plain => {
            let mut links = plain(text);
            drop_cut_link(text, &mut links);
            links
        }
        SourceKind::Json => json(text),
    }
}

/// The links of a plain text, read a line at a time.
fn plain(text: &str) -> Vec<(Range<usize>, LinkTarget)> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        line_links(line.trim_end_matches(['\n', '\r']), start, &mut out);
        start += line.len();
    }
    out
}

/// Drops the link that runs to where a cut result's text was cut: the daemon
/// cuts inside a word, so it may be half a path or another address.
fn drop_cut_link(text: &str, links: &mut Vec<(Range<usize>, LinkTarget)>) {
    if !chat_full_result::is_cut(text) {
        return;
    }
    let Some((kept, _)) = text.rsplit_once('\n') else {
        return;
    };
    let end = kept.trim_end_matches('\r').len();
    links.retain(|(range, _)| range.end != end);
}

/// Pushes the links of `line`, which starts at byte `start` of its text.
fn line_links(line: &str, start: usize, out: &mut Vec<(Range<usize>, LinkTarget)>) {
    let found = links::detect_links(line);
    if found.is_empty() {
        return;
    }
    let bytes: Vec<usize> = line
        .char_indices()
        .map(|(at, _)| at)
        .chain([line.len()])
        .collect();
    // The byte the last link ends at: one found inside a quoted path is part
    // of it.
    let mut taken = 0;
    for link in found {
        let (Some(&from), Some(&to)) = (bytes.get(link.start_index), bytes.get(link.end_index))
        else {
            continue;
        };
        if from < taken {
            continue;
        }
        let found = match link.kind {
            LinkKind::Url => web_target(&link.target).map(|target| (from..to, target)),
            LinkKind::Path if link.markdown => None,
            LinkKind::Path => quoted_path(line, from).or_else(|| bare_path(line, from..to)),
            LinkKind::Issue => None,
        };
        if let Some((range, target)) = found {
            taken = range.end;
            out.push((start + range.start..start + range.end, target));
        }
    }
}

/// The web address `address` as a link's target, when it passes the URL check.
fn web_target(address: &str) -> Option<LinkTarget> {
    validate_http_url(address)
        .ok()
        .map(|url| LinkTarget::Url(url.to_owned()))
}

/// The quoted text opening at byte `from` of `line`, when it is a rooted path
/// as a whole: the bytes between the quotes, and what they open.
fn quoted_path(line: &str, from: usize) -> Option<(Range<usize>, LinkTarget)> {
    let quote = line
        .get(..from)?
        .chars()
        .next_back()
        .filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let rest = line.get(from..)?;
    let quoted = rest.get(..rest.find(quote)?)?;
    Some((from..from + quoted.len(), whole_path(quoted)?))
}

/// The link of the path detected at `detected` of `line`: the bytes it covers
/// and what it opens; `None` when it is no link here.
fn bare_path(line: &str, detected: Range<usize>) -> Option<(Range<usize>, LinkTarget)> {
    let from = detected.start;
    let text = line.get(detected.clone())?;
    if links::is_file_uri(text) {
        let target = is_rooted(text)
            .then(|| md_blocks::text_target(text, LinkKind::Path))
            .flatten()?;
        return Some((detected, target));
    }
    let cut = cut_path(line.get(from..)?, text.len());
    let (path, anchor) = split_tail(&cut.path);
    if !is_rooted(path) && !names_a_file(path) {
        return None;
    }
    let skip = git_prefix(line, path);
    let target = file_target(path.get(skip..)?, anchor)?;
    Some((from + skip..from + cut.covered, target))
}

/// A detected path cut where it ends.
struct CutPath {
    /// The bytes of the text it covers.
    covered: usize,
    /// The path, with the line and column it names as a `:line:column` suffix.
    path: String,
}

/// Where the path of `length` bytes at the start of `rest` ends: at its
/// first colon after a drive, keeping a `:line` or `:line:column` there, or
/// after a compiler's `(line)` or `(line,column)`.
fn cut_path(rest: &str, length: usize) -> CutPath {
    let head = rest.get(..length).unwrap_or(rest);
    let drive = if is_drive(head) { 2 } else { 0 };
    let colon = head
        .get(drive..)
        .and_then(|after| after.find(':'))
        .map(|at| at + drive);
    let bracket = head
        .get(..colon.unwrap_or(head.len()))
        .unwrap_or(head)
        .match_indices('(')
        .find_map(|(at, _)| Some((at, compiler_position(rest.get(at..)?)?)));
    if let Some((at, (taken, suffix))) = bracket {
        let path = format!("{}{suffix}", &head[..at]);
        return CutPath {
            covered: at + taken,
            path,
        };
    }
    let end = colon.map_or(head.len(), |at| at + rest.get(at..).map_or(0, line_suffix));
    CutPath {
        covered: end,
        path: rest.get(..end).unwrap_or(head).to_owned(),
    }
}

/// Whether `path` opens with a drive: a letter, a colon and a separator.
fn is_drive(path: &str) -> bool {
    let mut chars = path.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('/' | '\\')) if letter.is_ascii_alphabetic()
    )
}

/// The bytes of the `:line` or `:line:column` `text` opens with; 0 for none.
fn line_suffix(text: &str) -> usize {
    let part = |at: usize| {
        let digits = text.get(at..)?.strip_prefix(':')?;
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        let (number, after) = digits.split_at(end);
        let ends = !after.starts_with(|c: char| c.is_alphanumeric() || c == '_');
        (ends && number.bytes().any(|b| b != b'0')).then_some(at + 1 + end)
    };
    let line = part(0);
    line.map_or(0, |line| part(line).unwrap_or(line))
}

/// A compiler's `(line)` or `(line,column)` opening `text`: the bytes it
/// takes and the same as a `:line:column` suffix. One a path goes on after,
/// as a folder's or a file name's brackets, is none.
fn compiler_position(text: &str) -> Option<(usize, String)> {
    let (inside, after) = text.strip_prefix('(')?.split_once(')')?;
    if after.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_')) {
        return None;
    }
    let number =
        |part: &str| part.bytes().all(|b| b.is_ascii_digit()) && part.bytes().any(|b| b != b'0');
    let parts: Vec<&str> = inside.split(',').collect();
    (parts.len() <= 2 && parts.iter().all(|part| number(part)))
        .then(|| (inside.len() + 2, format!(":{}", parts.join(":"))))
}

/// `path` without the `#fragment` and `?query` of its last component, and
/// the fragment.
fn split_tail(path: &str) -> (&str, Option<&str>) {
    let last = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let Some(at) = path.get(last..).and_then(|name| name.find(['#', '?'])) else {
        return (path, None);
    };
    let (path, tail) = path.split_at(last + at);
    let anchor = tail
        .split_once('#')
        .map(|(_, fragment)| fragment)
        .filter(|fragment| !fragment.is_empty());
    (path, anchor)
}

/// The bytes of git's `a/` or `b/` that open `path` on a diff's header line.
fn git_prefix(line: &str, path: &str) -> usize {
    let header = ["diff --git a/", "--- a/", "+++ b/"]
        .iter()
        .any(|lead| line.starts_with(lead));
    if header && (path.starts_with("a/") || path.starts_with("b/")) {
        2
    } else {
        0
    }
}

/// The file at `path` and `anchor` as a link's target; `None` for a pattern.
fn file_target(path: &str, anchor: Option<&str>) -> Option<LinkTarget> {
    (!is_pattern(path)).then(|| LinkTarget::File {
        path: PathBuf::from(on_drive(path)),
        anchor: anchor.map(str::to_owned),
    })
}

/// `path` with Git Bash's `/x/` written as the drive it names, `X:/`; any
/// other path as it is. No Unix host is expected to have a one-letter folder
/// at its root.
fn on_drive(path: &str) -> String {
    match path.as_bytes() {
        [b'/', letter, b'/', ..] if letter.is_ascii_alphabetic() => {
            let drive = char::from(letter.to_ascii_uppercase());
            format!("{drive}:{}", &path[2..])
        }
        _ => path.to_owned(),
    }
}

/// Whether `path` holds a character of a pattern or a variable.
fn is_pattern(path: &str) -> bool {
    path.contains(['*', '?', '{', '}', '$', '<', '>', '|'])
}

/// What `text` opens when all of it is one rooted path on one line, spaces
/// and all; with spaces its file name must have an extension, which tells it
/// from a sentence that opens with a path.
fn whole_path(text: &str) -> Option<LinkTarget> {
    if text.contains(['\n', '\r']) || links::is_file_uri(text) {
        return None;
    }
    let cut = cut_path(text, text.len());
    let (path, anchor) = split_tail(&cut.path);
    let whole = cut.covered == text.len() && is_rooted(path);
    let spaced_prose = text.contains(' ') && !has_extension(path);
    if !whole || spaced_prose {
        return None;
    }
    file_target(path, anchor)
}

/// Whether `path` names its own root: a `file://` URI, a drive path, a POSIX
/// path of two segments or more, or one from the current folder.
fn is_rooted(path: &str) -> bool {
    if links::is_file_uri(path) {
        return !links::file_uri_path(path).starts_with(r"\\")
            && !links::file_uri_path(path).starts_with("//");
    }
    let under = |rest: &str| !rest.is_empty() && !rest.starts_with(['/', '\\']);
    if is_drive(path) {
        return path.get(3..).is_some_and(under);
    }
    if let Some(rest) = path.strip_prefix('/') {
        return under(rest)
            && rest
                .split_once('/')
                .is_some_and(|(_, after)| !after.is_empty());
    }
    ["./", "../", ".\\", "..\\"]
        .iter()
        .any(|lead| path.strip_prefix(lead).is_some_and(under))
}

/// Whether `path` is a relative path of two components or more whose last one
/// is a file name with an extension.
fn names_a_file(path: &str) -> bool {
    !path.starts_with(['~', '/', '\\']) && path.contains(['/', '\\']) && has_extension(path)
}

/// Whether the file name of `path`, without a `:line:column` suffix, ends in
/// an extension.
fn has_extension(path: &str) -> bool {
    let last = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (name, _, _) = links::split_line_suffix(last);
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.len() <= MAX_EXTENSION
            && extension.starts_with(|first: char| first.is_ascii_alphabetic())
            && extension.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

/// The folder a shell card's command changed into with a leading
/// `cd <dir> &&`, when `<dir>` is rooted: what its relative paths are read
/// from.
pub(crate) fn cd_folder(name: &str, summary: &str, input: &str) -> Option<String> {
    let dir = shell_lines::tool_cd(name, summary, input)?;
    let absolute = dir.starts_with('/') && !dir.starts_with("//");
    ((absolute || is_rooted(&dir)) && !is_pattern(&dir)).then(|| on_drive(&dir))
}

/// `target`, a relative file read from `folder` when there is one.
pub(crate) fn in_folder(target: LinkTarget, folder: Option<&str>) -> LinkTarget {
    match (target, folder) {
        (LinkTarget::File { path, anchor }, Some(folder)) => {
            let written = path.to_string_lossy();
            let path = if written.starts_with(['/', '\\'])
                || is_drive(&written)
                || links::is_file_uri(&written)
            {
                path
            } else {
                let relative = written.strip_prefix("./").unwrap_or(&written);
                PathBuf::from(format!(
                    "{}/{relative}",
                    folder.trim_end_matches(['/', '\\'])
                ))
            };
            LinkTarget::File { path, anchor }
        }
        (target, _) => target,
    }
}

/// The links of a JSON text, which may be cut short: each closed string whose
/// decoded value is one link as a whole, linked between its quotes.
fn json(text: &str) -> Vec<(Range<usize>, LinkTarget)> {
    let mut out = Vec::new();
    let mut open = None;
    let mut escaped = false;
    for (at, byte) in text.bytes().enumerate() {
        match (open, byte) {
            _ if escaped => escaped = false,
            (None, b'"') => open = Some(at),
            (Some(_), b'\\') => escaped = true,
            (Some(from), b'"') => {
                open = None;
                let command = text.get(..from).is_some_and(ends_in_command_key);
                let target = text
                    .get(from..=at)
                    .and_then(|literal| whole_link(literal, command));
                if let Some(target) = target {
                    out.push((from + 1..at, target));
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether the JSON text before a value ends in the key `"command"`.
fn ends_in_command_key(before: &str) -> bool {
    before
        .trim_end()
        .strip_suffix(':')
        .is_some_and(|key| key.trim_end().ends_with(r#""command""#))
}

/// What the JSON string literal `literal` opens, when its value is one link
/// and nothing else. A `command` line's spaces part its words, so one with
/// spaces is never a path as a whole.
fn whole_link(literal: &str, command: bool) -> Option<LinkTarget> {
    let value = match serde_json::from_str::<String>(literal) {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(%error, "a tool input's string that does not decode; not linked");
            return None;
        }
    };
    let spaced_command = command && value.contains(' ');
    if !spaced_command && let Some(target) = whole_path(&value) {
        return Some(target);
    }
    let mut found = plain(&value).into_iter();
    match (found.next(), found.next()) {
        (Some((range, target)), None) if range == (0..value.len()) => Some(target),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text each link of `text` covers, with what it opens.
    fn found(text: &str, source: SourceKind) -> Vec<(&str, String)> {
        find(text, source)
            .into_iter()
            .map(|(range, target)| {
                let opens = match target {
                    LinkTarget::File { path, .. } => path.to_string_lossy().into_owned(),
                    LinkTarget::Url(url) => url,
                    other => format!("{other:?}"),
                };
                (&text[range], opens)
            })
            .collect()
    }

    /// The links of a plain text whose every link opens what it covers.
    fn covered(text: &str) -> Vec<&str> {
        found(text, SourceKind::Plain)
            .into_iter()
            .map(|(covered, opens)| {
                assert_eq!(covered, opens, "{text}");
                covered
            })
            .collect()
    }

    #[test]
    fn a_relative_path_with_a_file_name_is_a_link() {
        let text = "rg -n foo apps/native/src/lib.rs";
        assert_eq!(covered(text), ["apps/native/src/lib.rs"]);
    }

    #[test]
    fn a_line_and_column_suffix_stays_in_the_target() {
        let links = found("src/a.rs:12:5: error", SourceKind::Plain);
        assert_eq!(links.len(), 1, "{links:?}");
        assert!(links[0].1.starts_with("src/a.rs:12"), "{links:?}");
    }

    #[test]
    fn a_drive_path_is_a_link() {
        assert_eq!(covered(r"X:\dev\r\a.rs"), [r"X:\dev\r\a.rs"]);
    }

    #[test]
    fn each_line_is_read_and_counted_from_the_whole_text() {
        let text = "/Users/b/a.log\n./b.md";
        assert_eq!(covered(text), ["/Users/b/a.log", "./b.md"]);
        assert_eq!(find(text, SourceKind::Plain)[1].0, 15..21);
    }

    #[test]
    fn ranges_are_bytes() {
        let text = "日本 src/a.rs";
        assert_eq!(covered(text), ["src/a.rs"]);
        assert_eq!(find(text, SourceKind::Plain)[0].0, 7..15);
    }

    #[test]
    fn a_web_address_loses_its_full_stop() {
        let text = "see https://example.com/a.";
        assert_eq!(covered(text), ["https://example.com/a"]);
    }

    #[test]
    fn what_names_no_file_is_no_link() {
        for text in [
            "git log origin/main",
            "and/or",
            "/compact",
            "lib.rs",
            "src/*.rs",
            "~/a/b.rs",
        ] {
            assert_eq!(covered(text), Vec::<&str>::new(), "{text}");
        }
    }

    #[test]
    fn a_json_value_that_is_a_path_links_its_inside_to_the_decoded_path() {
        let text = r#"{"file_path":"X:\\dev\\a.rs","limit":5}"#;
        assert_eq!(
            found(text, SourceKind::Json),
            [(r"X:\\dev\\a.rs", r"X:\dev\a.rs".to_owned())]
        );
    }

    #[test]
    fn a_json_command_holding_a_path_is_no_link() {
        let text = r#"{"command":"cat src/a.rs\nls"}"#;
        assert_eq!(found(text, SourceKind::Json), []);
    }

    #[test]
    fn a_cut_json_still_links_its_closed_strings() {
        let text = r#"{"file_path":"src/a.rs","content":"abc"#;
        assert_eq!(
            found(text, SourceKind::Json),
            [("src/a.rs", "src/a.rs".to_owned())]
        );
    }

    /// What each plain link covers and opens, a fragment after a ` # `.
    fn links(text: &str, source: SourceKind) -> Vec<(&str, String)> {
        find(text, source)
            .into_iter()
            .map(|(range, target)| {
                let opens = match target {
                    LinkTarget::File { path, anchor } => {
                        let anchor = anchor.map_or_else(String::new, |a| format!(" # {a}"));
                        format!("{}{anchor}", path.to_string_lossy())
                    }
                    LinkTarget::Url(url) => url,
                    other => format!("{other:?}"),
                };
                (&text[range], opens)
            })
            .collect()
    }

    /// Checks each plain text of `cases` links what it lists.
    fn assert_links(cases: &[(&str, &[(&str, &str)])]) {
        for (text, expected) in cases {
            let expected: Vec<(&str, String)> = expected
                .iter()
                .map(|(covered, opens)| (*covered, (*opens).to_owned()))
                .collect();
            assert_eq!(links(text, SourceKind::Plain), expected, "{text}");
        }
    }

    #[test]
    fn a_path_ends_at_its_first_colon() {
        assert_links(&[
            (
                "src/lib.rs:12:fn main() {",
                &[("src/lib.rs:12", "src/lib.rs:12")],
            ),
            (
                r"X:\dev\r\a.rs:12:5:fn main() {",
                &[(r"X:\dev\r\a.rs:12:5", r"X:\dev\r\a.rs:12:5")],
            ),
            ("src/a.rs:use std;", &[("src/a.rs", "src/a.rs")]),
            ("git show HEAD:src/a.rs", &[]),
            (
                "src/A.cs(12,5): error CS1002",
                &[("src/A.cs(12,5)", "src/A.cs:12:5")],
            ),
            ("src/A.cs(12): error", &[("src/A.cs(12)", "src/A.cs:12")]),
        ]);
    }

    #[test]
    fn a_fragment_is_the_anchor_and_a_query_is_dropped() {
        assert_links(&[
            (
                "docs/a.md#live-e2e",
                &[("docs/a.md#live-e2e", "docs/a.md # live-e2e")],
            ),
            (
                r"X:\dev\C#\a.rs#L12",
                &[(r"X:\dev\C#\a.rs#L12", r"X:\dev\C#\a.rs # L12")],
            ),
            ("./docs/a.md?raw=1", &[("./docs/a.md?raw=1", "./docs/a.md")]),
        ]);
    }

    #[test]
    fn a_pattern_is_no_link_rooted_or_not() {
        assert_links(&[("ls ./src/*.rs /var/log/*.log $HOME/a.rs", &[])]);
    }

    #[test]
    fn git_prefixes_are_left_off() {
        assert_links(&[
            (
                "diff --git a/src/a.rs b/src/a.rs",
                &[("src/a.rs", "src/a.rs"), ("src/a.rs", "src/a.rs")],
            ),
            ("+++ b/src/a.rs", &[("src/a.rs", "src/a.rs")]),
            ("--- a/src/a.rs", &[("src/a.rs", "src/a.rs")]),
            ("+++ b/README.md", &[("README.md", "README.md")]),
            ("--- /dev/null", &[("/dev/null", "/dev/null")]),
        ]);
    }

    #[test]
    fn a_quoted_rooted_path_keeps_its_spaces() {
        assert_links(&[(
            r#"cat "C:\Program Files\app\x.txt""#,
            &[(r"C:\Program Files\app\x.txt", r"C:\Program Files\app\x.txt")],
        )]);
    }

    #[test]
    fn a_json_value_that_is_a_rooted_path_keeps_its_spaces() {
        let text = r#"{"file_path":"C:\\Users\\John Smith\\a.rs"}"#;
        assert_eq!(
            links(text, SourceKind::Json),
            [(
                r"C:\\Users\\John Smith\\a.rs",
                r"C:\Users\John Smith\a.rs".to_owned()
            )]
        );
        let prose = r#"{"description":"/a/b is, or was, here"}"#;
        assert_eq!(links(prose, SourceKind::Json), []);
    }

    #[test]
    fn a_json_command_line_that_opens_with_a_path_is_no_link() {
        for command in ["./tools/check.sh docs/a.md", "/usr/bin/python3 a.py"] {
            let text = format!(r#"{{"command":"{command}"}}"#);
            assert_eq!(links(&text, SourceKind::Json), [], "{text}");
        }
        let text = r#"{"command": "./tools/check.sh"}"#;
        assert_eq!(
            links(text, SourceKind::Json),
            [("./tools/check.sh", "./tools/check.sh".to_owned())]
        );
    }

    #[test]
    fn a_git_bash_path_opens_on_its_drive() {
        assert_links(&[
            ("/x/dev/r/a.rs:3", &[("/x/dev/r/a.rs:3", "X:/dev/r/a.rs:3")]),
            ("/usr/lib/a.rs", &[("/usr/lib/a.rs", "/usr/lib/a.rs")]),
        ]);
        let input = r#"{"command":"cd /x/dev/r && rg -l foo"}"#;
        assert_eq!(cd_folder("Bash", "", input).as_deref(), Some("X:/dev/r"));
        let input = r#"{"command":"cd /home/me/r && rg -l foo"}"#;
        assert_eq!(cd_folder("Bash", "", input).as_deref(), Some("/home/me/r"));
    }

    #[test]
    fn a_markdown_link_to_the_web_is_a_link_and_one_to_a_path_is_not() {
        let web = "[the docs](https://example.com/a)";
        assert_links(&[
            (
                "see [the docs](https://example.com/a)",
                &[(web, "https://example.com/a")],
            ),
            ("[lib](src/lib.rs)", &[]),
        ]);
    }

    #[test]
    fn a_cut_result_drops_the_link_the_cut_ran_through() {
        let cut = "src/a.rs\nsrc/b.r\n\u{2026} 40 more lines";
        assert_links(&[(cut, &[("src/a.rs", "src/a.rs")])]);
        assert_links(&[(
            "src/a.rs\nsrc/b.r",
            &[("src/a.rs", "src/a.rs"), ("src/b.r", "src/b.r")],
        )]);
    }

    #[test]
    fn the_memo_holds_the_texts_of_a_long_chat() {
        let memo = ToolLinks::default();
        for n in 0..200 {
            memo.find(&format!("src/{n}.rs"), SourceKind::Plain);
        }
        memo.find("src/0.rs", SourceKind::Plain);
        assert_eq!(memo.finds.get(), 200);
    }

    #[test]
    fn the_same_text_asked_twice_is_read_once() {
        let memo = ToolLinks::default();
        let first = memo.find("src/a.rs", SourceKind::Plain);
        let second = memo.find("src/a.rs", SourceKind::Plain);
        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(memo.finds.get(), 1);
    }

    #[test]
    fn the_memo_holds_no_more_than_its_cap() {
        let memo = ToolLinks::default();
        for n in 0..=MEMO_CAP {
            memo.find(&format!("src/{n}.rs"), SourceKind::Plain);
            assert!(memo.memo.borrow().len() <= MEMO_CAP);
        }
    }
}
