//! A gate log being viewed: a task that reads the log as it grows and sends
//! its newest lines, its outline and the lines asked for. The [`Reader`]
//! belongs to the task, or to the one blocking round it waits for.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use notify::RecommendedWatcher;
use protocol::error_codes::INVALID_REQUEST;
use protocol::{DaemonMessage, GateLogLine};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::reader::{Asked, Lines, Matches, News, RangeRequest, Reader, Round, SearchRequest};
use crate::file_fetch::send_unless_cancelled;
use crate::file_tail::{POLL, STEP_BOUND, continue_after_wait, locate, start_watcher};

/// The shortest time between two outlines, but for a reset's.
const OUTLINE_EVERY: Duration = Duration::from_secs(1);
/// The most bytes of text one message's lines hold together.
const MAX_TEXT: usize = 256 * 1024;

/// A wish for some lines, answered with its `request_id`.
pub(crate) type LineRequest = RangeRequest<String>;

/// A wish for the lines that hold a text, answered with its `request_id`.
pub(crate) type FindRequest = SearchRequest<String>;

/// What a view is asked.
pub(crate) enum Request {
    Lines(LineRequest),
    Find(FindRequest),
}

impl Request {
    /// The `request_id` its answer carries.
    pub(crate) fn into_tag(self) -> String {
        match self {
            Self::Lines(lines) => lines.tag,
            Self::Find(find) => find.tag,
        }
    }
}

/// Add `request` to what the next round is asked. A search takes the place of
/// one still waiting, which is never answered.
fn take(waiting: &mut Asked<String>, request: Request) {
    match request {
        Request::Lines(lines) => waiting.ranges.push(lines),
        Request::Find(find) => waiting.search = Some(find),
    }
}

/// The log a view reads and the run its messages name.
pub(crate) struct View {
    pub(crate) pid: u32,
    pub(crate) started: DateTime<Utc>,
    /// The log, a path [`locate`] takes.
    pub(crate) path: PathBuf,
}

/// Serve `view` until `cancel` fires or `tx` closes: what is new in the
/// log, and each of `requests`, of the searches waiting for a round only the
/// newest. A missing log is waited for. Each round runs
/// on a blocking thread, one at a time: one that has not returned within
/// [`STEP_BOUND`] is left running and waited for again on the next turn, and
/// `cancel` ends the view without waiting for it.
pub(crate) async fn serve(
    view: View,
    mut requests: mpsc::UnboundedReceiver<Request>,
    tx: mpsc::Sender<DaemonMessage>,
    cancel: CancellationToken,
) {
    let (wake_tx, mut wake) = mpsc::unbounded_channel();
    let mut watcher: Option<RecommendedWatcher> = None;
    let mut poll = tokio::time::interval(POLL);
    let mut waiting = Asked::default();
    let mut pending: Option<Step> = None;
    let mut viewer = Viewer::new(view, tx, cancel.clone());
    loop {
        let mut step = pending.take().unwrap_or_else(|| {
            while let Ok(request) = requests.try_recv() {
                take(&mut waiting, request);
            }
            let wake = watcher.is_none().then(|| wake_tx.clone());
            viewer.start_step(std::mem::take(&mut waiting), wake)
        });
        let finished = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            joined = &mut step.task => Some(joined),
            () = tokio::time::sleep(STEP_BOUND) => None,
        };
        let sent = match finished {
            None => {
                viewer.note(&format!(
                    "a read has not returned in {} s; waiting for it",
                    STEP_BOUND.as_secs()
                ));
                pending = Some(step);
                Ok(())
            }
            Some(Err(err)) => {
                viewer
                    .fail(step.asked, format!("a read failed: {err}"))
                    .await
            }
            Some(Ok(found)) => {
                watcher = found.watcher.or(watcher);
                viewer.reader = found.reader;
                viewer.send(found.round, step.asked).await
            }
        };
        if sent.is_err() {
            return;
        }
        tokio::select! {
            biased;
            () = continue_after_wait(&cancel, &mut wake, &mut poll) => {}
            Some(request) = requests.recv() => take(&mut waiting, request),
        }
        if cancel.is_cancelled() {
            return;
        }
    }
}

/// A blocking round under way, and what it was asked.
struct Step {
    asked: Asked<String>,
    task: JoinHandle<Found>,
}

/// What a round hands back: the reader it was lent, what it read, and the
/// watcher it started when asked.
struct Found {
    reader: Reader,
    round: Round<String>,
    watcher: Option<RecommendedWatcher>,
}

