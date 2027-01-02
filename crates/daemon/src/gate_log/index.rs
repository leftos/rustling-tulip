//! Where each line of a gate log is in its file. The text is never kept.

use chrono::{DateTime, Utc};
use protocol::GateLogLineKind;

use super::line::{Clock, Line, LineClass, Wait, read_line, wait};
use super::outline::Outline;

/// The most bytes read of one line; the rest up to its newline is skipped.
pub(crate) const MAX_LINE: usize = 64 * 1024;

/// One indexed line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Where its first byte is in the file.
    pub(crate) offset: u64,
    /// When it was written, in milliseconds since the run's first line.
    pub(crate) at_ms: u64,
    pub(crate) kind: GateLogLineKind,
}

/// The log's lines but for the gate's process lines, numbered from 0. It is
/// fed the file's bytes in order, in pieces cut anywhere.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Index {
    entries: Vec<Entry>,
    clock: Clock,
    /// The start of the line whose newline has not come, at most
    /// [`MAX_LINE`] bytes of it.
    held: Vec<u8>,
    /// Where that line begins in the file.
    line_start: u64,
    /// How many bytes were fed.
    fed: u64,
    /// What the last indexed line says is still waited for, when it does.
    last_wait: Option<String>,
    /// The lowest number that is new or changed since [`Index::settle`].
    changed_from: Option<usize>,
}

impl Index {
    /// Take the file's next `bytes`, handing each line they complete to
    /// `outline` too.
    pub(crate) fn feed(&mut self, mut bytes: &[u8], outline: &mut Outline) {
        while let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            self.hold(&bytes[..end]);
            self.end_line(outline);
            bytes = &bytes[end + 1..];
        }
        self.hold(bytes);
    }

    /// How many lines are indexed.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// At most `count` lines from number `first` on; none past the end.
    pub(crate) fn lines(&self, first: usize, count: usize) -> &[Entry] {
        let end = first.saturating_add(count).min(self.entries.len());
        self.entries.get(first..end).unwrap_or(&[])
    }

    /// When the run began, as [`Clock::begun_at`] says.
    pub(crate) fn begun_at(&self) -> Option<DateTime<Utc>> {
        self.clock.begun_at()
    }

    /// The lowest number that is new or changed since [`Self::settle`].
    pub(crate) fn changed_from(&self) -> Option<usize> {
        self.changed_from
    }

    /// Count every line so far as known.
    pub(crate) fn settle(&mut self) {
        self.changed_from = None;
    }

    fn hold(&mut self, piece: &[u8]) {
        let room = MAX_LINE - self.held.len();
        self.held.extend_from_slice(&piece[..piece.len().min(room)]);
        self.fed += piece.len() as u64;
    }

    fn end_line(&mut self, outline: &mut Outline) {
        let line = read_line(&self.held, &mut self.clock);
        self.held.clear();
        self.fed += 1;
        let offset = std::mem::replace(&mut self.line_start, self.fed);
        let number = self.place(&line, offset);
        outline.take(&line, number as u64);
    }

    /// Index `line`, which begins at `offset`; its number, or the next
    /// line's when it is not one to index. A note that the same wait goes on
    /// takes the place of the one before it.
    fn place(&mut self, line: &Line, offset: u64) -> usize {
        let next = self.entries.len();
        let Some(kind) = line.class.kind() else {
            return next;
        };
        let entry = Entry {
            offset,
            at_ms: line.at_ms,
            kind,
        };
        let wait = ongoing_wait(line);
        let number = match self.entries.last_mut() {
            Some(last) if wait.is_some() && wait == self.last_wait => {
                *last = entry;
                next - 1
            }
            _ => {
                self.entries.push(entry);
                next
            }
        };
        self.last_wait = wait;
        self.changed_from = Some(self.changed_from.map_or(number, |from| from.min(number)));
        number
    }
}

/// What a note says is still waited for: its text but for the time and the
/// place in brackets at its end.
fn ongoing_wait(line: &Line) -> Option<String> {
    if line.class != LineClass::Note || wait(&line.text) != Some(Wait::GoesOn) {
        return None;
    }
    let waited = line
        .text
        .rsplit_once(" (")
        .map_or(&*line.text, |(waited, _)| waited);
    Some(waited.to_owned())
}

#[cfg(test)]
mod tests {
    use rand::rngs::StdRng;
    use rand::{Rng as _, SeedableRng as _};

    use super::*;

    fn fed(pieces: &[&[u8]]) -> (Index, Outline) {
        let mut index = Index::default();
        let mut outline = Outline::default();
        for piece in pieces {
            index.feed(piece, &mut outline);
        }
        (index, outline)
    }

    /// A line stamped `second` seconds into the run, with its newline.
    fn line(second: u32, tag: &str, text: &str) -> String {
        format!("2026-11-05T10:00:{second:02}Z {tag} {text}\n")
    }

