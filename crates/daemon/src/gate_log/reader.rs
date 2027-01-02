//! Reading a gate log's file: once from its start, then what is appended,
//! with the lines a reader asks for read back by their place.

use std::fs::File;
use std::io::{BufRead as _, BufReader, Error, ErrorKind, Read as _, Result as IoResult};
use std::io::{Seek as _, SeekFrom};
use std::path::Path;

use chrono::{DateTime, Utc};
use protocol::GateLogLine;
use tokio_util::sync::CancellationToken;

use super::find::{MAX_MATCHES, Needle};
use super::index::{Entry, Index, MAX_LINE};
use super::line::line_text;
use super::outline::Outline;
use crate::file_seen::{FileSeen, file_id};
use crate::file_tail::{StepError, locate, open_regular};

/// How much of the file is read between two looks at the cancel token.
const PIECE: u64 = 1024 * 1024;
/// The most lines one answer carries.
const MAX_LINES: usize = 1000;
/// The most characters of a line's text.
const TEXT_CHARS: usize = 4096;
/// How many lines a search reads between two looks at the cancel token.
const FIND_LINES: usize = 256;

/// A wish for the lines from number `first` on, `count` of them.
#[derive(Debug, Clone)]
pub(crate) struct RangeRequest<T> {
    pub(crate) first: u64,
    pub(crate) count: u32,
    /// What the asker knows the answer by.
    pub(crate) tag: T,
}

/// A wish for the numbers of the lines that hold `query`, from the line
/// numbered `from` on.
#[derive(Debug, Clone)]
pub(crate) struct SearchRequest<T> {
    pub(crate) query: String,
    pub(crate) from: u64,
    /// What the asker knows the answer by.
    pub(crate) tag: T,
}

/// What a round is asked: ranges of lines, and at most one search.
#[derive(Debug, Clone)]
pub(crate) struct Asked<T> {
    pub(crate) ranges: Vec<RangeRequest<T>>,
    pub(crate) search: Option<SearchRequest<T>>,
}

impl<T> Default for Asked<T> {
    fn default() -> Self {
        Self {
            ranges: Vec::new(),
            search: None,
        }
    }
}

/// What a search found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Matches {
    /// The numbers of the matching lines, in order, at most [`MAX_MATCHES`].
    pub(crate) lines: Vec<u64>,
    /// The number of the first line not searched.
    pub(crate) searched: u64,
    /// Whether the search stopped at [`MAX_MATCHES`] with lines left.
    pub(crate) more: bool,
}

/// Lines in a row, the first of them numbered `first`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Lines {
    pub(crate) first: u64,
    pub(crate) lines: Vec<GateLogLine>,
}

/// What one look at the file found.
#[derive(Debug)]
pub(crate) enum Round<T> {
    Read(News<T>),
    /// The file does not exist (yet).
    Missing,
    /// The file was not read to its end, and why. What was read counts as
    /// news in the next round that is.
    Failed(String),
}

/// What is new since the last [`Round::Read`].
#[derive(Debug)]
pub(crate) struct News<T> {
    /// Whether the numbering starts over: the file is new to the reader,
    /// shrank, was replaced or was rewritten.
    pub(crate) reset: bool,
    /// The last [`MAX_LINES`] of the lines that are new or changed.
    pub(crate) new: Lines,
    /// How many lines the log has.
    pub(crate) total: u64,
    pub(crate) outline_changed: bool,
    /// The lines each request asked for, at most [`MAX_LINES`] and none
    /// past the log's end, with its tag.
    pub(crate) ranges: Vec<(T, Lines)>,
    /// What the search asked for found, with its tag.
    pub(crate) matches: Option<(T, Matches)>,
}

/// A gate log being read.
#[derive(Default)]
pub(crate) struct Reader {
    seen: FileSeen,
    index: Index,
    outline: Outline,
    /// Whether the reading started over since the last [`Round::Read`].
    reset: bool,
}

