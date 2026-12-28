//! `rt-tracer relay`: the resident process agent hooks post their events to.
//!
//! It listens on a fixed loopback port, answers a hook's POST with an empty
//! 200 as soon as it has read the body, and hands each session's events on in
//! order to the daemon the config folder's `daemon.json` names. The agent never
//! waits for the daemon, and never sees an error when there is none: the event
//! is dropped, as the command shim (see `hook`) drops it.
//!
//! - `listen` accepts connections and answers them,
//! - `request` reads a request and decides whether it is a hook's,
//! - `queue` stamps the events and decides which goes next,
//! - `control` answers `status`, `quit` and `take` on a private channel,
//! - `give` hands the listener over to the newer relay that sent `take`,
//! - `take` takes the listener over from the relay that serves,
//! - `peer` watches the other relay's process in a handover, and can end it,
//! - `transfer` moves the listening socket to another process.
//!
//! One relay runs per port. A starter holds `relay-<port>.lock` in the config
//! folder until it serves, and whoever finds the lock free asks the control
//! channel for a relay that serves already. With `--replace` it takes over from
//! one of another build. Its log never holds a body, a header's
//! value or the daemon's token, and what a request can make it log is counted
//! and written ever more rarely, since any local user can send one.

mod control;
mod give;
mod listen;
mod peer;
mod queue;
mod request;
mod take;
mod transfer;

use crate::hook::{self, Event, Outcome};
use anyhow::{Context as _, anyhow};
use clap::Parser;
use control::Holder;
use give::Refusal;
use queue::{Arrival, Dropped, Queues, Ready, Reason};
use request::{Request, Session};
use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{Notify, Semaphore, watch};
use tracing::{error, info, warn};

/// The log is started afresh, the old one kept beside it, over this size.
const LOG_LIMIT: u64 = 1024 * 1024;

/// The relay mostly waits, so it needs few threads of its own.
const WORKER_THREADS: usize = 2;

/// The command line after `rt-tracer`.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "rt-tracer relay",
    about = "rustling-tulip hook relay: takes hook events on a loopback port and hands them to the daemon"
)]
struct Args {
    /// The folder whose `daemon.json` names the daemon.
    #[arg(long)]
    config_dir: PathBuf,

    /// The loopback port hooks post to.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    port: u16,

    /// Names this build in the `status` answer.
    #[arg(long)]
    build: String,

    /// Take over from a relay of another build that serves the port.
    #[arg(long)]
    replace: bool,
}

/// How the process ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    /// It was asked to quit, or it gave its listener to a newer relay.
    Quit,
    Failed,
    /// Another relay serves or is starting.
    AlreadyRunning,
    /// Something that is not a relay of this config folder holds the port.
    PortHeld,
    /// It was started elevated: an ordinary process must not feed one.
    Elevated,
    /// Something that is not a relay of this user holds the control channel's
    /// name.
    ChannelHeld,
    /// Whatever holds the control channel does not answer.
    Unanswered,
    /// The relay that serves did not hand over, and serves on.
    NotHandedOver,
}

impl Exit {
    fn code(self) -> i32 {
        match self {
            Self::Quit => 0,
            Self::Failed => 1,
            Self::AlreadyRunning => 3,
            Self::PortHeld => 4,
            Self::Elevated => 5,
            Self::ChannelHeld => 6,
            Self::Unanswered => 7,
            Self::NotHandedOver => 8,
        }
    }
}

/// Why the relay could not serve.
#[derive(Debug)]
struct Stop {
    exit: Exit,
    cause: anyhow::Error,
}

impl From<anyhow::Error> for Stop {
    fn from(cause: anyhow::Error) -> Self {
        Self {
            exit: Exit::Failed,
            cause,
        }
    }
}

/// The relay's waits.
#[derive(Debug, Clone, Copy)]
struct Timing {
    /// A request must have arrived whole within this.
    request: Duration,
    /// How long the peer has to close its side after the answer.
    linger: Duration,
    /// How long an event has to reach the daemon.
    budget: Duration,
    /// How long the relay that may already serve has to take a connection and
    /// say so.
    find: Duration,
    /// How long a new relay has to adopt the listener it is offered.
    adopted: Duration,
    /// How long a new relay has to serve once this one accepts no more.
    serving: Duration,
    /// How long a process the system agreed to end is waited for: after this,
    /// it is taken to run no more code.
    peer_end: Duration,
    /// How long an old relay has for each answer before it lets go.
    answer: Duration,
    /// How long an old relay's process has to end once this one serves.
    old_end: Duration,
    /// How often an old relay's channel name is tried for.
    name: Duration,
}

impl Timing {
    const STANDARD: Self = Self {
        request: Duration::from_secs(2),
        linger: Duration::from_secs(1),
        budget: hook::BUDGET,
        find: Duration::from_secs(2),
        adopted: Duration::from_secs(1),
        serving: Duration::from_secs(1),
        peer_end: Duration::from_millis(500),
        answer: Duration::from_secs(2),
        old_end: Duration::from_secs(10),
        name: Duration::from_millis(100),
    };
}

/// Sends one event, by its deadline at the latest. Runs on a blocking thread.
type Deliver = Arc<dyn Fn(&Event, Instant) -> Outcome + Send + Sync>;

/// Runs the relay for an argument list that starts with `relay`, and returns
/// the process's exit code.
pub(crate) fn run(argv: impl Iterator<Item = OsString>) -> i32 {
    run_as(argv, is_elevated(), Timing::STANDARD, &mut io::stderr())
}

/// [`run`], for a process that is `elevated` or not, with these waits and this
/// `stderr`.
fn run_as(
    argv: impl Iterator<Item = OsString>,
    elevated: anyhow::Result<bool>,
    timing: Timing,
    stderr: &mut impl Write,
) -> i32 {
    match Args::try_parse_from(argv) {
        Ok(config) => run_with(config, elevated, timing, stderr).code(),
        Err(err) => {
            // Nothing is left to tell when stderr is gone too.
            let _ = err.print();
            let is_error = err.use_stderr();
            if is_error { Exit::Failed } else { Exit::Quit }.code()
        }
    }
}

