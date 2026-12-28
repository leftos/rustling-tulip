//! Handovers between a relay in this process and a scripted new relay in one of
//! its own, over the real control channel.

#![expect(clippy::expect_used, reason = "tests fail loudly on setup errors")]

mod pair;

use super::*;
use crate::relay::control::{channel_name, client, client::Client, parse};
use crate::relay::tests::{OK, PATIENT, Running, answer, held_channel, held_delivery, scratch_dir};
use crate::relay::transfer::tests::{Remote, obey_driver};
use serde_json::json;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// The scripted new relay's end of the control connection. It blocks: the
/// script does one thing at a time.
#[cfg(windows)]
mod link {
    use crate::relay::transfer::adopt_listener;
    use std::io::Read as _;

    pub(super) type Stream = std::fs::File;

    pub(super) fn connect(name: &str) -> Stream {
        let mut options = std::fs::OpenOptions::new();
        let pipe = options.read(true).write(true);
        let pipe = pipe.open(format!(r"\\.\pipe\{name}"));
        pipe.expect("reach the control channel")
    }

    /// Reads the offer and takes the listener it carries.
    pub(super) fn adopt(stream: &mut Stream) -> (String, std::net::TcpListener) {
        let line = super::read_line(stream.by_ref());
        let offer: serde_json::Value = serde_json::from_str(&line).expect("JSON");
        let hex = offer["socket"].as_str().expect("the shared listener");
        let byte = |at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex");
        let description: Vec<u8> = (0..hex.len()).step_by(2).map(byte).collect();
        let listener = adopt_listener(&description).expect("adopt the listener");
        (line, listener)
    }
}

/// The scripted new relay's end of the control connection. It blocks: the
/// script does one thing at a time.
#[cfg(unix)]
mod link {
    use crate::relay::transfer::receive_listener;

    pub(super) type Stream = std::os::unix::net::UnixStream;

    pub(super) fn connect(name: &str) -> Stream {
        Stream::connect(name).expect("reach the control channel")
    }

    /// Reads the offer and takes the listener it carries.
    pub(super) fn adopt(stream: &mut Stream) -> (String, std::net::TcpListener) {
        // This reads the line's first byte, which the descriptor came with.
        let listener = receive_listener(stream).expect("receive the listener");
        (format!("{{{}", super::read_line(stream)), listener)
    }
}

/// Reads one line and not a byte more, without its end.
fn read_line(stream: &mut impl std::io::Read) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream.read_exact(&mut byte).expect("a whole line");
        if byte == *b"\n" {
            return String::from_utf8(line).expect("UTF-8");
        }
        line.extend(byte);
    }
}

/// The scripted new relay: it does what the test tells it, step by step.
#[derive(Default)]
struct Taker {
    link: Option<link::Stream>,
    listener: Option<TcpListener>,
}

impl Taker {
    fn link(&mut self) -> &mut link::Stream {
        self.link.as_mut().expect("a control connection")
    }

    fn say(&mut self, message: &str) {
        let line = format!("{message}\n");
        std::io::Write::write_all(self.link(), line.as_bytes()).expect("send a message");
    }

    async fn obey(&mut self, line: &str) -> String {
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        match verb {
            "connect" => self.link = Some(link::connect(rest)),
            "say" => self.say(rest),
            "hear" => return read_line(self.link()),
            "adopt" => {
                let (offer, listener) = link::adopt(self.link());
                crate::relay::listen::tests::assert_options(&listener);
                self.listener = Some(TcpListener::from_std(listener).expect("register it"));
                return offer;
            }
            "serve" => self.serve(rest).await,
            "hang-up" => self.link = None,
            "leave" => std::process::exit(0),
            other => unreachable!("no command {other:?}"),
        }
        "done".to_owned()
    }

    /// Answers one connection with `text`.
    async fn serve(&mut self, text: &str) {
        let listener = self.listener.as_ref().expect("a listener");
        let (mut stream, _) = listener.accept().await.expect("accept");
        stream.write_all(text.as_bytes()).await.expect("answer");
        stream.shutdown().await.expect("end the answer");
        // Closing with something unread could take the answer with it.
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).await.expect("the request");
    }
}