impl Reader {
    /// The outline of what was read.
    pub(crate) fn outline(&self) -> &Outline {
        &self.outline
    }

    /// When the run began, which every time counts from.
    pub(crate) fn begun_at(&self) -> Option<DateTime<Utc>> {
        self.index.begun_at()
    }

    /// Read the file at `path`, a path [`locate`] takes, to its end and
    /// answer `asked`. Disk work: run it on a blocking thread.
    pub(crate) fn round<T: Clone>(
        &mut self,
        path: &Path,
        asked: &Asked<T>,
        cancel: &CancellationToken,
    ) -> Round<T> {
        match self.look(path, asked, cancel) {
            Ok(news) => Round::Read(news),
            Err(StepError::Missing) => {
                self.seen.forget();
                Round::Missing
            }
            Err(StepError::Failed(why)) => Round::Failed(why),
        }
    }

    fn look<T: Clone>(
        &mut self,
        path: &Path,
        asked: &Asked<T>,
        cancel: &CancellationToken,
    ) -> Result<News<T>, StepError> {
        let resolved = locate(path, cancel).map_err(StepError::Failed)?;
        let mut file = open_regular(&resolved)?;
        self.read_on(&mut file, cancel)
            .and_then(|()| self.answer(&mut file, asked, cancel))
            .map_err(|err| StepError::Failed(format!("reading {}: {err}", resolved.display())))
    }

    /// Read what the file holds past what was read, or all of it when it is
    /// not the file that was read.
    fn read_on(&mut self, file: &mut File, cancel: &CancellationToken) -> IoResult<()> {
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(Error::other("it is not a file"));
        }
        let id = file_id(file)?;
        let mut at = if let Some(offset) = self.seen.resume(file, meta.len(), id)? {
            offset
        } else {
            *self = Self::default();
            self.reset = true;
            self.seen.start(id, 0);
            0
        };
        file.seek(SeekFrom::Start(at))?;
        let mut piece = Vec::new();
        while at < meta.len() {
            if cancel.is_cancelled() {
                return Err(Error::other("the reading was stopped"));
            }
            piece.clear();
            let wanted = PIECE.min(meta.len() - at);
            if file.by_ref().take(wanted).read_to_end(&mut piece)? == 0 {
                break;
            }
            self.index.feed(&piece, &mut self.outline);
            self.seen.advance(&piece);
            at += piece.len() as u64;
        }
        Ok(())
    }

    /// The news, and what was `asked`, from the file just read.
    fn answer<T: Clone>(
        &mut self,
        file: &mut File,
        asked: &Asked<T>,
        cancel: &CancellationToken,
    ) -> IoResult<News<T>> {
        let total = self.index.len();
        let newest = total.saturating_sub(MAX_LINES);
        let first = self
            .index
            .changed_from()
            .map_or(total, |from| from.max(newest));
        let mut source = BufReader::new(file);
        let new = self.lines(&mut source, first as u64, MAX_LINES)?;
        let mut ranges = Vec::with_capacity(asked.ranges.len());
        for request in &asked.ranges {
            let count =
                usize::try_from(request.count).map_or(MAX_LINES, |count| count.min(MAX_LINES));
            let lines = self.lines(&mut source, request.first, count)?;
            ranges.push((request.tag.clone(), lines));
        }
        let matches = match &asked.search {
            Some(wish) => Some((wish.tag.clone(), self.search(&mut source, wish, cancel)?)),
            None => None,
        };
        self.index.settle();
        let reset = std::mem::take(&mut self.reset);
        Ok(News {
            reset,
            new,
            total: total as u64,
            outline_changed: self.outline.take_changed() || reset,
            ranges,
            matches,
        })
    }

    /// The lines that hold the query of `wish`, read back a piece at a time.
    fn search<T>(
        &self,
        source: &mut BufReader<&mut File>,
        wish: &SearchRequest<T>,
        cancel: &CancellationToken,
    ) -> IoResult<Matches> {
        let mut found = Matches {
            lines: Vec::new(),
            searched: wish.from,
            more: false,
        };
        let Some(needle) = Needle::new(&wish.query) else {
            return Ok(found);
        };
        let total = self.index.len() as u64;
        let mut at = wish.from.min(total);
        while at < total {
            if cancel.is_cancelled() {
                return Err(Error::other("the search was stopped"));
            }
            let piece = self.lines(source, at, FIND_LINES)?;
            for (number, line) in (at..).zip(&piece.lines) {
                if !needle.is_in(&line.text) {
                    continue;
                }
                found.lines.push(number);
                if found.lines.len() == MAX_MATCHES {
                    found.searched = number + 1;
                    found.more = found.searched < total;
                    return Ok(found);
                }
            }
            at += piece.lines.len() as u64;
        }
        found.searched = total;
        Ok(found)
    }

    fn lines(
        &self,
        source: &mut BufReader<&mut File>,
        first: u64,
        count: usize,
    ) -> IoResult<Lines> {
        let from = usize::try_from(first).unwrap_or(usize::MAX);
        let lines = read_back(source, self.index.lines(from, count))?;
        Ok(Lines { first, lines })
    }
}