fn run_with(
    mut config: Args,
    elevated: anyhow::Result<bool>,
    timing: Timing,
    stderr: &mut impl Write,
) -> Exit {
    // Before the log is opened: a file an elevated process creates could keep
    // an ordinary relay out.
    match elevated {
        Ok(false) => {}
        Ok(true) => return Exit::Elevated,
        Err(err) => return fail_unlogged(stderr, &err.context("check for elevation")),
    }
    match std::path::absolute(&config.config_dir) {
        Ok(config_dir) => config.config_dir = config_dir,
        Err(err) => {
            let cause = anyhow::Error::from(err).context("resolve the config folder");
            return fail_unlogged(stderr, &cause);
        }
    }
    #[cfg(unix)]
    let raised = raise_open_file_limit();
    let found = take_lock(&config).and_then(|lock| {
        let place = find_place(&config, timing.find)?;
        Ok((lock, place))
    });
    let is_alone = matches!(found, Ok((_, Place::Free)));
    let log = start_log(&config.config_dir, is_alone);
    #[cfg(unix)]
    if let Err(err) = raised {
        warn!(?err, "relay: could not raise the limit of open files");
    }
    let served = found.and_then(|(lock, place)| {
        let start = Start { lock, place, log };
        serve_here(config, start, timing)
    });
    match served {
        Ok(exit) => exit,
        Err(stop) => {
            error!(exit = ?stop.exit, "relay: not serving: {:#}", stop.cause);
            stop.exit
        }
    }
}

/// Fails for `cause`, which stderr is told because there is no log yet.
fn fail_unlogged(stderr: &mut impl Write, cause: &anyhow::Error) -> Exit {
    // Nothing is left to tell when stderr is gone too.
    let _ = writeln!(stderr, "rt-tracer relay: {cause:#}");
    Exit::Failed
}

/// What a starter that holds the lock found on the control channel.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// Nobody.
    Free,
    /// A relay of another build, which this one is to replace, and the process
    /// it says it is.
    Taken { pid: Option<u32> },
}

/// What a relay starts with.
struct Start {
    lock: File,
    place: Place,
    /// The log, unless stderr stands in for it.
    log: Option<Log>,
}

/// Serves from the config folder: a relay left in the folder it was started
/// from would keep that folder from being removed.
fn serve_here(config: Args, start: Start, timing: Timing) -> Result<Exit, Stop> {
    std::env::set_current_dir(&config.config_dir).context("enter the config folder")?;
    let config_dir = config.config_dir.clone();
    let deliver: Deliver =
        Arc::new(move |event, deadline| hook::deliver(&config_dir, event, deadline));
    serve_on_runtime(config, start, timing, deliver)
}

/// Serves on a runtime of its own. The lock is let go once the relay has the
/// port and the control channel: a starter that takes it from then on finds
/// this relay there.
fn serve_on_runtime(
    config: Args,
    start: Start,
    timing: Timing,
    deliver: Deliver,
) -> Result<Exit, Stop> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKER_THREADS)
        .enable_all()
        .build()
        .context("build the tokio runtime")?;
    let served = runtime.block_on(async {
        if let Place::Taken { pid } = start.place {
            return take::take_over(config, start, pid, timing, deliver).await;
        }
        let relay = Relay::start(config, timing, deliver)?;
        drop(start);
        Ok(relay.serve().await)
    });
    drop(runtime);
    served
}

/// The most files the relay needs open: two for each of its connections, and
/// plenty to spare.
#[cfg(unix)]
const OPEN_FILES: libc::rlim_t = 4096;

/// Lets this process have up to [`OPEN_FILES`] files open, or as many as the
/// system allows it: macOS starts one with a limit of 256.
#[cfg(unix)]
fn raise_open_file_limit() -> io::Result<()> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is writable for the call.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let wanted = limit.rlim_max.min(OPEN_FILES);
    if limit.rlim_cur >= wanted {
        return Ok(());
    }
    limit.rlim_cur = wanted;
    // SAFETY: the call only reads `limit`.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn is_elevated() -> anyhow::Result<bool> {
    Ok(crate::pipe_security::read_own_token()?.elevated)
}

#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "reading the token can fail on Windows"
)]
fn is_elevated() -> anyhow::Result<bool> {
    Ok(effective_user() == 0)
}

/// The user this process acts as.
#[cfg(unix)]
fn effective_user() -> u32 {
    // SAFETY: the call takes nothing, touches no memory and cannot fail.
    unsafe { libc::geteuid() }
}

/// Takes the lock that lets one process at a time start a relay on this port and
/// config folder, or have one quit. It is held until the relay serves, and the
/// system frees it when this process ends before that.
fn take_lock(config: &Args) -> Result<File, Stop> {
    let path = config
        .config_dir
        .join(format!("relay-{}.lock", config.port));
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Stop {
            exit: Exit::AlreadyRunning,
            cause: anyhow!("another relay is starting: it holds {}", path.display()),
        }),
        Err(TryLockError::Error(err)) => {
            let cause = anyhow::Error::from(err).context(format!("lock {}", path.display()));
            Err(cause.into())
        }
    }
}

/// Finds out within `wait` whether this relay may have the control channel of
/// its port, at once or by taking over. Must not run inside a tokio runtime.
fn find_place(config: &Args, wait: Duration) -> Result<Place, Stop> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build a tokio runtime")?;
    let holder = runtime
        .block_on(control::find(config.port, wait))
        .context("look for a relay that already serves")?;
    let (exit, cause) = match holder {
        Holder::Nobody => return Ok(Place::Free),
        Holder::Relay { build, pid } if config.replace && build != config.build => {
            return Ok(Place::Taken { pid });
        }
        Holder::Relay { build, .. } => (
            Exit::AlreadyRunning,
            anyhow!("a relay already serves: build {build:?}"),
        ),
        Holder::Other => (
            Exit::ChannelHeld,
            anyhow!("something that is no relay of this user holds the control channel"),
        ),
        Holder::Silent => (
            Exit::Unanswered,
            anyhow!("whatever holds the control channel does not answer"),
        ),
    };
    Err(Stop { exit, cause })
}

/// The log file, which can be started afresh while it is written.
#[derive(Clone)]
struct Log {
    path: PathBuf,
    file: Arc<Mutex<File>>,
}

impl Log {
    fn open(path: PathBuf) -> io::Result<Self> {
        let file = Arc::new(Mutex::new(open_log(&path)?));
        Ok(Self { path, file })
    }

    /// Sets a full log aside and goes on in a new one. Only a relay that has
    /// taken over may do that here: until then the old one writes the log too.
    fn set_aside_when_full(&self) -> io::Result<()> {
        let mut file = lock(&self.file);
        set_full_log_aside(&self.path)?;
        *file = open_log(&self.path)?;
        Ok(())
    }
}

impl Write for Log {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        lock(&self.file).write(line)
    }

    /// Holds the lock for the whole line, so that no two mix.
    fn write_all(&mut self, line: &[u8]) -> io::Result<()> {
        lock(&self.file).write_all(line)
    }

    fn flush(&mut self) -> io::Result<()> {
        lock(&self.file).flush()
    }
}