    #[test]
    fn random_pieces_give_the_index_of_the_whole() {
        let choices = [
            "gat gate: preflighting builder@box-1\n",
            "gat gate: still waiting for a slot (2 s)\n",
            "gat gate: still waiting for a slot (4 s)\r\n",
            "gat spawn pid=10 parent=9 tool.exe\n",
            "err error[E0308]: größe ──── erwartet\r\n",
            "err \u{1b}[31m        FAIL\u{1b}[0m [   0.1s] (1/2) my-crate a::b\n",
            "out \n",
            "gat gate: passed in 1 s\n",
        ];
        for seed in 0..200 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut log = String::new();
            for _ in 0..rng.gen_range(0..30) {
                match rng.gen_range(0..12) {
                    0 => log.push_str("no stamp\n"),
                    1 => log.push('\n'),
                    _ => {
                        let second = rng.gen_range(0..60);
                        let text = choices[rng.gen_range(0..choices.len())];
                        let line = format!("2026-11-05T10:00:{second:02}Z {text}");
                        log.push_str(&line);
                    }
                }
            }
            if rng.gen_bool(0.1) {
                log.push_str(&"ä".repeat(MAX_LINE));
                log.push_str("\nafter\n");
            }
            log.push_str("unfinished");
            let log = log.as_bytes();
            let mut pieces = Vec::new();
            let mut rest = log;
            while !rest.is_empty() {
                let most = if rng.gen_bool(0.1) { rest.len() } else { 9 };
                let (piece, left) = rest.split_at(rng.gen_range(0..=most.min(rest.len())));
                pieces.push(piece);
                rest = left;
            }
            let whole = fed(&[log]);
            assert_eq!(whole.0.fed, log.len() as u64, "seed {seed}");
            assert!(fed(&pieces) == whole, "seed {seed}");
        }
    }

    #[test]
    fn a_wait_that_goes_on_keeps_one_line_the_newest() {
        let first = line(0, "gat", "gate: still waiting for a slot (2 s)");
        let process = line(1, "gat", "spawn pid=10 parent=9 tool.exe");
        let second = line(2, "gat", "gate: still waiting for a slot (4 s)");
        let other = line(3, "gat", "gate: still waiting for the work folder (1 s)");
        let (mut index, mut outline) = fed(&[first.as_bytes()]);
        assert_eq!(index.changed_from(), Some(0));
        index.settle();
        index.feed(process.as_bytes(), &mut outline);
        assert_eq!(index.changed_from(), None, "no line for a process line");
        index.feed(second.as_bytes(), &mut outline);
        assert_eq!((index.len(), index.changed_from()), (1, Some(0)));
        let entry = index.lines(0, 1)[0];
        assert_eq!(
            (entry.offset, entry.at_ms),
            ((first.len() + process.len()) as u64, 2000)
        );
        index.settle();
        index.feed(other.as_bytes(), &mut outline);
        assert_eq!((index.len(), index.changed_from()), (2, Some(1)));
        index.feed(b"between\n", &mut outline);
        index.feed(other.as_bytes(), &mut outline);
        assert_eq!(
            (index.len(), index.changed_from()),
            (4, Some(1)),
            "a line between them keeps both, and the lowest change counts"
        );
    }

    #[test]
    fn every_form_of_a_wait_that_goes_on_keeps_one_line() {
        for (first, second) in [
            (
                "gate: still waiting behind the builder drain (30 s; place 2)",
                "gate: still waiting behind the builder drain (60 s; place 1)",
            ),
            (
                "gate: still waiting in this PC's desktop queue (2 s)",
                "gate: still waiting in this PC's desktop queue (4 s)",
            ),
            (
                "gate: remote still waiting for a slot (2 s)",
                "gate: remote still waiting for a slot (4 s)",
            ),
        ] {
            let log = line(0, "gat", first) + &line(2, "gat", second);
            assert_eq!(fed(&[log.as_bytes()]).0.len(), 1, "{first}");
        }
        let begun = line(0, "gat", "gate: waiting behind the builder drain (place 2)");
        assert_eq!(
            fed(&[begun.repeat(2).as_bytes()]).0.len(),
            2,
            "not a wait that goes on"
        );
    }

    #[test]
    fn process_lines_have_no_number() {
        let log = [
            line(0, "gat", "gate: light slot 0"),
            line(1, "gat", "spawn pid=10 parent=9 tool.exe"),
            line(2, "err", "error: x"),
            line(3, "gat", "exit pid=10 code=1"),
            line(4, "gat", "gate: cpu by program: tool.exe 1.0 s in 1"),
            line(5, "gat", "gate: FAILED (status 1)"),
        ]
        .concat();
        let (index, outline) = fed(&[log.as_bytes()]);
        let kinds: Vec<_> = index.lines(0, 9).iter().map(|entry| entry.kind).collect();
        assert_eq!(
            kinds,
            [
                GateLogLineKind::Note,
                GateLogLineKind::Command,
                GateLogLineKind::Verdict
            ]
        );
        assert_eq!(outline.failures()[0].line, 1);
        assert_eq!(
            index.begun_at().map(|at| at.to_rfc3339()),
            Some("2026-11-05T10:00:00+00:00".to_owned())
        );
    }

    #[test]
    fn an_unfinished_line_waits_for_its_newline() {
        let (mut index, mut outline) = fed(&[b"one\ntw"]);
        assert_eq!(index.len(), 1);
        index.feed(b"o\n", &mut outline);
        assert_eq!(index.lines(1, 1).first().map(|entry| entry.offset), Some(4));
    }
}