/// The view is over: its connection closed or it was stopped.
struct Ended;

/// What a view knows between its rounds.
struct Viewer {
    view: View,
    tx: mpsc::Sender<DaemonMessage>,
    cancel: CancellationToken,
    /// Lent to each round; an empty one stands in meanwhile, and stays when
    /// the round panics.
    reader: Reader,
    /// Whether the outline changed since it was last sent.
    outline_owed: bool,
    outline_sent: Option<Instant>,
    /// The start the last outline gave.
    begun_sent: Option<DateTime<Utc>>,
    /// The last failure logged, so a repeat is not.
    noted: Option<String>,
}

impl Viewer {
    fn new(view: View, tx: mpsc::Sender<DaemonMessage>, cancel: CancellationToken) -> Self {
        Self {
            view,
            tx,
            cancel,
            reader: Reader::default(),
            outline_owed: false,
            outline_sent: None,
            begun_sent: None,
            noted: None,
        }
    }

    /// Lend the reader to a round on a blocking thread, which answers
    /// `asked` and starts a watcher on the log's folder when `wake` is given.
    fn start_step(
        &mut self,
        asked: Asked<String>,
        wake: Option<mpsc::UnboundedSender<()>>,
    ) -> Step {
        let mut reader = std::mem::take(&mut self.reader);
        let path = self.view.path.clone();
        let wanted = asked.clone();
        let cancel = self.cancel.clone();
        let task = tokio::task::spawn_blocking(move || {
            // A path that does not resolve is the round's to report.
            let watcher = wake.and_then(|wake| {
                let resolved = locate(&path, &cancel).ok()?;
                start_watcher(&resolved, wake)
            });
            #[cfg(test)]
            crate::file_tail::hooks::before_open(&path);
            let round = reader.round(&path, &wanted, &cancel);
            Found {
                reader,
                round,
                watcher,
            }
        });
        Step { asked, task }
    }

    /// Send what a round that was asked `asked` found.
    async fn send(&mut self, round: Round<String>, asked: Asked<String>) -> Result<(), Ended> {
        match round {
            Round::Read(news) => self.send_news(news).await,
            Round::Missing => self.answer_missing(asked).await,
            Round::Failed(why) => self.fail(asked, why).await,
        }
    }

    /// Answer what was `asked` of a log that is not there with nothing.
    async fn answer_missing(&self, asked: Asked<String>) -> Result<(), Ended> {
        for request in asked.ranges {
            let none = Lines {
                first: request.first,
                lines: Vec::new(),
            };
            self.push_lines(none, 0, false, Some(request.tag)).await?;
        }
        if let Some(search) = asked.search {
            let none = Matches {
                lines: Vec::new(),
                searched: search.from,
                more: false,
            };
            self.push_matches(search.tag, none).await?;
        }
        Ok(())
    }

    async fn send_news(&mut self, news: News<String>) -> Result<(), Ended> {
        let News { reset, total, .. } = news;
        if reset || !news.new.lines.is_empty() {
            let newest = last_that_fit(news.new);
            self.push_lines(newest, total, reset, None).await?;
        }
        self.outline_owed |= news.outline_changed || self.reader.begun_at() != self.begun_sent;
        let due = self
            .outline_sent
            .is_none_or(|sent| sent.elapsed() >= OUTLINE_EVERY);
        if reset || (self.outline_owed && due) {
            self.push_outline().await?;
        }
        for (request_id, lines) in news.ranges {
            let fitting = first_that_fit(lines);
            self.push_lines(fitting, total, false, Some(request_id))
                .await?;
        }
        if let Some((request_id, matches)) = news.matches {
            self.push_matches(request_id, matches).await?;
        }
        Ok(())
    }

    /// Log `why` the log was not read and refuse each of `asked` with it.
    async fn fail(&mut self, asked: Asked<String>, why: String) -> Result<(), Ended> {
        self.note(&why);
        let ranges = asked.ranges.into_iter().map(|range| range.tag);
        for tag in ranges.chain(asked.search.map(|search| search.tag)) {
            self.push(DaemonMessage::Error {
                message: why.clone(),
                code: Some(INVALID_REQUEST.to_owned()),
                request_id: Some(tag),
            })
            .await?;
        }
        Ok(())
    }

    fn note(&mut self, why: &str) {
        if self.noted.as_deref() != Some(why) {
            let path = self.view.path.display();
            warn!(%path, %why, "gate_log: cannot read the viewed log; waiting");
            self.noted = Some(why.to_owned());
        }
    }