fn open_log(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// Logs to `relay.log` in `config_dir` and returns that log, or logs to stderr
/// when it cannot be opened. Only a relay that holds the lock and found no other may set a full log
/// aside: another one may be writing it.
fn start_log(config_dir: &Path, is_alone: bool) -> Option<Log> {
    let path = config_dir.join("relay.log");
    let set_aside = if is_alone {
        set_full_log_aside(&path)
    } else {
        Ok(())
    };
    let builder = tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .compact();
    let log = match Log::open(path.clone()) {
        Ok(log) => {
            let writer = log.clone();
            builder.with_writer(move || writer.clone()).init();
            Some(log)
        }
        Err(err) => {
            builder.with_writer(io::stderr).init();
            warn!(?err, "relay: could not open {}", path.display());
            None
        }
    };
    if let Err(err) = set_aside {
        warn!(?err, "relay: could not set the full log aside");
    }
    log
}

fn set_full_log_aside(path: &Path) -> io::Result<()> {
    match std::fs::metadata(path) {
        Ok(log) if log.len() > LOG_LIMIT => std::fs::rename(path, path.with_extension("log.1")),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// A relay that holds its port and its control channel. Whoever starts it holds
/// the lock.
struct Relay {
    listener: Arc<TcpListener>,
    control: control::Channel,
    shared: Arc<Shared>,
}

impl Relay {
    /// Takes the port and the control channel; hooks that connect from here on
    /// wait for [`Relay::serve`]. Must run inside the tokio runtime.
    fn start(config: Args, timing: Timing, deliver: Deliver) -> Result<Self, Stop> {
        let port = config.port;
        let listener = listen::bind(port).map_err(|err| Stop {
            exit: if listen::is_port_held(&err) {
                Exit::PortHeld
            } else {
                Exit::Failed
            },
            cause: anyhow::Error::from(err).context(format!("listen on 127.0.0.1:{port}")),
        })?;
        let control = control::open(port).map_err(|err| Stop {
            exit: if control::is_taken(&err) {
                Exit::ChannelHeld
            } else {
                Exit::Failed
            },
            cause: err.context("open the control channel"),
        })?;
        let listener = Arc::new(listener);
        let shared = Shared::new(config, timing, deliver, Arc::downgrade(&listener));
        shared.announce();
        Ok(Self {
            listener,
            control,
            shared: Arc::new(shared),
        })
    }

    /// Serves until told to end.
    async fn serve(self) -> Exit {
        let control = control::serve(self.control, Arc::clone(&self.shared));
        serve_beside(control, self.listener, self.shared).await
    }
}

/// Serves `listener`, with `control` running beside it, until asked to quit,
/// then answers the connections it accepted, sends what is queued and lets go of
/// everything it holds. A handover does all that itself before it lets this end.
async fn serve_beside(
    control: impl Future<Output = ()> + Send + 'static,
    listener: Arc<TcpListener>,
    shared: Arc<Shared>,
) -> Exit {
    let mut want = shared.want.subscribe();
    let control = tokio::spawn(control);
    let is_quit = loop {
        listen::accept_while_wanted(&listener, &shared, &mut want).await;
        shared.accepting.send_replace(false);
        let decided = want.wait_for(|want| *want != Want::Pause).await;
        match decided.map_or(Want::Quit, |want| *want) {
            Want::Accept | Want::Pause => shared.accepting.send_replace(true),
            Want::Quit => break true,
            Want::Leave => break false,
        };
    };
    if is_quit {
        // Whoever connects from here on is refused at once, not left waiting.
        drop(listener);
        shared.finish_accepted().await;
    }
    control.abort();
    // Always the cancellation: the channel is closed once it is reported.
    let _ = control.await;
    info!("relay: quit");
    Exit::Quit
}

/// Counts one kind of thing that requests make the relay log.
#[derive(Default)]
struct Count(AtomicU64);

impl Count {
    /// Counts one more; the count when it is to be logged, at every power of
    /// two, so a flood of requests leaves a few lines.
    fn add(&self) -> Option<u64> {
        let count = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        count.is_power_of_two().then_some(count)
    }
}

/// How often each kind of thing a request can cause has happened.
#[derive(Default)]
struct Counts {
    unusable_id: Count,
    too_large: Count,
    full: Count,
    expired: Count,
    reached: Count,
    not_reached: Count,
    delivery_failed: Count,
    accept_failed: Count,
    control_accept_failed: Count,
}

/// What the accept loop is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Accept,
    /// Accept nothing until told what is next.
    Pause,
    /// Accept no more, finish what was accepted and end.
    Quit,
    /// End: everything is finished.
    Leave,
}

/// What the control clients have made the relay do. A quit and a handover
/// exclude each other, and so do two handovers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Serving,
    HandingOver,
    Quitting,
}

/// What the relay's tasks share.
struct Shared {
    config: Args,
    timing: Timing,
    deliver: Deliver,
    queues: Mutex<Queues>,
    /// One permit per connection being served.
    connections: Arc<Semaphore>,
    /// The listener, for as long as the relay keeps it.
    listener: Weak<TcpListener>,
    phase: Mutex<Phase>,
    want: watch::Sender<Want>,
    /// Whether the accept loop runs.
    accepting: watch::Sender<bool>,
    /// Told whenever nothing is left to send.
    idle: Notify,
    last_outcome: Mutex<Option<Outcome>>,
    counts: Counts,
}

impl Shared {
    fn new(config: Args, timing: Timing, deliver: Deliver, listener: Weak<TcpListener>) -> Self {
        let queues = Queues::new(Some(Instant::now()), timing.budget);
        Self {
            config,
            timing,
            deliver,
            queues: Mutex::new(queues),
            connections: Arc::new(Semaphore::new(listen::CONNECTION_LIMIT as usize)),
            listener,
            phase: Mutex::new(Phase::Serving),
            want: watch::Sender::new(Want::Accept),
            accepting: watch::Sender::new(true),
            idle: Notify::new(),
            last_outcome: Mutex::new(None),
            counts: Counts::default(),
        }
    }

    /// What a relay shares that may not accept yet, nor forward what it will
    /// have accepted.
    fn waiting(
        config: Args,
        timing: Timing,
        deliver: Deliver,
        listener: Weak<TcpListener>,
    ) -> Self {
        let queues = Queues::new(None, timing.budget);
        Self {
            queues: Mutex::new(queues),
            want: watch::Sender::new(Want::Pause),
            ..Self::new(config, timing, deliver, listener)
        }
    }

    /// Logs that this relay serves from now on.
    fn announce(&self) {
        info!(
            port = self.config.port,
            build = self.config.build,
            version = env!("CARGO_PKG_VERSION"),
            pid = std::process::id(),
            "relay: serving"
        );
    }

    /// Stamps every event above `last`.
    fn stamp_above(&self, last: u128) {
        lock(&self.queues).stamp_above(last);
    }

    /// Lets the events go that came in so far, and all later ones.
    fn open_forwarding(self: &Arc<Self>) {
        lock(&self.queues).open(Instant::now());
        self.forward();
    }

    /// Claims the relay for a handover, until [`Shared::end_handover`].
    fn begin_handover(&self) -> Result<(), Refusal> {
        let mut phase = lock(&self.phase);
        match *phase {
            Phase::Serving => {
                *phase = Phase::HandingOver;
                Ok(())
            }
            Phase::HandingOver => Err(Refusal::Busy),
            Phase::Quitting => Err(Refusal::Quitting),
        }
    }

    /// The handover failed and changes nothing any more.
    fn end_handover(&self) {
        *lock(&self.phase) = Phase::Serving;
    }

    /// Claims the relay for a quit, for good. Asking twice does no harm.
    fn begin_quit(&self) -> Result<(), Refusal> {
        let mut phase = lock(&self.phase);
        if *phase == Phase::HandingOver {
            return Err(Refusal::Busy);
        }
        *phase = Phase::Quitting;
        Ok(())
    }

    /// Has the relay finish and end, after [`Shared::begin_quit`].
    fn quit(&self) {
        self.want.send_replace(Want::Quit);
    }

    /// Has the relay end at once: the handover has finished everything.
    fn leave(&self) {
        self.want.send_replace(Want::Leave);
    }

    /// Ends the accept loop; [`Shared::accept_loop_ended`] tells when it has.
    fn stop_accepting(&self) {
        self.want.send_replace(Want::Pause);
    }

    fn accept_again(&self) {
        self.want.send_replace(Want::Accept);
    }

    async fn accept_loop_ended(&self) {
        // An error is impossible: the sender is in `self`.
        let _ = self.accepting.subscribe().wait_for(|runs| !runs).await;
    }

    /// Waits until every accepted connection is answered and every event that
    /// came of them is sent or dropped.
    async fn finish_accepted(&self) {
        // Every permit back means every accepted connection was answered.
        let all = self.connections.acquire_many(listen::CONNECTION_LIMIT);
        drop(all.await);
        self.drained().await;
    }

    /// Stamps and queues the event of a request about to be answered with 200,
    /// or drops it when it has no session or no usable body.
    fn take_in(self: &Arc<Self>, request: Request) {
        let session_id = match request.session {
            Session::Named(session_id) => session_id,
            // The usual case for an agent outside the app: not worth a word.
            Session::Outside => return,
            Session::Unsafe => {
                if let Some(count) = self.counts.unusable_id.add() {
                    warn!(count, "relay: dropped an event with an unusable session id");
                }
                return;
            }
        };
        let Some(body) = request.body else {
            if let Some(count) = self.counts.too_large.add() {
                warn!(count, "relay: dropped an event over the size limit");
            }
            return;
        };
        let arrival = Arrival {
            session_id,
            source: request.source,
            body,
        };
        let dropped = {
            // The clock is read under the lock, so stamps follow queue order.
            let mut queues = lock(&self.queues);
            queues.push(arrival, hook::unix_nanos(), Instant::now())
        };
        self.note_dropped(&dropped);
        self.forward();
    }

    /// Starts sending every event that may go now.
    fn forward(self: &Arc<Self>) {
        loop {
            let (ready, dropped) = lock(&self.queues).take(Instant::now());
            self.note_dropped(&dropped);
            let Some(ready) = ready else {
                break;
            };
            tokio::spawn(Arc::clone(self).send(ready));
        }
        if lock(&self.queues).is_empty() {
            self.idle.notify_waiters();
        }
    }

    /// Sends one event, then whatever may go after it.
    async fn send(self: Arc<Self>, ready: Ready) {
        let Ready { event, deadline } = ready;
        let session_id = event.session_id.clone();
        let deliver = Arc::clone(&self.deliver);
        match tokio::task::spawn_blocking(move || deliver(&event, deadline)).await {
            Ok(outcome) => self.note_outcome(outcome),
            Err(err) => {
                if let Some(count) = self.counts.delivery_failed.add() {
                    error!(count, ?err, "relay: a delivery failed");
                }
            }
        }
        lock(&self.queues).finish(&session_id);
        self.forward();
    }

    /// Logs an outcome that differs from the last one: with no daemon running,
    /// every event ends the same way. Each direction has a count of its own,
    /// since the changes alternate and a shared one would only ever log one.
    fn note_outcome(&self, outcome: Outcome) {
        if lock(&self.last_outcome).replace(outcome) == Some(outcome) {
            return;
        }
        if outcome == Outcome::Posted {
            if let Some(count) = self.counts.reached.add() {
                info!(count, "relay: events reach the daemon");
            }
        } else if let Some(count) = self.counts.not_reached.add() {
            warn!(count, ?outcome, "relay: events do not reach the daemon");
        }
    }

    fn note_dropped(&self, dropped: &[Dropped]) {
        for Dropped { reason, .. } in dropped {
            let counter = match reason {
                Reason::Full => &self.counts.full,
                Reason::Expired => &self.counts.expired,
            };
            if let Some(count) = counter.add() {
                warn!(count, ?reason, "relay: dropped an event");
            }
        }
    }

    fn note_control_accept_failure(&self, err: &io::Error) {
        if let Some(count) = self.counts.control_accept_failed.add() {
            warn!(count, ?err, "relay: control accept failed; retrying");
        }
    }

    fn note_accept_failure(&self, err: &io::Error) {
        if let Some(count) = self.counts.accept_failed.add() {
            warn!(count, ?err, "relay: accept failed; retrying");
        }
    }

    /// Waits until nothing is queued or on its way.
    async fn drained(&self) {
        loop {
            let idle = self.idle.notified();
            if lock(&self.queues).is_empty() {
                return;
            }
            idle.await;
        }
    }
}

/// Locks `mutex`; what it guards stays usable after a panic elsewhere.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod process_tests;

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail loudly on setup errors"
)]
mod tests {
    use super::control::client::Client;
    use super::*;
    use crate::hook::tests::{
        FakeDaemon, UnprovenFake, correct_proof, proof_answer, write_daemon_json,
    };
    use std::sync::mpsc::Sender;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use tokio::task::JoinHandle;

