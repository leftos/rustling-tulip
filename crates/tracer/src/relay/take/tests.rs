//! Takeovers by relay processes: from other relay processes, and from an old
//! relay that a test plays step by step.

#![expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]

use super::*;
use crate::hook::tests::{correct_proof, proof_answer, write_daemon_json};
use crate::hook::{Event, Outcome, Source, deliver, unix_nanos};
use crate::relay::control::{Answer, Holder, client, client::Client, parse};
use crate::relay::listen;
use crate::relay::process_tests::{Relay, relay_dir, serving_in};
use crate::relay::tests::{OK, PATIENT, Running, answer, free_port, held_delivery, scratch_dir};
use crate::relay::transfer::tests::{Remote, obey_driver};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{RwLock, Semaphore, watch};

const TOKEN: &str = "tok-takeover";
/// How often something another process does is looked for.
const LOOK: Duration = Duration::from_millis(20);

/// An event as the daemon got it.
#[derive(Debug)]
struct Received {
    session: String,
    stamp: u128,
    body: String,
}

/// A daemon that proves itself and takes any number of events.
struct Daemon {
    events: UnboundedReceiver<Received>,
    intake: Intake,
}

/// Where the daemon's connections leave what they got.
#[derive(Clone)]
struct Intake {
    events: UnboundedSender<Received>,
    /// How many events of each session came.
    counts: Arc<watch::Sender<HashMap<String, usize>>>,
    /// One permit for each event that is answered.
    answers: Arc<Semaphore>,
}

impl Daemon {
    /// Starts one that the config folder in `dir` names, and that answers the
    /// first `answers` events.
    async fn start(dir: &Path, answers: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.expect("bind the daemon");
        let port = listener.local_addr().expect("the daemon's port").port();
        write_daemon_json(&dir.join("config"), port, TOKEN);
        let (sender, events) = unbounded_channel();
        let intake = Intake {
            events: sender,
            counts: Arc::new(watch::Sender::default()),
            answers: Arc::new(Semaphore::new(answers)),
        };
        let shared = intake.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(receive(stream, shared.clone()));
            }
        });
        Self { events, intake }
    }
}

/// Serves one connection of the daemon. A relay that is ended breaks its own.
async fn receive(mut stream: TcpStream, intake: Intake) -> Option<()> {
    let head = read_head(&mut stream).await?;
    let challenge = tracer_protocol::parse_lower_hex32(header(&head, "X-RT-Challenge")?)?;
    let proof = proof_answer(&correct_proof(TOKEN, &challenge), "");
    stream.write_all(proof.as_bytes()).await.ok()?;
    let head = read_head(&mut stream).await?;
    let mut body = vec![0; header(&head, "Content-Length")?.parse().ok()?];
    stream.read_exact(&mut body).await.ok()?;
    let session = head.strip_prefix("POST /hook/")?.split(' ').next()?;
    let event = Received {
        session: session.to_owned(),
        stamp: header(&head, "X-RT-Hook-Time")?.parse().ok()?,
        body: String::from_utf8(body).ok()?,
    };
    intake.events.send(event).ok()?;
    intake.counts.send_modify(|counts| {
        *counts.entry(session.to_owned()).or_default() += 1;
    });
    intake.answers.acquire().await.ok()?.forget();
    let done = b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
    stream.write_all(done).await.ok()
}

async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.ok()?);
    }
    String::from_utf8(head).ok()
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = head.lines();
    lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
}

/// Held to connect, and held alone to start a relay beside that. macOS cannot
/// open a socket that child processes do not inherit in one step, and a relay
/// that got a copy of a client's socket would keep it open for the one before.
static STARTING: RwLock<()> = RwLock::const_new(());