    async fn push_lines(
        &self,
        Lines { first, lines }: Lines,
        total: u64,
        reset: bool,
        request_id: Option<String>,
    ) -> Result<(), Ended> {
        self.push(DaemonMessage::GateLogLines {
            pid: self.view.pid,
            started: self.view.started,
            first,
            lines,
            total,
            reset,
            request_id,
        })
        .await
    }

    async fn push_matches(
        &self,
        request_id: String,
        Matches {
            lines,
            searched,
            more,
        }: Matches,
    ) -> Result<(), Ended> {
        self.push(DaemonMessage::GateLogMatches {
            pid: self.view.pid,
            started: self.view.started,
            request_id,
            lines,
            searched,
            more,
        })
        .await
    }

    async fn push_outline(&mut self) -> Result<(), Ended> {
        let outline = self.reader.outline();
        let begun_at = self.reader.begun_at();
        self.push(DaemonMessage::GateLogOutline {
            pid: self.view.pid,
            started: self.view.started,
            begun_at,
            stages: outline.stages().to_vec(),
            failures: outline.failures().to_vec(),
            more_failures: outline.more_failures(),
            programs: outline.programs().to_vec(),
        })
        .await?;
        self.begun_sent = begun_at;
        self.outline_owed = false;
        self.outline_sent = Some(Instant::now());
        Ok(())
    }

    async fn push(&self, message: DaemonMessage) -> Result<(), Ended> {
        if send_unless_cancelled(&self.tx, &self.cancel, message).await {
            Ok(())
        } else {
            Err(Ended)
        }
    }
}

/// The first of `held` that fit in a message.
fn first_that_fit(mut held: Lines) -> Lines {
    held.lines.truncate(fitting(held.lines.iter()));
    held
}

/// The last of `held` that fit in a message.
fn last_that_fit(mut held: Lines) -> Lines {
    let dropped = held.lines.len() - fitting(held.lines.iter().rev());
    held.lines.drain(..dropped);
    held.first += dropped as u64;
    held
}

/// How many of `lines`, from the first on, hold at most [`MAX_TEXT`]
/// together. The reader cuts each to far less, so one always fits.
fn fitting<'a>(lines: impl Iterator<Item = &'a GateLogLine>) -> usize {
    lines
        .scan(0, |held, line| {
            *held += line.text.len();
            (*held <= MAX_TEXT).then_some(())
        })
        .count()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect/panic; failure messages aid debugging"
)]
mod tests {
    use protocol::GateLogLineKind;

    use super::*;
    use crate::file_fetch::test_support::TestDir;
    use crate::file_tail::hooks::OpenHold;

    /// How long a test waits before it calls itself hung.
    const HANG_GUARD: Duration = Duration::from_secs(120);

    /// A view served on a task of its own, with the log's folder.
    struct Served {
        _folder: TestDir,
        requests: mpsc::UnboundedSender<Request>,
        sent: mpsc::Receiver<DaemonMessage>,
        cancel: CancellationToken,
        task: JoinHandle<()>,
    }

    /// Serve a view of `path` in `folder` with `asked` waiting before its
    /// first round, so that round takes all of it.
    fn serve_asked(folder: TestDir, path: PathBuf, asked: Vec<Request>) -> Served {
        let (requests, waiting) = mpsc::unbounded_channel();
        for request in asked {
            assert!(requests.send(request).is_ok(), "the channel is open");
        }
        let (tx, sent) = mpsc::channel(16);
        let cancel = CancellationToken::new();
        let view = View {
            pid: 7,
            started: Utc::now(),
            path,
        };
        let task = tokio::spawn(serve(view, waiting, tx, cancel.clone()));
        Served {
            _folder: folder,
            requests,
            sent,
            cancel,
            task,
        }
    }

    /// A view of a log named `name` holding the command's lines `texts`.
    fn serve_log(name: &str, texts: &[&str], asked: Vec<Request>) -> Served {
        let folder = TestDir::new("gate-view-find");
        let path = folder.path().join(name);
        let log: Vec<String> = texts
            .iter()
            .map(|text| format!("2026-11-05T10:00:00Z out {text}\n"))
            .collect();
        std::fs::write(&path, log.concat()).expect("write the log");
        serve_asked(folder, path, asked)
    }