    pub(super) const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const TOKEN: &str = "tok-relay";

    /// Hang guards, never must-beat bounds: no passing run waits one out.
    pub(super) const PATIENT: Timing = Timing {
        request: GUARD,
        linger: GUARD,
        budget: GUARD,
        find: GUARD,
        adopted: GUARD,
        serving: GUARD,
        peer_end: GUARD,
        answer: GUARD,
        old_end: GUARD,
        name: Duration::from_millis(20),
    };
    const GUARD: Duration = Duration::from_secs(600);

    /// An event on its way to the daemon, held there until `release` is used or
    /// dropped.
    pub(super) struct Delivery {
        session_id: String,
        pub(super) body: String,
        pub(super) stamp: u128,
        release: Sender<()>,
    }

    /// A delivery that hands each event to the test and waits for its release.
    pub(super) fn held_delivery() -> (Deliver, UnboundedReceiver<Delivery>) {
        let (deliveries, received) = unbounded_channel();
        let deliver = move |event: &Event, _: Instant| {
            let (release, released) = std::sync::mpsc::channel();
            let delivery = Delivery {
                session_id: event.session_id.clone(),
                body: String::from_utf8_lossy(&event.body).into_owned(),
                stamp: event.stamp,
                release,
            };
            if deliveries.send(delivery).is_ok() {
                // An error is the test dropping the delivery, which releases it.
                let _ = released.recv();
            }
            Outcome::Posted
        };
        (Arc::new(deliver), received)
    }