const TAKER: &str = "relay::give::tests::taker_process";

#[test]
#[ignore = "the handover tests run it as the new relay"]
fn taker_process() {
    let mut taker = Taker::default();
    obey_driver(async |line: String| taker.obey(&line).await);
}

fn take(config_dir: &Path) -> String {
    let config_dir = config_dir.to_str().expect("a UTF-8 path");
    json!({"type": "take", "protocol": 1, "build": "b2", "config_dir": config_dir}).to_string()
}

/// A new relay that is connected to the one on `port`.
pub(in crate::relay) fn connected_taker(port: u16) -> Remote {
    let mut taker = Remote::start(TAKER);
    taker.ask(&format!("connect {}", channel_name(port)));
    taker
}

/// Has `taker` adopt the listener of the relay that works in `config_dir`, and
/// returns the last stamp it was promised.
pub(in crate::relay) fn take_over(taker: &mut Remote, config_dir: &Path) -> u128 {
    adopt(taker, config_dir);
    hear_yours(taker)
}

/// Has `taker` say that it adopted the listener, and returns the last stamp it
/// was promised.
pub(in crate::relay) fn hear_yours(taker: &mut Remote) -> u128 {
    taker.ask(r#"say {"type":"adopted"}"#);
    let yours: Value = serde_json::from_str(&taker.ask("hear")).expect("JSON");
    assert_eq!(yours["type"], "yours", "{yours}");
    let last_stamp = yours["last_stamp"].as_u64().expect("a stamp");
    u128::from(last_stamp)
}

/// Has `taker` ask for the listener and adopt the one it is offered, which it
/// does not say yet.
pub(in crate::relay) fn adopt(taker: &mut Remote, config_dir: &Path) {
    taker.ask(&format!("say {}", take(config_dir)));
    let offer: Value = serde_json::from_str(&taker.ask("adopt")).expect("JSON");
    assert_eq!(offer["type"], "offer", "{offer}");
}

const SESSION: &str = "X-RT-Hook-Session: s\r\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_answers_every_post_and_delivers_every_event() {
    let (deliver, mut deliveries) = held_delivery();
    let relay = Running::start(scratch_dir("handover"), &deliver);
    relay.post("s", "s1").await;
    let first = deliveries.recv().await.expect("a delivery");
    relay.post("s", "s2").await;
    let mut taker = connected_taker(relay.port);

    // Another way to write the same folder.
    let name = relay.config_dir.file_name().expect("a name");
    take_over(&mut taker, &relay.config_dir.join("..").join(name));
    let waiting = relay.send(&relay.request(SESSION, "late")).await;
    taker.ask(r#"say {"type":"serving"}"#);
    let answered = tokio::spawn(answer(waiting));
    taker.ask("serve by the new relay");
    let answered = answered.await.expect("the hook");
    assert_eq!(answered, "by the new relay");
    let mut other = Client::connect(relay.port).await;
    let busy = json!({"type": "refused", "reason": "busy"});
    assert_eq!(
        other.ask(r#"{"type":"quit"}"#).await,
        busy,
        "a delivery is held"
    );

    drop(first);
    let second = deliveries.recv().await.expect("a delivery");
    assert_eq!(second.body, "s2");
    drop(second);
    assert_eq!(taker.ask("hear"), r#"{"type":"drained"}"#);
    let exit = relay.serving.await.expect("the relay task");
    assert_eq!(exit.code(), 0);
    assert!(
        deliveries.try_recv().is_err(),
        "the late one went elsewhere"
    );
    let _ = std::fs::remove_dir_all(&relay.config_dir);
}

/// How a new relay fails.
const FAULTS: [&str; 5] = [
    "leave",
    "hang-up",
    r#"say {"type":"later"}"#,
    "say nonsense",
    r#"say {"type":"adopted"}"#,
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_relay_that_fails_after_the_offer_changes_nothing() {
    for fault in FAULTS
        .into_iter()
        .filter(|fault| !fault.contains("adopted"))
    {
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("offered"), &deliver);
        let mut taker = connected_taker(relay.port);
        adopt(&mut taker, &relay.config_dir);

        let during = relay.send(&relay.request(SESSION, "during")).await;
        assert_eq!(answer(during).await, OK, "{fault}");
        drop(deliveries.recv().await.expect("a delivery"));
        taker.tell(fault);
        taker.ended();

        relay.post("s", "after").await;
        drop(deliveries.recv().await.expect("a delivery"));
        relay.quit().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_post_that_waits_for_a_new_relay_that_fails_is_answered_by_the_old_one() {
    for fault in FAULTS {
        for serves in [false, true] {
            let (deliver, mut deliveries) = held_delivery();
            let relay = Running::start(scratch_dir("promised"), &deliver);
            // Held, so that the handover cannot be over before the fault.
            relay.post("s", "before").await;
            let before = deliveries.recv().await.expect("a delivery");
            let mut taker = connected_taker(relay.port);
            take_over(&mut taker, &relay.config_dir);
            if serves {
                taker.ask(r#"say {"type":"serving"}"#);
            }
            let waiting = relay.send(&relay.request(SESSION, "waited")).await;

            taker.tell(fault);

            assert_eq!(answer(waiting).await, OK, "{fault}, serving: {serves}");
            taker.ended();
            drop(before);
            let waited = deliveries.recv().await.expect("a delivery");
            assert_eq!(waited.body, "waited");
            drop(waited);
            relay.quit().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_relay_that_hangs_is_ended_and_the_old_one_serves_on() {
    let no_wait = Duration::ZERO;
    let (adopted, serving) = (PATIENT.adopted, PATIENT.serving);
    for (adopted, serving) in [(no_wait, serving), (adopted, no_wait)] {
        let timing = Timing {
            adopted,
            serving,
            ..PATIENT
        };
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start_with(timing, scratch_dir("hangs"), &deliver);
        let mut taker = connected_taker(relay.port);
        if adopted == no_wait {
            // It may be ended before it can answer the test.
            taker.tell(&format!("say {}", take(&relay.config_dir)));
        } else {
            adopt(&mut taker, &relay.config_dir);
            taker.tell(r#"say {"type":"adopted"}"#);
        }

        taker.ended();

        relay.post("s", "after").await;
        drop(deliveries.recv().await.expect("a delivery"));
        relay.quit().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_whose_sender_is_gone_is_refused_and_nobody_is_ended() {
    let (deliver, _deliveries) = held_delivery();
    let relay = Running::start(scratch_dir("gone"), &deliver);
    for leaves in [false, true] {
        let (port, channel) = held_channel();
        let mut taker = connected_taker(port);
        let mut link = client::accept(&channel).await;
        taker.ask(&format!("say {}", take(&relay.config_dir)));
        if leaves {
            taker.tell("leave");
            taker.ended();
        } else {
            // Its process lives on, as any other would that got its id.
            taker.ask("hang-up");
        }

        let request = link.next_line().await.expect("it can still be read");
        let refused = Giving::prepare(&mut link, &parse(&request), &relay.shared).err();

        assert_eq!(refused, Some(Refusal::Process), "leaves: {leaves}");
        if !leaves {
            assert_eq!(taker.ask("hang-up"), "done", "it still runs");
        }
    }
    relay.quit().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_that_is_dropped_leaves_the_old_relay_serving() {
    for step in ["adopted", "yours", "serving"] {
        let (deliver, mut deliveries) = held_delivery();
        let relay = Running::start(scratch_dir("dropped-give"), &deliver);
        // Held, so that the handover cannot be over before it is dropped.
        relay.post("s", "before").await;
        let before = deliveries.recv().await.expect("a delivery");
        let (port, channel) = held_channel();
        let mut taker = connected_taker(port);
        let mut link = client::accept(&channel).await;
        let shared = Arc::clone(&relay.shared);
        let giving = tokio::spawn(async move {
            let request = link.next_line().await.expect("a request");
            give(&mut link, &parse(&request), &shared).await
        });
        if step == "adopted" {
            adopt(&mut taker, &relay.config_dir);
        } else {
            take_over(&mut taker, &relay.config_dir);
        }
        if step == "serving" {
            taker.ask(r#"say {"type":"serving"}"#);
        }
        let waiting = relay.send(&relay.request(SESSION, "waited")).await;

        giving.abort();

        assert!(giving.await.is_err(), "it was dropped at {step}");
        assert_eq!(answer(waiting).await, OK, "{step}");
        taker.ended();
        drop(before);
        drop(deliveries.recv().await.expect("a delivery"));
        relay.quit().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_events_stay_below_the_promised_stamp_and_a_resumed_relay_uses_the_clock() {
    let (deliver, mut deliveries) = held_delivery();
    let relay = Running::start(scratch_dir("stamps"), &deliver);
    let late = relay.request("X-RT-Hook-Session: late\r\n", "late");
    let (start, rest) = late.split_at(late.len() - 2);
    let mut late = relay.send(start).await;
    // Connections are accepted in order, so the unfinished one is by now.
    relay.post("s", "before").await;
    let before = deliveries.recv().await.expect("a delivery");
    let mut taker = connected_taker(relay.port);
    let promised = take_over(&mut taker, &relay.config_dir);

    late.write_all(rest.as_bytes()).await.expect("finish it");
    assert_eq!(answer(late).await, OK);
    let late = deliveries.recv().await.expect("a delivery");
    assert_eq!(late.body, "late");
    // The first of the 256 stamps that the promise leaves room for.
    assert_eq!(late.stamp, promised - 255);
    assert!(late.stamp > before.stamp);

    taker.tell("leave");
    taker.ended();
    let clock = hook::unix_nanos();
    relay.post("t", "after").await;
    let after = deliveries.recv().await.expect("a delivery");
    assert!(after.stamp >= clock, "{} is not the clock", after.stamp);
    drop((before, late, after));
    relay.quit().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_that_cannot_be_met_is_refused_and_says_why() {
    let (deliver, mut deliveries) = held_delivery();
    let relay = Running::start(scratch_dir("refused-take"), &deliver);
    let elsewhere = scratch_dir("elsewhere");
    let mut client = Client::connect(relay.port).await;
    let refused = |reason: &str| json!({"type": "refused", "reason": reason});
    let own = take(&relay.config_dir);
    for (message, reason) in [
        (own.replace("\"protocol\":1", "\"protocol\":2"), "protocol"),
        (r#"{"type":"take"}"#.to_owned(), "protocol"),
        (r#"{"type":"take","protocol":1}"#.to_owned(), "config_dir"),
        (take(&elsewhere), "config_dir"),
        (take(&elsewhere.join("missing")), "config_dir"),
        // It could not end the process that asks without ending itself.
        (own.clone(), "process"),
    ] {
        assert_eq!(client.ask(&message).await, refused(reason), "{message}");
    }

    let mut taker = connected_taker(relay.port);
    adopt(&mut taker, &relay.config_dir);
    assert_eq!(client.ask(&own).await, refused("busy"));
    assert_eq!(client.ask(r#"{"type":"quit"}"#).await, refused("busy"));
    assert_eq!(client.ask(r#"{"type":"status"}"#).await["type"], "status");
    taker.tell("leave");
    taker.ended();

    relay.post("s", "held").await;
    let held = deliveries.recv().await.expect("a delivery");
    while client.ask(r#"{"type":"quit"}"#).await == refused("busy") {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(client.ask(&own).await, refused("quitting"));
    drop(held);
    let exit = relay.serving.await.expect("the relay task");
    assert_eq!(exit.code(), 0);
    for dir in [&relay.config_dir, &elsewhere] {
        let _ = std::fs::remove_dir_all(dir);
    }
}
