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

use super::reader::{Lines, News, RangeRequest, Reader, Round};
use crate::file_fetch::send_unless_cancelled;
use crate::file_tail::{POLL, STEP_BOUND, continue_after_wait, locate, start_watcher};

/// The shortest time between two outlines, but for a reset's.
const OUTLINE_EVERY: Duration = Duration::from_secs(1);
/// The most bytes of text one message's lines hold together.
const MAX_TEXT: usize = 256 * 1024;

/// A wish for some lines, answered with its `request_id`.
pub(crate) type LineRequest = RangeRequest<String>;

/// The log a view reads and the run its messages name.
pub(crate) struct View {
    pub(crate) pid: u32,
    pub(crate) started: DateTime<Utc>,
    /// The log, a path [`locate`] takes.
    pub(crate) path: PathBuf,
}

/// Serve `view` until `cancel` fires or `tx` closes: what is new in the
/// log, and each of `requests`. A missing log is waited for. Each round runs
/// on a blocking thread, one at a time: one that has not returned within
/// [`STEP_BOUND`] is left running and waited for again on the next turn, and
/// `cancel` ends the view without waiting for it.
pub(crate) async fn serve(
    view: View,
    mut requests: mpsc::UnboundedReceiver<LineRequest>,
    tx: mpsc::Sender<DaemonMessage>,
    cancel: CancellationToken,
) {
    let (wake_tx, mut wake) = mpsc::unbounded_channel();
    let mut watcher: Option<RecommendedWatcher> = None;
    let mut poll = tokio::time::interval(POLL);
    let mut waiting = Vec::new();
    let mut pending: Option<Step> = None;
    let mut viewer = Viewer::new(view, tx, cancel.clone());
    loop {
        let mut step = pending.take().unwrap_or_else(|| {
            while let Ok(request) = requests.try_recv() {
                waiting.push(request);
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
            Some(request) = requests.recv() => waiting.push(request),
        }
        if cancel.is_cancelled() {
            return;
        }
    }
}

/// A blocking round under way, and what it was asked.
struct Step {
    asked: Vec<LineRequest>,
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
        asked: Vec<LineRequest>,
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
    async fn send(&mut self, round: Round<String>, asked: Vec<LineRequest>) -> Result<(), Ended> {
        match round {
            Round::Read(news) => self.send_news(news).await,
            Round::Missing => {
                for request in asked {
                    let none = Lines {
                        first: request.first,
                        lines: Vec::new(),
                    };
                    self.push_lines(none, 0, false, Some(request.tag)).await?;
                }
                Ok(())
            }
            Round::Failed(why) => self.fail(asked, why).await,
        }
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
        Ok(())
    }

    /// Log `why` the log was not read and refuse each of `asked` with it.
    async fn fail(&mut self, asked: Vec<LineRequest>, why: String) -> Result<(), Ended> {
        self.note(&why);
        for request in asked {
            self.push(DaemonMessage::Error {
                message: why.clone(),
                code: Some(INVALID_REQUEST.to_owned()),
                request_id: Some(request.tag),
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
