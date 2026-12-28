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
//! - `control` answers `status` and `quit` on a private channel,
//! - `transfer` moves the listening socket to another process.
//!
//! One relay runs per port and config folder: it holds `relay-<port>.lock` in
//! that folder for as long as it lives. Its log never holds a body, a header's
//! value or the daemon's token, and what a request can make it log is counted
//! and written ever more rarely, since any local user can send one.

mod control;
mod listen;
mod queue;
mod request;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        unused_imports,
        reason = "a relay that only serves never moves its listener"
    )
)]
mod transfer;

use crate::hook::{self, Event, Outcome};
use anyhow::{Context as _, anyhow};
use clap::Parser;
use queue::{Arrival, Dropped, Queues, Ready, Reason};
use request::{Request, Session};
use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::{Notify, Semaphore};
use tracing::{error, info, warn};

/// The log is started afresh, the old one kept beside it, over this size.
const LOG_LIMIT: u64 = 1024 * 1024;

/// The relay mostly waits, so it needs few threads of its own.
const WORKER_THREADS: usize = 2;

/// The command line after `rt-tracer`.
#[derive(Debug, Parser)]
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
}

/// How the process ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    /// It was asked to quit.
    Quit,
    Failed,
    /// Another relay serves or is starting.
    AlreadyRunning,
    /// Something that is not a relay of this config folder holds the port.
    PortHeld,
    /// It was started elevated: an ordinary process must not feed one.
    Elevated,
    /// Something that is not a relay holds the control channel's name: this one
    /// had both the lock and the port.
    ChannelHeld,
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
}

impl Timing {
    const STANDARD: Self = Self {
        request: Duration::from_secs(2),
        linger: Duration::from_secs(1),
        budget: hook::BUDGET,
    };
}

/// Sends one event, by its deadline at the latest. Runs on a blocking thread.
type Deliver = Arc<dyn Fn(&Event, Instant) -> Outcome + Send + Sync>;

/// Runs the relay for an argument list that starts with `relay`, and returns
/// the process's exit code.
pub(crate) fn run(argv: impl Iterator<Item = OsString>) -> i32 {
    run_as(argv, is_elevated(), &mut io::stderr())
}

/// [`run`], for a process that is `elevated` or not and has `stderr`.
fn run_as(
    argv: impl Iterator<Item = OsString>,
    elevated: anyhow::Result<bool>,
    stderr: &mut impl Write,
) -> i32 {
    match Args::try_parse_from(argv) {
        Ok(config) => run_with(config, elevated, stderr).code(),
        Err(err) => {
            // Nothing is left to tell when stderr is gone too.
            let _ = err.print();
            let is_error = err.use_stderr();
            if is_error { Exit::Failed } else { Exit::Quit }.code()
        }
    }
}

fn run_with(mut config: Args, elevated: anyhow::Result<bool>, stderr: &mut impl Write) -> Exit {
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
    let lock = take_lock(&config);
    start_log(&config.config_dir, lock.is_ok());
    let served = lock.and_then(|lock| serve_here(config, lock));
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

/// Serves from the config folder: a relay left in the folder it was started
/// from would keep that folder from being removed.
fn serve_here(config: Args, lock: File) -> Result<Exit, Stop> {
    std::env::set_current_dir(&config.config_dir).context("enter the config folder")?;
    let config_dir = config.config_dir.clone();
    let deliver: Deliver =
        Arc::new(move |event, deadline| hook::deliver(&config_dir, event, deadline));
    serve_on_runtime(config, lock, Timing::STANDARD, deliver)
}

/// Serves on a runtime of its own and holds `lock` until that is gone: control
/// clients keep the channel's name taken until then, and a relay that got the
/// lock earlier would find it so.
fn serve_on_runtime(
    config: Args,
    lock: File,
    timing: Timing,
    deliver: Deliver,
) -> Result<Exit, Stop> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKER_THREADS)
        .enable_all()
        .build()
        .context("build the tokio runtime")?;
    let served = runtime.block_on(async {
        let relay = Relay::start(config, timing, deliver)?;
        Ok(relay.serve().await)
    });
    drop(runtime);
    drop(lock);
    served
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