/// Connects to the relay on `port` and sends it an event.
async fn send(port: u16, session: &str, body: &str) -> TcpStream {
    let request = format!(
        "POST /hook HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-RT-Hook: 1\r\n\
         X-RT-Hook-Session: {session}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let connecting = STARTING.read().await;
    let stream = TcpStream::connect(("127.0.0.1", port)).await;
    drop(connecting);
    let mut stream = stream.expect("no connection is ever refused");
    let sent = stream.write_all(request.as_bytes()).await;
    sent.expect("send the event");
    stream
}

async fn post(port: u16, session: &str, body: &str) {
    assert_eq!(answer(send(port, session, body).await).await, OK);
}

/// Waits until the relay on `port` says that it is `build`, which it can only
/// once it has the control channel; `relay` is its process.
async fn owned_by(port: u16, build: &str, relay: &mut Relay) {
    // A client that waits long for a pipe would itself be in the way.
    let short = Duration::from_secs(1);
    let owner = Holder::Relay {
        build: build.to_owned(),
        pid: Some(relay.id()),
    };
    while control::find(port, short).await.ok().as_ref() != Some(&owner) {
        assert!(!relay.has_ended(), "the new relay ended: {build:?}");
        tokio::time::sleep(LOOK).await;
    }
}

/// Waits until `old` has ended well, which `new` must outlive.
async fn handed_over(dir: &Path, old: &mut Relay, new: &mut Relay) {
    while !old.has_ended() {
        assert!(!new.has_ended(), "the new relay ended: {}", read_log(dir));
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(old.exit_code(), Some(0));
}

async fn quit(port: u16, relay: &mut Relay) {
    let quitting = Client::connect(port).await.ask(r#"{"type":"quit"}"#).await;
    assert_eq!(quitting["type"], "quitting");
    assert_eq!(relay.exit_code(), Some(0));
}

fn read_log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("config").join("relay.log")).expect("read the log")
}

/// Waits until a line of the log has all of `words`.
async fn logged(dir: &Path, words: &[&str]) {
    let has_all = |line: &str| words.iter().all(|word| line.contains(word));
    while !read_log(dir).lines().any(has_all) {
        tokio::time::sleep(LOOK).await;
    }
}

/// How far a session's posts may be ahead of what the daemon got of them: well
/// below the 256 events a relay keeps for one session.
const AHEAD: usize = 64;

/// Posts numbered events of `session` until told to stop, tells `posted` how
/// many were answered, and returns that. `counts` is what the daemon got.
async fn keep_posting(
    port: u16,
    session: String,
    stop: watch::Receiver<bool>,
    posted: watch::Sender<usize>,
    mut counts: watch::Receiver<HashMap<String, usize>>,
) -> usize {
    let mut count = 0;
    while !*stop.borrow() {
        let is_near = |counts: &HashMap<String, usize>| {
            count < counts.get(&session).copied().unwrap_or(0) + AHEAD
        };
        let near = counts.wait_for(is_near).await;
        drop(near.expect("the daemon goes on"));
        post(port, &session, &count.to_string()).await;
        count += 1;
        posted.send_replace(count);
        // Every connection keeps its port for a while: without a pause the
        // system would run out of them.
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    count
}

const HANDOVERS: usize = 6;
const POSTERS: usize = 4;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relays_replaced_in_a_row_lose_no_post_and_keep_every_session_in_order() {
    let dir = relay_dir("take-row");
    let mut daemon = Daemon::start(&dir, Semaphore::MAX_PERMITS).await;
    let (port, mut relay) = serving_in(&dir).await;
    let log = dir.join("config").join("relay.log");
    let file = std::fs::OpenOptions::new().write(true).open(&log);
    let filled = file.and_then(|file| file.set_len(1024 * 1024 + 1));
    filled.expect("fill the log");
    let (stop, stopped) = watch::channel(false);
    let mut posters = Vec::new();
    for poster in 0..POSTERS {
        let (posted, progress) = watch::channel(0);
        let session = format!("s{poster}");
        let posting = keep_posting(
            port,
            session,
            stopped.clone(),
            posted,
            daemon.intake.counts.subscribe(),
        );
        posters.push((tokio::spawn(posting), progress));
    }

    for handover in 0..HANDOVERS {
        let build = format!("b{}", handover + 2);
        let alone = STARTING.write().await;
        let mut new = Relay::replacing(&dir, port, &build);
        drop(alone);
        handed_over(&dir, &mut relay, &mut new).await;
        owned_by(port, &build, &mut new).await;
        relay = new;
        for (_, progress) in &mut posters {
            let before = *progress.borrow_and_update();
            let more = progress.wait_for(|posted| *posted > before).await;
            more.expect("the poster goes on");
        }
    }

    stop.send_replace(true);
    let mut counts = Vec::new();
    for (posting, _) in posters {
        counts.push(posting.await.expect("every post is answered"));
    }
    quit(port, &mut relay).await;
    let mut events = Vec::new();
    while let Ok(event) = daemon.events.try_recv() {
        events.push(event);
    }
    for (poster, count) in counts.into_iter().enumerate() {
        let session = format!("s{poster}");
        let of_session = events.iter().filter(|event| event.session == session);
        let (bodies, stamps): (Vec<_>, Vec<_>) = of_session
            .map(|event| (event.body.clone(), event.stamp))
            .unzip();
        let sent: Vec<_> = (0..count).map(|number| number.to_string()).collect();
        assert_eq!(bodies, sent, "{session}: once each, in order");
        assert!(stamps.is_sorted_by(|one, next| one < next), "{session}");
    }
    assert!(log.with_extension("log.1").exists(), "the full log");
    assert!(read_log(&dir).contains("relay: quit"), "the new log");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_stays_connected_does_not_keep_the_name() {
    let dir = relay_dir("take-client");
    let (port, mut relay) = serving_in(&dir).await;
    let mut held = Client::connect(port).await;
    assert_eq!(held.ask(r#"{"type":"status"}"#).await["build"], "b1");

    // The client's end is open all the while, on Windows too.
    for build in ["b2", "b3"] {
        let asked = format!("for its listener pid={}", relay.id());
        let mut new = Relay::replacing(&dir, port, build);
        handed_over(&dir, &mut relay, &mut new).await;
        owned_by(port, build, &mut new).await;
        let log = read_log(&dir);
        assert!(log.contains(&asked), "{asked:?} is missing: {log}");
        relay = new;
    }
    held.closed().await;
    quit(port, &mut relay).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Holds the channel's name of `port` beside the relay that has it, and after
/// that relay has died.
#[cfg(windows)]
fn hold_name(port: u16) -> impl Sized {
    let path = format!(r"\\.\pipe\{}", control::channel_name(port));
    let instance = tokio::net::windows::named_pipe::ServerOptions::new().create(path);
    instance.expect("a second instance of the pipe")
}

/// Holds the channel's name of `port` beside the relay that has it, and after
/// that relay has died.
#[cfg(unix)]
fn hold_name(port: u16) -> impl Sized {
    let path = control::channel_name(port);
    std::fs::remove_file(&path).expect("take the name away");
    std::os::unix::net::UnixListener::bind(path).expect("take the name")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_relay_that_dies_and_a_held_name_hold_no_event_up() {
    let dir = relay_dir("take-orphan");
    let mut daemon = Daemon::start(&dir, 0).await;
    let (port, mut old) = serving_in(&dir).await;
    post(port, "s", "first").await;
    let first = daemon.events.recv().await.expect("an event");
    assert_eq!(first.body, "first", "it is held there");

    let mut new = Relay::replacing(&dir, port, "b2");
    logged(&dir, &["relay: serving", "b2"]).await;
    post(port, "s", "second").await;
    assert!(daemon.events.try_recv().is_err(), "the old one still sends");
    let held = hold_name(port);
    old.kill();

    let second = daemon.events.recv().await.expect("an event");
    assert_eq!(second.body, "second");
    assert!(second.stamp > first.stamp);
    daemon
        .intake
        .answers
        .add_permits(Semaphore::MAX_PERMITS / 2);
    logged(&dir, &["the control channel is still held", "count=4"]).await;
    post(port, "s", "third").await;
    let third = daemon.events.recv().await.expect("an event");
    assert_eq!(third.body, "third", "it serves without the name");
    drop(held);

    owned_by(port, "b2", &mut new).await;
    quit(port, &mut new).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// An old relay that a test plays, before a new one asks for its listener.
struct Unasked {
    port: u16,
    listener: TcpListener,
    channel: Channel,
}

impl Unasked {
    fn start() -> Self {
        loop {
            let port = free_port();
            if let (Ok(listener), Ok(channel)) = (listen::bind(port), control::open(port)) {
                return Self {
                    port,
                    listener,
                    channel,
                };
            }
        }
    }

    /// Answers the question for the status, as the process `pid`.
    async fn tell_status(&self, pid: u32) {
        let mut link = client::accept(&self.channel).await;
        link.next_line().await.expect("a question for the status");
        let status = format!("{{\"type\":\"status\",\"build\":\"b1\",\"pid\":{pid}}}\n");
        let sent = link.send_line(status.as_bytes()).await;
        sent.expect("send the status");
    }

    /// Waits until a new relay asks for the listener; returns its request too.
    async fn asked(self) -> (Asked, Value) {
        self.tell_status(std::process::id()).await;
        let mut link = client::accept(&self.channel).await;
        let take = parse(&link.next_line().await.expect("a request"));
        let asked = Asked {
            port: self.port,
            listener: self.listener,
            link,
            _channel: self.channel,
        };
        (asked, take)
    }
}

/// An old relay that a test plays, once a new one has asked for its listener.
struct Asked {
    port: u16,
    listener: TcpListener,
    link: Link,
    _channel: Channel,
}

impl Asked {
    async fn offer(&mut self, other: Option<&TcpListener>) {
        let listener = other.unwrap_or(&self.listener);
        let pid = self.link.peer_pid().expect("the new relay's process");
        let offer = Answer::offer(listener, pid).expect("share the listener");
        let sent = self.link.send_offer(&offer, listener).await;
        sent.expect("send the offer");
    }

    async fn hear(&mut self, kind: &str) {
        let line = self.link.next_line().await.expect("a message");
        assert_eq!(parse(&line)["type"], kind);
    }
}

/// A new relay's process and the old relay it asked, which the test plays.
struct Played {
    dir: PathBuf,
    old: Asked,
    new: Relay,
}

impl Played {
    async fn start(name: &str) -> Self {
        let dir = relay_dir(name);
        let old = Unasked::start();
        let new = Relay::replacing(&dir, old.port, "b2");
        let (old, take) = old.asked().await;
        assert_eq!(take["type"], "take");
        assert_eq!(take["protocol"], 1);
        assert_eq!(take["build"], "b2");
        let asked_for = Path::new(take["config_dir"].as_str().expect("a folder"));
        let same = |path: &Path| std::fs::canonicalize(path).expect("the config folder");
        assert_eq!(same(asked_for), same(&dir.join("config")));
        Self { dir, old, new }
    }

    /// Asserts that the new relay ends without having taken anything, and says
    /// `reason` in its log, although it is ended the moment it hangs up, as the
    /// real old relay does it.
    async fn assert_failed(mut self, reason: &str) {
        while self.old.link.next_line().await.is_some() {}
        self.new.kill();
        assert_eq!(self.new.exit_code(), Some(8), "{reason}");
        assert_says(&self.dir, reason);
        let _hook = send(self.old.port, "s", "still here").await;
        let accepted = self.old.listener.accept().await;
        accepted.expect("the port is still open");
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn assert_says(dir: &Path, reason: &str) {
    let log = read_log(dir);
    assert!(log.contains(reason), "{reason:?} is missing: {log}");
}

#[tokio::test]
async fn a_relay_that_says_it_is_another_process_is_not_asked() {
    let dir = relay_dir("take-other-pid");
    let old = Unasked::start();
    let mut new = Relay::replacing(&dir, old.port, "b2");
    // A process that a new relay which believed this could end.
    let mut other = Remote::start("relay::take::tests::playing_process");

    let said = other.ask("id").parse().expect("a process id");
    old.tell_status(said).await;

    let mut link = client::accept(&old.channel).await;
    assert_eq!(link.next_line().await, None, "it asks for nothing");
    assert_eq!(new.exit_code(), Some(8));
    let reason = format!("names process {}", std::process::id());
    assert_says(&dir, &reason);
    assert_says(&dir, &format!("says it is Some({said})"));
    assert_eq!(other.ask("id"), said.to_string(), "it still runs");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An old relay that gives its listener away and then never ends.
#[test]
#[ignore = "an_old_relay_that_never_ends_is_ended runs it as the old relay"]
fn playing_process() {
    let mut unasked = None;
    let mut asked = None;
    obey_driver(async |line: String| match line.as_str() {
        "id" => std::process::id().to_string(),
        "start" => unasked.insert(Unasked::start()).port.to_string(),
        _ => {
            let old: Unasked = unasked.take().expect("a started relay");
            let (mut old, _) = old.asked().await;
            old.offer(None).await;
            old.hear("adopted").await;
            // Both at once: `drained` is there before any wait can run out.
            let last = b"{\"type\":\"yours\",\"last_stamp\":1}\n{\"type\":\"drained\"}\n";
            old.link.send_line(last).await.expect("give it away");
            asked = Some(old);
            "drained".to_owned()
        }
    });
    drop(asked);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_relay_that_never_ends_is_ended() {
    let dir = relay_dir("take-stays");
    let mut daemon = Daemon::start(&dir, Semaphore::MAX_PERMITS).await;
    let mut old = Remote::start("relay::take::tests::playing_process");
    let port = old.ask("start").parse().expect("a port");
    let mut new = Relay::replacing_impatiently(&dir, port, "b2");
    // It may be ended before it can answer the test.
    old.tell("play");

    old.ended();

    owned_by(port, "b2", &mut new).await;
    assert_says(&dir, "the old relay is late to end; ending it");
    post(port, "s", "after").await;
    let event = daemon.events.recv().await.expect("an event");
    assert_eq!(event.body, "after");
    quit(port, &mut new).await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_new_relay_that_is_not_given_the_listener_ends_and_says_why() {
    for (line, reason) in [
        ("{\"type\":\"refused\",\"reason\":\"busy\"}", "busy"),
        ("{\"type\":\"refused\",\"reason\":\"later\"}", "later"),
        ("{\"type\":\"later\"}", "Wrong while Asked"),
        ("{\"type\":\"offer\"}", "use the listener that was offered"),
    ] {
        let mut played = Played::start("take-refused").await;
        let sent = played
            .old
            .link
            .send_line(format!("{line}\n").as_bytes())
            .await;
        sent.expect("send the answer");
        played.assert_failed(reason).await;
    }

    let mut played = Played::start("take-other-port").await;
    let other = listen::bind(0).expect("bind another port");
    played.old.offer(Some(&other)).await;
    played.assert_failed("the socket is on 127.0.0.1").await;

    let mut played = Played::start("take-no-yours").await;
    played.old.offer(None).await;
    played.old.hear("adopted").await;
    let sent = played.old.link.send_line(b"{\"type\":\"yours\"}\n").await;
    sent.expect("send a promise without a stamp");
    played.assert_failed("Wrong while Adopted").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_relay_accepts_from_yours_on_and_forwards_from_drained_on() {
    const HOOKS: usize = 20;
    let mut played = Played::start("take-played").await;
    let mut daemon = Daemon::start(&played.dir, Semaphore::MAX_PERMITS).await;
    played.old.offer(None).await;
    played.old.hear("adopted").await;

    // Until `yours` every connection is the old relay's.
    let (answered, mut answers) = unbounded_channel();
    for _ in 0..HOOKS {
        let hook = send(played.old.port, "s", "early").await;
        let answered = answered.clone();
        tokio::spawn(async move { answered.send(answer(hook).await) });
    }
    let mut accepted = Vec::new();
    for _ in 0..HOOKS {
        let (stream, _) = tokio::select! {
            stream = played.old.listener.accept() => stream.expect("accept"),
            stolen = answers.recv() => unreachable!("the new relay answered: {stolen:?}"),
        };
        accepted.push(stream);
    }
    for mut stream in accepted {
        tokio::spawn(async move {
            let _ = stream.write_all(b"old").await;
            let _ = stream.shutdown().await;
            let _ = stream.read_to_end(&mut Vec::new()).await;
        });
        assert_eq!(answers.recv().await.as_deref(), Some("old"));
    }

    let hour = Duration::from_secs(3600).as_nanos();
    let last_stamp = unix_nanos() + hour;
    let yours = Answer::Yours { last_stamp };
    played
        .old
        .link
        .send(&yours)
        .await
        .expect("send the promise");
    played.old.hear("serving").await;
    for number in 0..HOOKS {
        post(played.old.port, "s", &number.to_string()).await;
    }
    // As many events that this process delivers itself: had the new relay
    // forwarded, some of its own would have come before the last of them.
    let config_dir = played.dir.join("config");
    let delivered = tokio::task::spawn_blocking(move || {
        for _ in 0..HOOKS {
            let event = Event {
                session_id: "ours".to_owned(),
                source: Source::Injected,
                body: Vec::new(),
                stamp: 1,
            };
            let deadline = std::time::Instant::now() + PATIENT.budget;
            assert_eq!(deliver(&config_dir, &event, deadline), Outcome::Posted);
        }
    });
    delivered.await.expect("the daemon takes events");
    for _ in 0..HOOKS {
        let event = daemon.events.recv().await.expect("an event");
        assert_eq!(event.session, "ours", "the new relay forwards already");
    }
    played
        .old
        .link
        .send(&Answer::Drained)
        .await
        .expect("send the end");
    for (number, stamp) in (0..HOOKS).zip(last_stamp + 1..) {
        let event = daemon.events.recv().await.expect("an event");
        assert_eq!((event.body, event.stamp), (number.to_string(), stamp));
    }
    assert_eq!(played.old.link.next_line().await, None, "it hangs up");
    drop(played.new);
    let _ = std::fs::remove_dir_all(&played.dir);
}

/// A takeover that goes one step at a time, as the test tells it.
#[test]
#[ignore = "a_new_relay_that_dies_before_serving_costs_no_post runs it as the new relay"]
fn taking_process() {
    let mut taking = None;
    obey_driver(async |line: String| {
        if let Some((port, rest)) = line.split_once(' ') {
            let (old, config_dir) = rest.split_once(' ').expect("a process and a folder");
            let old = Some(old.parse().expect("a process id"));
            let config = Args {
                config_dir: PathBuf::from(config_dir),
                port: port.parse().expect("a port"),
                build: "b2".to_owned(),
                replace: true,
            };
            let deliver: Deliver = Arc::new(|_, _| Outcome::Posted);
            let begun = Taking::begin(config, old, PATIENT, deliver).await;
            taking = Some(begun.expect("ask for the listener"));
        } else {
            taking.as_mut().expect("a takeover").advance().await;
        }
        format!("{:?}", taking.as_ref().expect("a takeover").state)
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_relay_that_dies_before_serving_costs_no_post() {
    let (deliver, mut deliveries) = held_delivery();
    let relay = Running::start(scratch_dir("take-killed"), &deliver);
    let mut new = Remote::start("relay::take::tests::taking_process");
    let config_dir = relay.config_dir.to_str().expect("a UTF-8 path");
    let begin = format!("{} {} {config_dir}", relay.port, std::process::id());
    assert_eq!(new.ask(&begin), "Asked");
    assert_eq!(new.ask("advance"), "Offered");
    // It has said `adopted` once it is in this state, and reads nothing more.
    assert_eq!(new.ask("advance"), "Adopted");
    relay.shared.accept_loop_ended().await;
    let waiting = send(relay.port, "s", "waited").await;

    drop(new);

    assert_eq!(answer(waiting).await, OK);
    let waited = deliveries.recv().await.expect("a delivery");
    assert_eq!(waited.body, "waited");
    drop(waited);
    relay.quit().await;
}