    pub(super) fn scratch_dir(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tmp/relay-tests")
            .join(format!("{name}-{}", hook::unix_nanos()));
        std::fs::create_dir_all(&dir).expect("create the scratch dir");
        dir
    }

    fn config(config_dir: &Path, port: u16) -> Args {
        Args {
            config_dir: config_dir.to_owned(),
            port,
            build: "test-build".to_owned(),
            replace: false,
        }
    }

    /// A port that was free just now. Another process may take it before it is
    /// used, so a held port is only a reason to look again.
    pub(super) fn free_port() -> u16 {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("find a port");
        probe.local_addr().expect("the port").port()
    }

    fn deliver_to(config_dir: &Path) -> Deliver {
        let config_dir = config_dir.to_owned();
        Arc::new(move |event, deadline| hook::deliver(&config_dir, event, deadline))
    }

    /// A relay serving in the background of the test's runtime.
    pub(super) struct Running {
        pub(super) port: u16,
        pub(super) config_dir: PathBuf,
        pub(super) serving: JoinHandle<Exit>,
        pub(super) shared: Arc<Shared>,
    }

    impl Running {
        /// Serves on a free port with waits no passing run waits out.
        pub(super) fn start(config_dir: PathBuf, deliver: &Deliver) -> Self {
            Self::start_with(PATIENT, config_dir, deliver)
        }

        pub(super) fn start_with(timing: Timing, config_dir: PathBuf, deliver: &Deliver) -> Self {
            loop {
                let port = free_port();
                match Relay::start(config(&config_dir, port), timing, Arc::clone(deliver)) {
                    Ok(relay) => {
                        return Self {
                            port,
                            config_dir,
                            shared: Arc::clone(&relay.shared),
                            serving: tokio::spawn(relay.serve()),
                        };
                    }
                    Err(stop) if stop.exit == Exit::PortHeld => {}
                    Err(stop) => panic!("the relay does not start: {stop:?}"),
                }
            }
        }

        pub(super) fn request(&self, session_header: &str, body: &str) -> String {
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-RT-Hook: 1\r\n{session_header}\
                 Content-Length: {}\r\n\r\n{body}",
                self.port,
                body.len()
            )
        }

        pub(super) async fn send(&self, request: &str) -> TcpStream {
            let stream = TcpStream::connect(("127.0.0.1", self.port)).await;
            let mut stream = stream.expect("reach the relay");
            let sent = stream.write_all(request.as_bytes()).await;
            sent.expect("send the request");
            stream
        }

        /// Posts an event of `session` on a connection of its own and expects
        /// the 200.
        pub(super) async fn post(&self, session: &str, body: &str) {
            let header = format!("X-RT-Hook-Session: {session}\r\n");
            let stream = self.send(&self.request(&header, body)).await;
            assert_eq!(answer(stream).await, OK);
        }

        /// Asks for a quit and waits for the relay to end. One that is still
        /// ending a failed handover is asked again.
        pub(super) async fn quit(self) {
            let mut client = Client::connect(self.port).await;
            let busy = serde_json::json!({"type": "refused", "reason": "busy"});
            let quitting = loop {
                let answer = client.ask(r#"{"type":"quit"}"#).await;
                if answer != busy {
                    break answer;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            assert_eq!(quitting, serde_json::json!({"type": "quitting"}));
            let exit = self.serving.await.expect("the relay task");
            assert_eq!(exit.code(), 0);
            let _ = std::fs::remove_dir_all(&self.config_dir);
        }
    }

    /// Everything the relay sends before it closes its side.
    pub(super) async fn answer(mut stream: TcpStream) -> String {
        let mut answer = String::new();
        let read = stream.read_to_string(&mut answer).await;
        read.expect("read the answer");
        answer
    }

    #[tokio::test]
    async fn a_refused_request_gets_an_empty_answer() {
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("refused"), &deliver);
        for (line, status) in [
            ("GET /hook HTTP/1.1", "405 Method Not Allowed"),
            ("POST /other HTTP/1.1", "404 Not Found"),
            ("POST /hook HTTP/1.1", "403 Forbidden"),
            ("nonsense", "400 Bad Request"),
        ] {
            let stream = relay.send(&format!("{line}\r\n\r\n")).await;
            assert_eq!(
                answer(stream).await,
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            );
        }
        relay.quit().await;
        assert!(deliveries.try_recv().is_err(), "nothing was delivered");
    }

    #[tokio::test]
    async fn events_that_cannot_be_passed_on_are_answered_and_dropped() {
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("dropped"), &deliver);
        let too_long = "x".repeat(1024 * 1024 + 1);
        for (header, body) in [
            ("", "{}"),
            ("X-RT-Hook-Session: \r\n", "{}"),
            ("X-RT-Hook-Session: ../evil\r\n", "{}"),
            ("X-RT-Hook-Session: s\r\n", too_long.as_str()),
        ] {
            let stream = relay.send(&relay.request(header, body)).await;
            assert_eq!(answer(stream).await, OK, "{header:?}");
        }

        relay.post("s", "good").await;
        let first = deliveries.recv().await.expect("a delivery");
        assert_eq!(first.body, "good");
        drop(first);
        relay.quit().await;
        assert!(deliveries.try_recv().is_err(), "one event was delivered");
    }

    #[tokio::test]
    async fn a_second_request_on_a_connection_is_not_read() {
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("two-requests"), &deliver);
        let header = "X-RT-Hook-Session: s\r\n";
        let both = relay.request(header, "first") + &relay.request(header, "second");

        let stream = relay.send(&both).await;