/// Read the lines at `entries` back from the file, passing over what is
/// between them.
fn read_back(source: &mut BufReader<&mut File>, entries: &[Entry]) -> IoResult<Vec<GateLogLine>> {
    let Some(first) = entries.first() else {
        return Ok(Vec::new());
    };
    let mut at = source.seek(SeekFrom::Start(first.offset))?;
    let mut held = Vec::new();
    let mut lines = Vec::with_capacity(entries.len());
    for entry in entries {
        let between = entry.offset.saturating_sub(at);
        source.seek_relative(i64::try_from(between).map_err(Error::other)?)?;
        held.clear();
        let read = source
            .by_ref()
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut held)?;
        at = entry.offset + read as u64;
        let ended = held.pop_if(|last| *last == b'\n').is_some();
        if !ended && read < MAX_LINE {
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                "the log changed while it was read",
            ));
        }
        lines.push(GateLogLine {
            at_ms: entry.at_ms,
            kind: entry.kind,
            text: line_text(&held).chars().take(TEXT_CHARS).collect(),
        });
    }
    Ok(lines)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect/panic; failure messages aid debugging"
)]
mod tests {
    use std::io::Write as _;
    use std::path::PathBuf;

    use super::*;
    use crate::file_fetch::test_support::TestDir;

    /// A log in a folder of its own, and a reader of it.
    struct Log {
        _folder: TestDir,
        path: PathBuf,
        reader: Reader,
    }

    impl Log {
        fn new(text: &str) -> Self {
            let folder = TestDir::new("gate-log");
            let path = folder.path().join("run.log");
            std::fs::write(&path, text).expect("write the log");
            Self {
                _folder: folder,
                path,
                reader: Reader::default(),
            }
        }

        fn append(&self, text: &str) {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&self.path)
                .expect("open the log");
            file.write_all(text.as_bytes()).expect("append");
        }

        fn round(&mut self) -> Round<()> {
            self.reader
                .round(&self.path, &Asked::default(), &CancellationToken::new())
        }

        fn news(&mut self) -> News<()> {
            self.range(&[])
        }

        fn range<T: Clone + std::fmt::Debug>(&mut self, wanted: &[RangeRequest<T>]) -> News<T> {
            let asked = Asked {
                ranges: wanted.to_vec(),
                search: None,
            };
            self.asked(&asked)
        }

        fn asked<T: Clone + std::fmt::Debug>(&mut self, asked: &Asked<T>) -> News<T> {
            let round = self
                .reader
                .round(&self.path, asked, &CancellationToken::new());
            match round {
                Round::Read(news) => news,
                other => panic!("not read: {other:?}"),
            }
        }