    impl Served {
        /// The next message, in short: its kind and what it answers.
        async fn next(&mut self) -> String {
            let sent = tokio::time::timeout(HANG_GUARD, self.sent.recv())
                .await
                .expect("hung waiting for a message")
                .expect("the view goes on");
            match sent {
                DaemonMessage::GateLogLines {
                    first,
                    lines,
                    request_id,
                    ..
                } => {
                    assert!(lines.iter().all(|l| l.kind == GateLogLineKind::Command));
                    format!("lines {request_id:?} {first}+{}", lines.len())
                }
                DaemonMessage::GateLogOutline { .. } => "outline".to_owned(),
                DaemonMessage::GateLogMatches {
                    request_id,
                    lines,
                    searched,
                    more,
                    ..
                } => format!("matches {request_id} {lines:?} {searched} {more}"),
                DaemonMessage::Error {
                    code, request_id, ..
                } => format!("error {code:?} {request_id:?}"),
                other => panic!("not a view's message: {other:?}"),
            }
        }

        async fn assert_next(&mut self, expected: &[&str]) {
            for message in expected {
                assert_eq!(self.next().await, *message);
            }
        }
    }

    fn find(query: &str, from: u64, id: &str) -> Request {
        Request::Find(FindRequest {
            query: query.to_owned(),
            from,
            tag: id.to_owned(),
        })
    }

    fn range(first: u64, count: u32, id: &str) -> Request {
        Request::Lines(LineRequest {
            first,
            count,
            tag: id.to_owned(),
        })
    }

    #[tokio::test]
    async fn a_search_is_answered_after_the_lines_and_the_outline() {
        let mut view = serve_log("run.log", &["a", "hit"], vec![find("hit", 0, "f1")]);
        view.assert_next(&["lines None 0+2", "outline", "matches f1 [1] 2 false"])
            .await;
    }

    #[tokio::test]
    async fn only_the_newest_of_the_searches_waiting_is_answered() {
        let asked = vec![find("a", 0, "f1"), find("b", 0, "f2"), find("hit", 0, "f3")];
        let mut view = serve_log("run.log", &["a", "b", "hit"], asked);
        view.assert_next(&["lines None 0+3", "outline", "matches f3 [2] 3 false"])
            .await;
        assert!(view.requests.send(range(0, 1, "r1")).is_ok());
        view.assert_next(&["lines Some(\"r1\") 0+1"]).await;
    }

    #[tokio::test]
    async fn a_search_and_a_range_of_one_round_are_both_answered() {
        let asked = vec![find("hit", 0, "f1"), range(1, 1, "r1")];
        let mut view = serve_log("run.log", &["a", "hit"], asked);
        view.assert_next(&[
            "lines None 0+2",
            "outline",
            "lines Some(\"r1\") 1+1",
            "matches f1 [1] 2 false",
        ])
        .await;
    }

    #[tokio::test]
    async fn an_empty_query_is_answered_with_where_it_began() {
        let mut view = serve_log("run.log", &["a"], vec![find("", 5, "f1")]);
        view.assert_next(&["lines None 0+1", "outline", "matches f1 [] 5 false"])
            .await;
    }

    #[tokio::test]
    async fn a_missing_log_answers_a_search_with_no_lines() {
        let folder = TestDir::new("gate-view-find-missing");
        let path = folder.path().join("run.log");
        let mut view = serve_asked(folder, path, vec![find("a", 3, "f1")]);
        view.assert_next(&["matches f1 [] 3 false"]).await;
    }

    #[tokio::test]
    async fn a_log_that_cannot_be_read_refuses_the_search() {
        let folder = TestDir::new("gate-view-find-unread");
        let path = folder.path().to_owned();
        let mut view = serve_asked(folder, path, vec![find("a", 0, "f1")]);
        view.assert_next(&["error Some(\"invalid_request\") Some(\"f1\")"])
            .await;
    }

    #[tokio::test]
    async fn a_view_cancelled_during_a_search_sends_no_answer() {
        let hold = OpenHold::new("find-cancelled.log");
        let mut view = serve_log("find-cancelled.log", &["a"], vec![find("a", 0, "f1")]);
        tokio::time::timeout(HANG_GUARD, hold.entered())
            .await
            .expect("hung: the log was never opened");
        view.cancel.cancel();
        tokio::time::timeout(HANG_GUARD, &mut view.task)
            .await
            .expect("hung: the view waited for its round")
            .expect("the view does not panic");
        assert!(view.sent.recv().await.is_none(), "nothing was sent");
        drop(hold);
    }
}