/// Takes the lock that keeps a second relay from starting on the same port and
/// config folder. The system frees it when this process ends, however it does.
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
            cause: anyhow!("another relay holds {}", path.display()),
        }),
        Err(TryLockError::Error(err)) => {
            let cause = anyhow::Error::from(err).context(format!("lock {}", path.display()));
            Err(cause.into())
        }
    }
}

/// Logs to `relay.log` in `config_dir`, or to stderr when it cannot be opened.
/// Only the relay that holds the lock may set a full log aside: another one
/// may be writing it.
fn start_log(config_dir: &Path, holds_lock: bool) {
    let path = config_dir.join("relay.log");
    let set_aside = if holds_lock {
        set_full_log_aside(&path)
    } else {
        Ok(())
    };
    let builder = tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .compact();
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => builder.with_writer(Mutex::new(file)).init(),
        Err(err) => {
            builder.with_writer(io::stderr).init();
            warn!(?err, "relay: could not open {}", path.display());
        }
    }
    if let Err(err) = set_aside {
        warn!(?err, "relay: could not set the full log aside");
    }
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
    listener: TcpListener,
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
        info!(
            port,
            build = config.build,
            version = env!("CARGO_PKG_VERSION"),
            pid = std::process::id(),
            "relay: serving"
        );
        Ok(Self {
            listener,
            control,
            shared: Arc::new(Shared::new(config, timing, deliver)),
        })
    }

    /// Serves until asked to quit, then answers the connections it accepted,
    /// sends what is queued and lets go of everything it holds.
    async fn serve(self) -> Exit {
        let control = tokio::spawn(control::serve(self.control, Arc::clone(&self.shared)));
        listen::accept_until_quit(self.listener, &self.shared).await;
        // Every permit back means every accepted connection was answered.
        let all = self
            .shared
            .connections
            .acquire_many(listen::CONNECTION_LIMIT);
        drop(all.await);
        self.shared.drained().await;
        control.abort();
        // Always the cancellation: the channel is closed once it is reported.
        let _ = control.await;
        info!("relay: quit");
        Exit::Quit
    }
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
    outcome_changed: Count,
    delivery_failed: Count,
    accept_failed: Count,
}

/// What the relay's tasks share.
struct Shared {
    config: Args,
    timing: Timing,
    deliver: Deliver,
    queues: Mutex<Queues>,
    /// One permit per connection being served.
    connections: Arc<Semaphore>,
    /// Told once, when a client asks the relay to quit.
    quit: Notify,
    /// Told whenever nothing is left to send.
    idle: Notify,
    last_outcome: Mutex<Option<Outcome>>,
    counts: Counts,
}