        /// What a search for `query` from line `from` on finds.
        fn find(&mut self, query: &str, from: u64) -> Matches {
            let asked = Asked {
                ranges: Vec::new(),
                search: Some(search(query, from)),
            };
            let ((), found) = self.asked(&asked).matches.expect("a search is answered");
            found
        }
    }

    fn search(query: &str, from: u64) -> SearchRequest<()> {
        SearchRequest {
            query: query.to_owned(),
            from,
            tag: (),
        }
    }

    fn matches(lines: &[u64], searched: u64, more: bool) -> Matches {
        Matches {
            lines: lines.to_vec(),
            searched,
            more,
        }
    }

    /// The command's lines `texts`.
    fn commands(texts: &[&str]) -> String {
        texts
            .iter()
            .map(|text| format!("2026-11-05T10:00:00Z out {text}\n"))
            .collect::<Vec<_>>()
            .concat()
    }

    /// The command's lines numbered `numbers`, each naming its own.
    fn numbered(numbers: std::ops::Range<u32>) -> String {
        numbers
            .map(|n| format!("2026-11-05T10:00:00Z out line {n}\n"))
            .collect::<Vec<_>>()
            .concat()
    }

    fn texts(lines: &Lines) -> Vec<&str> {
        lines.lines.iter().map(|line| line.text.as_str()).collect()
    }

    fn wish(first: u64, count: u32, tag: char) -> RangeRequest<char> {
        RangeRequest { first, count, tag }
    }

    #[test]
    fn an_append_gives_only_the_new_lines() {
        let mut log = Log::new(&numbered(0..3));
        let first = log.news();
        assert!(first.reset && first.outline_changed, "{first:?}");
        assert_eq!((first.new.first, first.total), (0, 3));
        assert_eq!(texts(&first.new), ["line 0", "line 1", "line 2"]);
        let quiet = log.news();
        assert!(!quiet.reset && !quiet.outline_changed, "{quiet:?}");
        assert_eq!((quiet.new.first, quiet.new.lines.len()), (3, 0));
        log.append("2026-11-05T10:00:04Z gat gate: passed in 4 s\n2026-11-05T10:00:05Z gat unfin");
        let next = log.news();
        assert!(!next.reset && next.outline_changed, "{next:?}");
        assert_eq!((next.new.first, next.total), (3, 4));
        assert_eq!(
            next.new.lines,
            [GateLogLine {
                at_ms: 4000,
                kind: protocol::GateLogLineKind::Verdict,
                text: "gate: passed in 4 s".to_owned()
            }]
        );
        assert_eq!(log.reader.outline().stages()[0].took_ms, 4000);
        assert_eq!(
            log.reader.begun_at().map(|at| at.to_rfc3339()),
            Some("2026-11-05T10:00:00+00:00".to_owned())
        );
    }

    #[test]
    fn a_long_append_gives_its_last_thousand_lines() {
        let mut log = Log::new(&numbered(0..3));
        log.news();
        log.append(&numbered(3..1503));
        let next = log.news();
        assert_eq!((next.new.first, next.total), (503, 1503));
        assert_eq!(next.new.lines.len(), 1000);
        assert_eq!(next.new.lines[0].text, "line 503");
        assert_eq!(next.new.lines[999].text, "line 1502");
    }

    #[test]
    fn ranges_cross_process_lines_and_end_with_the_log() {
        let process = "2026-11-05T10:00:00Z gat spawn pid=10 parent=9 tool.exe\n".repeat(5000);
        let text: String = (0..3)
            .map(|n| numbered(n..n + 1) + &process)
            .chain([numbered(3..1100)])
            .collect();
        let mut log = Log::new(&text);
        let news = log.range(&[
            wish(1, 3, 'a'),
            wish(0, 5000, 'b'),
            wish(1098, 9, 'c'),
            wish(1100, 1, 'd'),
            wish(u64::MAX, u32::MAX, 'e'),
        ]);
        let tags: Vec<_> = news.ranges.iter().map(|(tag, _)| *tag).collect();
        assert_eq!(tags, ['a', 'b', 'c', 'd', 'e']);
        assert_eq!(news.ranges[0].1.first, 1);
        assert_eq!(texts(&news.ranges[0].1), ["line 1", "line 2", "line 3"]);
        assert_eq!(news.ranges[1].1.lines.len(), 1000, "the count is cut");
        assert_eq!(texts(&news.ranges[2].1), ["line 1098", "line 1099"]);
        assert_eq!(texts(&news.ranges[3].1), [""; 0], "past the end");
        assert_eq!(texts(&news.ranges[4].1), [""; 0], "far past the end");
    }

    #[test]
    fn a_very_long_line_is_cut_and_the_next_one_is_whole() {
        let long = "x".repeat(MAX_LINE + 5000);
        let mut log = Log::new(&format!(
            "2026-11-05T10:00:00Z out {long}\n{}",
            numbered(1..2)
        ));
        let news = log.news();
        assert_eq!(
            texts(&news.new),
            ["x".repeat(TEXT_CHARS).as_str(), "line 1"]
        );
    }

    #[test]
    fn a_truncated_log_resets() {
        let mut log = Log::new(&numbered(0..5));
        log.news();
        std::fs::write(&log.path, numbered(0..2)).expect("truncate");
        let news = log.news();
        assert!(news.reset);
        assert_eq!(
            (texts(&news.new), news.total),
            (vec!["line 0", "line 1"], 2)
        );
    }

    #[test]
    fn a_replaced_log_resets() {
        let mut log = Log::new(&numbered(0..2));
        log.news();
        // The same bytes and more, so only the file's id tells.
        let other = log.path.with_extension("new");
        std::fs::write(&other, numbered(0..3)).expect("write the other log");
        std::fs::rename(&other, &log.path).expect("replace");
        let news = log.news();
        assert!(news.reset);
        assert_eq!((news.new.first, news.total), (0, 3));
    }

    #[test]
    fn a_log_rewritten_in_place_resets() {
        let mut log = Log::new(&numbered(0..2));
        log.news();
        std::fs::write(&log.path, numbered(5..9)).expect("rewrite");
        let news = log.news();
        assert!(news.reset);
        assert_eq!((news.new.first, news.total), (0, 4));
        assert_eq!(news.new.lines[0].text, "line 5");
    }

    #[test]
    fn a_log_that_was_missing_resets_when_it_is_back() {
        let mut log = Log::new(&numbered(0..2));
        log.news();
        // Moved away and back, so the file itself is unchanged.
        let away = log.path.with_extension("away");
        std::fs::rename(&log.path, &away).expect("move away");
        assert!(matches!(log.round(), Round::Missing));
        std::fs::rename(&away, &log.path).expect("move back");
        let news = log.news();
        assert!(news.reset);
        assert_eq!((news.new.first, news.total), (0, 2));
    }

    #[test]
    fn a_search_finds_lines_without_regard_to_case() {
        let mut log = Log::new(&commands(&[
            "Disk full",
            "ok",
            "a DISK",
            "İstanbul",
            "straße",
        ]));
        assert_eq!(log.find("disk", 0), matches(&[0, 2], 5, false));
        assert_eq!(log.find("İSTANBUL", 0), matches(&[3], 5, false));
        assert_eq!(log.find("STRAẞE", 0), matches(&[4], 5, false));
        assert_eq!(log.find("strasse", 0), matches(&[], 5, false));
    }

    #[test]
    fn a_search_looks_at_the_text_a_line_is_shown_with() {
        let mut log = Log::new(&format!(
            "{}2026-11-05T10:00:01Z gat spawn pid=10 parent=9 disk.exe\n",
            commands(&["di\u{1b}[31msk full"])
        ));
        assert_eq!(log.find("disk full", 0), matches(&[0], 1, false));
        assert_eq!(log.find("[31m", 0), matches(&[], 1, false));
        assert_eq!(log.find("disk.exe", 0), matches(&[], 1, false));
    }

    #[test]
    fn a_search_does_not_look_past_what_a_line_is_cut_to() {
        let short = "x".repeat(TEXT_CHARS - 6) + "needle";
        let long = "x".repeat(TEXT_CHARS) + "needle";
        let mut log = Log::new(&commands(&[&long, &short]));
        assert_eq!(log.find("needle", 0), matches(&[1], 2, false));
    }

    #[test]
    fn a_search_begins_where_it_is_told_to() {
        let mut log = Log::new(&commands(&["hit", "hit", "miss", "hit"]));
        assert_eq!(log.find("hit", 2), matches(&[3], 4, false));
        assert_eq!(log.find("hit", 4), matches(&[], 4, false), "at the end");
        assert_eq!(log.find("hit", u64::MAX), matches(&[], 4, false));
        assert_eq!(log.find("", 2), matches(&[], 2, false), "an empty query");
    }

    #[test]
    fn a_search_stops_at_a_thousand_matches() {
        let all: Vec<u64> = (0..1000).collect();
        let mut log = Log::new(&numbered(0..1000));
        assert_eq!(log.find("line", 0), matches(&all, 1000, false));
        log.append(&numbered(1000..1001));
        assert_eq!(log.find("line", 0), matches(&all, 1000, true));
        assert_eq!(log.find("line", 1000), matches(&[1000], 1001, false));
    }

    #[test]
    fn a_search_numbers_the_next_line_after_its_last_match() {
        let texts: Vec<&str> = ["hit", "miss"].repeat(1001);
        let mut log = Log::new(&commands(&texts));
        let found = log.find("hit", 0);
        assert_eq!(found.lines.len(), 1000);
        assert_eq!(
            (found.lines[999], found.searched, found.more),
            (1998, 1999, true)
        );
        assert_eq!(
            log.find("hit", found.searched),
            matches(&[2000], 2002, false)
        );
    }

    #[test]
    fn a_later_search_finds_what_a_log_gained() {
        let mut log = Log::new(&commands(&["hit", "miss"]));
        let first = log.find("hit", 0);
        assert_eq!(first, matches(&[0], 2, false));
        log.append(&commands(&["miss", "hit"]));
        assert_eq!(log.find("hit", first.searched), matches(&[3], 4, false));
    }

    #[test]
    fn a_cancelled_search_stops() {
        let mut log = Log::new(&numbered(0..3));
        log.news();
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let mut file = File::open(&log.path).expect("open the log");
        let mut source = BufReader::new(&mut file);
        let stopped = log
            .reader
            .search(&mut source, &search("line", 0), &cancelled)
            .expect_err("the search stops between its pieces");
        assert!(stopped.to_string().contains("stopped"), "{stopped}");
    }

    #[test]
    fn a_cancelled_round_stops_and_the_next_one_reads_it_all() {
        let mut log = Log::new(&numbered(0..2));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let round: Round<()> = log.reader.round(&log.path, &Asked::default(), &cancelled);
        let Round::Failed(why) = round else {
            panic!("the round went on: {round:?}");
        };
        assert!(why.contains("stopped"), "{why}");
        // Cancelled once the file is open.
        let mut file = File::open(&log.path).expect("open the log");
        let stopped = log.reader.read_on(&mut file, &cancelled);
        assert!(stopped.is_err(), "the read stops between its pieces");
        assert_eq!(log.reader.index.len(), 0);
        let news = log.news();
        assert!(news.reset, "the stopped round's reset is still news");
        assert_eq!((news.new.first, news.total), (0, 2));
    }
}