        assert_eq!(answer(stream).await, OK);
        relay.post("s", "third").await;
        for body in ["first", "third"] {
            let delivery = deliveries.recv().await.expect("a delivery");
            assert_eq!(delivery.body, body);
        }
        relay.quit().await;
    }

    #[tokio::test]
    async fn a_held_session_keeps_its_order_and_holds_no_other_up() {
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("order"), &deliver);
        relay.post("a", "a1").await;
        let held = deliveries.recv().await.expect("a delivery");
        assert_eq!((held.session_id.as_str(), held.body.as_str()), ("a", "a1"));

        relay.post("a", "a2").await;
        relay.post("b", "b1").await;

        let other = deliveries.recv().await.expect("a delivery");
        assert_eq!(other.body, "b1", "a2 waits for a1, and b1 does not");
        held.release.send(()).expect("release a1");
        let next = deliveries.recv().await.expect("a delivery");
        assert_eq!(next.body, "a2");
        drop((other, next));
        relay.quit().await;
    }

    #[tokio::test]
    async fn the_daemon_gets_the_body_stamp_source_and_session() {
        let daemon = FakeDaemon::answering_for(TOKEN);
        let config_dir = scratch_dir("daemon");
        write_daemon_json(&config_dir, daemon.port, TOKEN);
        let relay = Running::start(config_dir.clone(), &deliver_to(&config_dir));
        let header = "X-RT-Hook-Session: s-1\r\nX-RT-Hook-Source: user\r\n";

        let stream = relay.send(&relay.request(header, "{\"a\": 1}")).await;

        assert_eq!(answer(stream).await, OK);
        relay.quit().await;
        let request = String::from_utf8(daemon.finish()).expect("a UTF-8 request");
        assert!(
            request.starts_with("POST /hook/s-1 HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request.contains("\r\nX-RT-Hook-Source: user\r\n"),
            "{request}"
        );
        assert!(request.ends_with("\r\n\r\n{\"a\": 1}"), "{request}");
        let stamp = request
            .lines()
            .find_map(|line| line.strip_prefix("X-RT-Hook-Time: "))
            .and_then(|stamp| stamp.parse::<u128>().ok());
        assert!(stamp.is_some_and(|stamp| stamp > 0), "{request}");
    }

    #[tokio::test]
    async fn a_listener_that_fails_its_proof_gets_nothing() {
        let fake = UnprovenFake::answering(|challenge| {
            proof_answer(&correct_proof("another token", challenge), "")
        });
        let config_dir = scratch_dir("unproven");
        write_daemon_json(&config_dir, fake.port, TOKEN);
        let relay = Running::start(config_dir.clone(), &deliver_to(&config_dir));

        relay.post("s", "secret").await;

        relay.quit().await;
        assert_eq!(fake.handle.join().expect("the fake listener"), 0);
    }

    #[tokio::test]
    async fn without_a_daemon_the_event_is_dropped() {
        let config_dir = scratch_dir("no-daemon");
        let (outcomes, mut received) = unbounded_channel();
        let real = deliver_to(&config_dir);
        let deliver: Deliver = Arc::new(move |event, deadline| {
            let outcome = real(event, deadline);
            let _ = outcomes.send(outcome);
            outcome
        });
        let relay = Running::start(config_dir, &deliver);

        relay.post("s", "{}").await;

        assert_eq!(received.recv().await, Some(Outcome::Skipped));
        relay.quit().await;
    }

    #[tokio::test]
    async fn the_control_channel_tells_the_status_to_several_clients() {
        let (deliver, _deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("status"), &deliver);
        let mut first = Client::connect(relay.port).await;
        let mut second = Client::connect(relay.port).await;
        let status = serde_json::json!({
            "type": "status",
            "protocol": 1,
            "build": "test-build",
            "version": env!("CARGO_PKG_VERSION"),
            "config_dir": relay.config_dir.to_string_lossy(),
            "port": relay.port,
            "pid": std::process::id(),
        });

        assert_eq!(second.ask(r#"{"type":"status"}"#).await, status);
        assert_eq!(first.ask(r#"{"type":"status","later":1}"#).await, status);
        let unsupported = serde_json::json!({"type": "unsupported"});
        for message in [
            r#"{"type":"later"}"#,
            r#"{"kind":"status"}"#,
            "nonsense",
            "",
        ] {
            assert_eq!(first.ask(message).await, unsupported, "{message}");
        }
        relay.quit().await;
    }

    #[tokio::test]
    async fn a_quit_finishes_what_was_accepted_and_queued() {
        let (deliver, mut deliveries) = held_delivery();
        let mut relay = Running::start(scratch_dir("quit"), &deliver);
        let whole = relay.request("X-RT-Hook-Session: late\r\n", "late");
        let (start, rest) = whole.split_at(whole.len() - 2);
        let mut late = relay.send(start).await;
        // Connections are accepted in order, so once this one is answered the
        // unfinished one before it has been accepted.
        relay.post("s", "s1").await;
        let first = deliveries.recv().await.expect("a delivery");
        relay.post("s", "s2").await;
        let mut client = Client::connect(relay.port).await;
        let quitting = client.ask(r#"{"type":"quit"}"#).await;
        assert_eq!(quitting["type"], "quitting");

        let finish = async {
            late.write_all(rest.as_bytes())
                .await
                .expect("finish the request");
            assert_eq!(answer(late).await, OK);
            let late = deliveries.recv().await.expect("a delivery");
            assert_eq!(late.body, "late");
            drop((late, first));
            let queued = deliveries.recv().await.expect("a delivery");
            assert_eq!(queued.body, "s2");
            queued
        };
        let queued = tokio::select! {
            biased;
            exit = &mut relay.serving => panic!("it ended with work left: {exit:?}"),
            queued = finish => queued,
        };
        drop(queued);
        let exit = relay.serving.await.expect("the relay task");
        assert_eq!(exit.code(), 0);
        let _ = std::fs::remove_dir_all(&relay.config_dir);
    }

    #[tokio::test]
    async fn a_start_while_a_relay_serves_is_told_so() {
        let (deliver, _deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("second"), &deliver);

        assert_eq!(start_finds(relay.port, GUARD).await, Some(3));
        relay.quit().await;
    }

    /// The code a start on `port` exits with for what it finds on the control
    /// channel; `None` when it may go on.
    async fn start_finds(port: u16, wait: Duration) -> Option<i32> {
        let config = config(Path::new("nowhere"), port);
        let found = tokio::task::spawn_blocking(move || find_place(&config, wait)).await;
        let stop = found.expect("the search does not panic").err()?;
        Some(stop.exit.code())
    }

    /// A control channel that no relay serves, and its port.
    pub(super) fn held_channel() -> (u16, control::Channel) {
        loop {
            let port = free_port();
            match control::open(port) {
                Ok(channel) => return (port, channel),
                Err(err) => assert!(control::is_taken(&err), "{err:?}"),
            }
        }
    }

    #[test]
    fn of_two_starts_at_once_the_second_is_told_so() {
        let config = config(&scratch_dir("two-starts"), 1);
        let first = take_lock(&config).expect("the lock is free");
        let stop = take_lock(&config).expect_err("the first start holds the lock");
        assert_eq!(stop.exit.code(), 3);
        drop(first);
        take_lock(&config).expect("the lock is free again");
        let _ = std::fs::remove_dir_all(&config.config_dir);
    }

    #[tokio::test]
    async fn what_holds_the_control_channel_decides_whether_a_relay_starts() {
        let port = free_port();
        assert_eq!(start_finds(port, GUARD).await, None, "nobody is there");

        let (port, _silent) = held_channel();
        // It is never answered, so this wait only ever runs out.
        let short = Duration::from_millis(1);
        assert_eq!(start_finds(port, short).await, Some(7));

        let (port, foreign) = held_channel();
        let foreign = control::client::answer_once(foreign, "{\"type\":\"hello\"}\n");
        let (code, _foreign) = tokio::join!(start_finds(port, GUARD), foreign);
        assert_eq!(code, Some(6), "it is no relay");

        let (port, leaving) = held_channel();
        let leaving = control::client::answer_once(leaving, "");
        let (code, _leaving) = tokio::join!(start_finds(port, GUARD), leaving);
        assert_eq!(code, None, "it left without an answer");
    }

    #[tokio::test]
    async fn a_replacing_start_takes_over_from_another_build_only() {
        let find = async |port: u16, build: &str, wait: Duration| {
            let mut config = config(Path::new("nowhere"), port);
            (config.build, config.replace) = (build.to_owned(), true);
            let found = tokio::task::spawn_blocking(move || find_place(&config, wait)).await;
            let place = found.expect("the search does not panic");
            place.map_err(|stop| stop.exit.code())
        };
        assert_eq!(find(free_port(), "b", GUARD).await, Ok(Place::Free));

        let (deliver, _deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("found"), &deliver);
        assert_eq!(
            find(relay.port, "other", GUARD).await,
            Ok(Place::Taken {
                pid: Some(std::process::id())
            })
        );
        assert_eq!(find(relay.port, "test-build", GUARD).await, Err(3));
        relay.quit().await;

        let (port, _silent) = held_channel();
        // It is never answered, so this wait only ever runs out.
        assert_eq!(find(port, "b", Duration::from_millis(1)).await, Err(7));
        let (port, foreign) = held_channel();
        let foreign = control::client::answer_once(foreign, "{\"type\":\"hello\"}\n");
        let (found, _foreign) = tokio::join!(find(port, "b", GUARD), foreign);
        assert_eq!(found, Err(6));
    }

    #[tokio::test]
    async fn a_port_held_by_something_else_is_told_apart() {
        let foreign = std::net::TcpListener::bind("127.0.0.1:0").expect("a foreign listener");
        let port = foreign.local_addr().expect("its address").port();
        let config_dir = scratch_dir("foreign");
        let (deliver, _deliveries) = held_delivery();

        let started = Relay::start(config(&config_dir, port), PATIENT, deliver);

        let stop = started.err().expect("the relay must not start");
        assert_eq!(stop.exit.code(), 4);
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    #[tokio::test]
    async fn a_control_channel_held_by_something_else_is_told_apart() {
        let config_dir = scratch_dir("channel-held");
        let (deliver, _deliveries) = held_delivery();
        let stop = loop {
            let port = free_port();
            let _foreign = control::open(port).expect("hold the channel's name");
            let started = Relay::start(config(&config_dir, port), PATIENT, Arc::clone(&deliver));
            let stop = started.err().expect("the relay must not start");
            if stop.exit != Exit::PortHeld {
                break stop;
            }
        };
        assert_eq!(stop.exit.code(), 6, "{stop:?}");
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    #[test]
    fn a_count_is_written_at_every_power_of_two() {
        let count = Count::default();
        let written: Vec<_> = (1..=9).map(|_| count.add()).collect();
        let (one, two, four, eight) = (Some(1), Some(2), Some(4), Some(8));
        assert_eq!(
            written,
            [one, two, None, four, None, None, None, eight, None]
        );
    }

    /// What `act` logs on this thread.
    pub(super) fn logged(act: impl FnOnce()) -> String {
        let dir = scratch_dir("logged");
        let path = dir.join("log");
        let file = File::create(&path).expect("create the log");
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .finish();
        tracing::subscriber::with_default(subscriber, act);
        let log = std::fs::read_to_string(&path).expect("read the log");
        let _ = std::fs::remove_dir_all(&dir);
        log
    }

    fn idle_shared() -> Shared {
        let deliver: Deliver = Arc::new(|_, _| Outcome::Posted);
        Shared::new(
            config(Path::new("nowhere"), 1),
            PATIENT,
            deliver,
            Weak::new(),
        )
    }

    #[test]
    fn a_daemon_that_comes_and_goes_is_logged_in_both_directions() {
        let shared = idle_shared();
        let log = logged(|| {
            for _ in 0..4 {
                shared.note_outcome(Outcome::Posted);
                shared.note_outcome(Outcome::Skipped);
            }
        });
        let reached = log.matches("events reach the daemon").count();
        let missed = log.matches("events do not reach the daemon").count();
        assert_eq!((reached, missed), (3, 3), "{log}");
    }

    #[test]
    fn failed_control_accepts_are_logged_ever_more_rarely() {
        let shared = idle_shared();
        let log = logged(|| {
            for _ in 0..8 {
                shared.note_control_accept_failure(&io::ErrorKind::Other.into());
            }
        });
        let lines = log.matches("control accept failed").count();
        assert_eq!(lines, 4, "{log}");
    }

    #[test]
    fn the_standard_waits_are_two_seconds_and_one() {
        assert_eq!(Timing::STANDARD.request, Duration::from_secs(2));
        assert_eq!(Timing::STANDARD.linger, Duration::from_secs(1));
    }

    #[test]
    fn a_failed_handover_holds_a_hook_up_for_less_than_its_two_seconds() {
        let Timing {
            find,
            adopted,
            serving,
            peer_end,
            ..
        } = Timing::STANDARD;
        assert_eq!(find, Duration::from_secs(2));
        assert_eq!(adopted, Duration::from_secs(1));
        assert_eq!(serving + peer_end, Duration::from_millis(1500));
    }

    #[test]
    fn the_standard_waits_of_a_takeover_are_two_seconds_and_ten() {
        assert_eq!(Timing::STANDARD.answer, Duration::from_secs(2));
        assert_eq!(Timing::STANDARD.old_end, Duration::from_secs(10));
    }

    #[tokio::test]
    async fn a_request_that_does_not_arrive_in_time_gets_a_400() {
        let (deliver, _deliveries) = held_delivery();
        let timing = Timing {
            request: Duration::ZERO,
            ..PATIENT
        };
        let relay = Running::start_with(timing, scratch_dir("late-request"), &deliver);

        let stream = relay.send("POST /hook HTTP/1.1\r\n").await;

        let answer = answer(stream).await;
        assert!(
            answer.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "{answer}"
        );
        relay.quit().await;
    }

    #[tokio::test]
    async fn a_client_that_stays_open_does_not_hold_up_a_quit() {
        let (deliver, mut deliveries) = held_delivery();
        let timing = Timing {
            linger: Duration::ZERO,
            ..PATIENT
        };
        let relay = Running::start_with(timing, scratch_dir("stays-open"), &deliver);
        let stream = relay
            .send(&relay.request("X-RT-Hook-Session: s\r\n", "{}"))
            .await;
        drop(deliveries.recv().await.expect("a delivery"));

        relay.quit().await;

        drop(stream);
    }

    #[cfg(unix)]
    #[test]
    fn the_limit_of_open_files_is_raised_and_never_lowered() {
        let read = || {
            let mut limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `limit` is writable for the call.
            let got = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) };
            assert_eq!(got, 0, "read the limit");
            limit
        };
        let set = |soft| {
            let limit = libc::rlimit {
                rlim_cur: soft,
                ..read()
            };
            // SAFETY: the call only reads `limit`.
            let set = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit) };
            assert_eq!(set, 0, "set the limit");
        };
        let most = read().rlim_max.min(4096);

        set(256);
        raise_open_file_limit().expect("raise the limit");
        assert_eq!(read().rlim_cur, most);

        if read().rlim_max > most {
            set(most + 1);
            raise_open_file_limit().expect("leave the limit");
            assert_eq!(read().rlim_cur, most + 1);
        }
    }

    #[tokio::test]
    async fn the_257th_connection_waits_for_one_to_finish() {
        // This process holds both ends of every connection.
        #[cfg(unix)]
        raise_open_file_limit().expect("raise the limit of open files");
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("limit"), &deliver);
        let mut idle = Vec::new();
        for _ in 0..255 {
            idle.push(relay.send("POST /hook").await);
        }
        let header = "X-RT-Hook-Session: s\r\n";
        let whole = relay.request(header, "first");
        let (start, rest) = whole.split_at(whole.len() - 2);
        let mut held = relay.send(start).await;
        let waiting = relay.send(&relay.request(header, "second")).await;
        // Several turns of the relay, in which it would take the last one in.
        let mut client = Client::connect(relay.port).await;
        for _ in 0..4 {
            assert_eq!(client.ask(r#"{"type":"status"}"#).await["type"], "status");
        }

        let finished = held.write_all(rest.as_bytes()).await;
        finished.expect("finish the held request");

        assert_eq!(answer(held).await, OK);
        for body in ["first", "second"] {
            let delivery = deliveries.recv().await.expect("a delivery");
            assert_eq!(delivery.body, body);
        }
        assert_eq!(answer(waiting).await, OK);
        drop(idle);
        relay.quit().await;
    }

    #[tokio::test]
    async fn the_lock_is_let_go_once_the_relay_serves() {
        let config_dir = scratch_dir("lock");
        let deliver: Deliver = Arc::new(|_, _| Outcome::Posted);
        let (port, relay) = loop {
            let port = free_port();
            let config = config(&config_dir, port);
            let lock = take_lock(&config).expect("the lock is free");
            let deliver = Arc::clone(&deliver);
            let start = Start {
                lock,
                place: Place::Free,
                log: None,
            };
            let relay =
                std::thread::spawn(move || serve_on_runtime(config, start, PATIENT, deliver));
            if is_serving(port, || relay.is_finished()).await {
                break (port, relay);
            }
        };

        // The channel is there a moment before the lock is let go.
        while take_lock(&config(&config_dir, port)).is_err() {
            assert!(!relay.is_finished(), "it ended with the lock");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        assert_eq!(start_finds(port, GUARD).await, Some(3), "it serves on");
        let mut client = Client::connect(port).await;
        client.ask(r#"{"type":"quit"}"#).await;
        client.closed().await;
        let served = relay.join().expect("the relay's thread");
        assert_eq!(served.expect("it served"), Exit::Quit);
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    /// Waits until a relay answers on `port`; `false` once `has_ended` says
    /// that it never will.
    pub(super) async fn is_serving(port: u16, mut has_ended: impl FnMut() -> bool) -> bool {
        loop {
            if Client::try_connect(port).await.is_ok() {
                return true;
            }
            if has_ended() {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn a_failure_before_the_log_goes_to_stderr() {
        let config_dir = scratch_dir("unlogged");
        let unreadable = Err(anyhow!("no token"));
        let mut stderr = Vec::new();
        let exit = run_with(config(&config_dir, 1), unreadable, PATIENT, &mut stderr);
        assert_eq!(exit.code(), 1);
        let text = String::from_utf8(stderr).expect("UTF-8");
        assert_eq!(text, "rt-tracer relay: check for elevation: no token\n");

        let mut stderr = Vec::new();
        let exit = run_with(config(Path::new(""), 1), Ok(false), PATIENT, &mut stderr);
        assert_eq!(exit.code(), 1);
        let text = String::from_utf8(stderr).expect("UTF-8");
        let reason = "rt-tracer relay: resolve the config folder: ";
        assert!(
            text.starts_with(reason) && text.len() > reason.len() + 1,
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    #[test]
    fn an_elevated_start_leaves_the_config_folder_alone() {
        let config_dir = scratch_dir("elevated");
        let exit = run_with(config(&config_dir, 1), Ok(true), PATIENT, &mut io::sink());
        assert_eq!(exit.code(), 5);
        let mut entries = std::fs::read_dir(&config_dir).expect("read the config folder");
        assert!(entries.next().is_none());
        let _ = std::fs::remove_dir_all(&config_dir);
    }

    #[test]
    fn a_log_over_1_mib_is_set_aside() {
        let config_dir = scratch_dir("log");
        let (log, old) = (config_dir.join("relay.log"), config_dir.join("relay.log.1"));
        std::fs::write(&old, "older").expect("write an older log");
        let grow = |size: u64| {
            let file = File::create(&log).expect("create the log");
            file.set_len(size).expect("size the log");
        };

        grow(1024 * 1024);
        set_full_log_aside(&log).expect("look at the log");
        assert_eq!(std::fs::read(&old).expect("the older log"), b"older");
        assert!(log.exists());

        grow(1024 * 1024 + 1);
        set_full_log_aside(&log).expect("set the log aside");
        assert_eq!(
            std::fs::metadata(&old).expect("the old log").len(),
            1024 * 1024 + 1
        );
        assert!(!log.exists());
        let _ = std::fs::remove_dir_all(&config_dir);
    }
}