impl Shared {
    fn new(config: Args, timing: Timing, deliver: Deliver) -> Self {
        let queues = Queues::new(Some(Instant::now()), timing.budget);
        Self {
            config,
            timing,
            deliver,
            queues: Mutex::new(queues),
            connections: Arc::new(Semaphore::new(listen::CONNECTION_LIMIT as usize)),
            quit: Notify::new(),
            idle: Notify::new(),
            last_outcome: Mutex::new(None),
            counts: Counts::default(),
        }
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
    /// every event ends the same way.
    fn note_outcome(&self, outcome: Outcome) {
        if lock(&self.last_outcome).replace(outcome) == Some(outcome) {
            return;
        }
        let Some(count) = self.counts.outcome_changed.add() else {
            return;
        };
        if outcome == Outcome::Posted {
            info!(count, "relay: events reach the daemon");
        } else {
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

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const TOKEN: &str = "tok-relay";

    /// Hang guards, never must-beat bounds: no passing run waits one out.
    const PATIENT: Timing = Timing {
        request: Duration::from_secs(600),
        linger: Duration::from_secs(600),
        budget: Duration::from_secs(600),
    };

    /// An event on its way to the daemon, held there until `release` is used or
    /// dropped.
    struct Delivery {
        session_id: String,
        body: String,
        release: Sender<()>,
    }

    /// A delivery that hands each event to the test and waits for its release.
    fn held_delivery() -> (Deliver, UnboundedReceiver<Delivery>) {
        let (deliveries, received) = unbounded_channel();
        let deliver = move |event: &Event, _: Instant| {
            let (release, released) = std::sync::mpsc::channel();
            let delivery = Delivery {
                session_id: event.session_id.clone(),
                body: String::from_utf8_lossy(&event.body).into_owned(),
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
        }
    }

    fn begin(config: Args, timing: Timing, deliver: Deliver) -> Result<(Relay, File), Stop> {
        let lock = take_lock(&config)?;
        Ok((Relay::start(config, timing, deliver)?, lock))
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
    struct Running {
        port: u16,
        config_dir: PathBuf,
        serving: JoinHandle<Exit>,
        _lock: File,
    }

    impl Running {
        /// Serves on a free port with waits no passing run waits out.
        fn start(config_dir: PathBuf, deliver: &Deliver) -> Self {
            Self::start_with(PATIENT, config_dir, deliver)
        }

        fn start_with(timing: Timing, config_dir: PathBuf, deliver: &Deliver) -> Self {
            loop {
                let port = free_port();
                match begin(config(&config_dir, port), timing, Arc::clone(deliver)) {
                    Ok((relay, lock)) => {
                        return Self {
                            port,
                            config_dir,
                            serving: tokio::spawn(relay.serve()),
                            _lock: lock,
                        };
                    }
                    Err(stop) if stop.exit == Exit::PortHeld => {}
                    Err(stop) => panic!("the relay does not start: {stop:?}"),
                }
            }
        }

        fn request(&self, session_header: &str, body: &str) -> String {
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nX-RT-Hook: 1\r\n{session_header}\
                 Content-Length: {}\r\n\r\n{body}",
                self.port,
                body.len()
            )
        }

        async fn send(&self, request: &str) -> TcpStream {
            let stream = TcpStream::connect(("127.0.0.1", self.port)).await;
            let mut stream = stream.expect("reach the relay");
            let sent = stream.write_all(request.as_bytes()).await;
            sent.expect("send the request");
            stream
        }

        /// Posts an event of `session` on a connection of its own and expects
        /// the 200.
        async fn post(&self, session: &str, body: &str) {
            let header = format!("X-RT-Hook-Session: {session}\r\n");
            let stream = self.send(&self.request(&header, body)).await;
            assert_eq!(answer(stream).await, OK);
        }

        /// Asks for a quit and waits for the relay to end.
        async fn quit(self) {
            let quitting = Client::connect(self.port)
                .await
                .ask(r#"{"type":"quit"}"#)
                .await;
            assert_eq!(quitting, serde_json::json!({"type": "quitting"}));
            let exit = self.serving.await.expect("the relay task");
            assert_eq!(exit.code(), 0);
            let _ = std::fs::remove_dir_all(&self.config_dir);
        }
    }

    /// Everything the relay sends before it closes its side.
    async fn answer(mut stream: TcpStream) -> String {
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
        for message in [r#"{"type":"take"}"#, r#"{"kind":"status"}"#, "nonsense", ""] {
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
    async fn a_second_start_while_a_relay_serves_is_told_so() {
        let (deliver, _deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("second"), &deliver);

        let second = begin(config(&relay.config_dir, relay.port), PATIENT, deliver);

        let stop = second.err().expect("the second relay must not start");
        assert_eq!(stop.exit.code(), 3);
        relay.quit().await;
    }

    #[tokio::test]
    async fn a_port_held_by_something_else_is_told_apart() {
        let foreign = std::net::TcpListener::bind("127.0.0.1:0").expect("a foreign listener");
        let port = foreign.local_addr().expect("its address").port();
        let config_dir = scratch_dir("foreign");
        let (deliver, _deliveries) = held_delivery();

        let started = begin(config(&config_dir, port), PATIENT, deliver);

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
            let started = begin(config(&config_dir, port), PATIENT, Arc::clone(&deliver));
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

    #[test]
    fn the_standard_waits_are_two_seconds_and_one() {
        assert_eq!(Timing::STANDARD.request, Duration::from_secs(2));
        assert_eq!(Timing::STANDARD.linger, Duration::from_secs(1));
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

    /// Lets this process hold both ends of every connection the limit test
    /// opens: a macOS process may start with a limit of 256 descriptors.
    fn allow_many_descriptors() {
        #[cfg(unix)]
        {
            let mut limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: `limit` is writable for the first call and only read by
            // the second.
            let set = unsafe {
                libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit);
                limit.rlim_cur = limit.rlim_max.min(2048);
                libc::setrlimit(libc::RLIMIT_NOFILE, &raw const limit)
            };
            assert_eq!(set, 0, "raise the descriptor limit");
        }
    }

    #[tokio::test]
    async fn the_257th_connection_waits_for_one_to_finish() {
        allow_many_descriptors();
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
    async fn the_lock_outlives_the_control_clients_of_a_quit() {
        let config_dir = scratch_dir("lock");
        let (port, relay, unblock, mut ending) = loop {
            let port = free_port();
            let (unblock, blocked) = std::sync::mpsc::channel::<()>();
            let (alive, ending) = unbounded_channel::<()>();
            // The one event leaves a thread of the relay's runtime busy, which
            // holds that runtime's end until the test lets go, and a task that
            // is only dropped once that end has begun.
            let left_behind = Mutex::new(Some((blocked, alive)));
            let deliver: Deliver = Arc::new(move |_, _| {
                if let Some((blocked, alive)) = lock(&left_behind).take() {
                    tokio::task::spawn_blocking(move || blocked.recv());
                    tokio::spawn(async move {
                        std::future::pending::<()>().await;
                        drop(alive);
                    });
                }
                Outcome::Posted
            });
            let config = config(&config_dir, port);
            let lock = take_lock(&config).expect("the lock is free");
            let relay =
                std::thread::spawn(move || serve_on_runtime(config, lock, PATIENT, deliver));
            if is_serving(port, || relay.is_finished()).await {
                break (port, relay, unblock, ending);
            }
        };
        let mut client = Client::connect(port).await;
        let stream = TcpStream::connect(("127.0.0.1", port)).await;
        let mut stream = stream.expect("reach the relay");
        let request = format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-RT-Hook: 1\r\n\
             X-RT-Hook-Session: s\r\n\r\n"
        );
        let sent = stream.write_all(request.as_bytes()).await;
        sent.expect("send the request");
        assert_eq!(answer(stream).await, OK);

        client.ask(r#"{"type":"quit"}"#).await;
        assert!(ending.recv().await.is_none(), "the runtime is ending");

        let second = take_lock(&config(&config_dir, port));
        let stop = second.expect_err("the relay's runtime is still there");
        assert_eq!(stop.exit, Exit::AlreadyRunning);
        drop(unblock);
        let served = relay.join().expect("the relay's thread");
        assert_eq!(served.expect("it served"), Exit::Quit);
        take_lock(&config(&config_dir, port)).expect("the lock is free again");
        client.closed().await;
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
        let exit = run_with(config(&config_dir, 1), unreadable, &mut stderr);
        assert_eq!(exit.code(), 1);
        let text = String::from_utf8(stderr).expect("UTF-8");
        assert_eq!(text, "rt-tracer relay: check for elevation: no token\n");

        let mut stderr = Vec::new();
        let exit = run_with(config(Path::new(""), 1), Ok(false), &mut stderr);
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
        let exit = run_with(config(&config_dir, 1), Ok(true), &mut io::sink());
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
