//! The relay as a process of its own: its command line, exit codes, working
//! folder and log. The test binary runs itself as the relay, so that these hold
//! on a machine whose tests run elevated too, where the real one would refuse.

#![expect(
    clippy::expect_used,
    clippy::exit,
    reason = "tests fail loudly on setup errors, and one stands in for main"
)]

use super::control::client::Client;
use super::give::tests::{adopt, connected_taker, hear_yours, take_over};
use super::tests::{PATIENT, answer, free_port, is_serving, scratch_dir};
use super::{Timing, run_as};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The relay's port, for the test binary run as one; the config folder is
/// `config` in the folder it starts in.
const PORT_ENV: &str = "RT_RELAY_PROCESS_TEST_PORT";
/// The relay's build, and whether it is started with `--replace`.
const BUILD_ENV: &str = "RT_RELAY_PROCESS_TEST_BUILD";
const REPLACE_ENV: &str = "RT_RELAY_PROCESS_TEST_REPLACE";
/// Set for a relay that gives the one it replaces no time to end.
const IMPATIENT_ENV: &str = "RT_RELAY_PROCESS_TEST_IMPATIENT";

#[test]
#[ignore = "a_relay_process_reports_how_it_ended runs it as the relay"]
fn relay_process() {
    let Ok(port) = std::env::var(PORT_ENV) else {
        return;
    };
    let build = std::env::var(BUILD_ENV).expect("the build");
    let line = [
        "relay",
        "--config-dir",
        "config",
        "--build",
        &build,
        "--port",
        &port,
    ];
    let replace = std::env::var_os(REPLACE_ENV).map(|_| "--replace");
    let old_end = std::env::var_os(IMPATIENT_ENV).map_or(PATIENT.old_end, |_| Duration::ZERO);
    let timing = Timing { old_end, ..PATIENT };
    let code = run_as(
        line.into_iter().chain(replace).map(OsString::from),
        Ok(false),
        timing,
        &mut std::io::stderr(),
    );
    // Relative on purpose: it lands in the folder the relay worked in.
    std::fs::write(format!("worked-here-{code}"), "").expect("leave a mark");
    std::process::exit(code);
}

/// A relay process, killed when dropped.
pub(super) struct Relay(Child);

impl Relay {
    /// Starts one of build `b1` in `dir`.
    fn start(dir: &Path, port: u16) -> Self {
        Self::start_as(dir, port, "b1", &[])
    }

    /// Starts one that is to take over from a relay of another build.
    pub(super) fn replacing(dir: &Path, port: u16, build: &str) -> Self {
        Self::start_as(dir, port, build, &[REPLACE_ENV])
    }

    /// The same, but it ends that relay unless that has ended by itself at once.
    pub(super) fn replacing_impatiently(dir: &Path, port: u16, build: &str) -> Self {
        Self::start_as(dir, port, build, &[REPLACE_ENV, IMPATIENT_ENV])
    }

    /// Starts one in `dir` with each of `marks` set in its environment, and a
    /// session's log named there.
    fn start_as(dir: &Path, port: u16, build: &str, marks: &[&str]) -> Self {
        let child = Command::new(std::env::current_exe().expect("the test binary"))
            .envs(marks.iter().map(|mark| (mark, "1")))
            .args([
                "relay::process_tests::relay_process",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .current_dir(dir)
            .env(PORT_ENV, port.to_string())
            .env(BUILD_ENV, build)
            .env("RUSTLING_TULIP_TRACER_LOG", dir.join("session.log"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn();
        Self(child.expect("start a relay process"))
    }

    pub(super) fn exit_code(&mut self) -> Option<i32> {
        self.0.wait().expect("wait for the relay process").code()
    }

    /// The process's id.
    pub(super) fn id(&self) -> u32 {
        self.0.id()
    }

    /// Ends it as a crash would, unless it is ending by itself.
    pub(super) fn kill(&mut self) {
        // Windows refuses this for a process that is on its way out.
        let _ = self.0.kill();
        self.0.wait().expect("wait for the relay process");
    }

    pub(super) fn has_ended(&mut self) -> bool {
        self.0.try_wait().expect("look at the relay").is_some()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A folder for relay processes, with their config folder in it.
pub(super) fn relay_dir(name: &str) -> PathBuf {
    let dir = scratch_dir(name);
    std::fs::create_dir(dir.join("config")).expect("create the config folder");
    dir
}

/// Starts a relay process in `dir` that serves, and returns its port.
pub(super) async fn serving_in(dir: &Path) -> (u16, Relay) {
    serving_as(dir, &[]).await
}

async fn serving_as(dir: &Path, marks: &[&str]) -> (u16, Relay) {
    loop {
        let port = free_port();
        let mut relay = Relay::start_as(dir, port, "b1", marks);
        if is_serving(port, || relay.has_ended()).await {
            return (port, relay);
        }
        assert_eq!(relay.exit_code(), Some(4), "only a held port is retried");
    }
}

#[tokio::test]
async fn of_two_relay_processes_started_at_once_one_serves() {
    let dir = relay_dir("process-race");
    let (port, mut relays) = loop {
        let port = free_port();
        let mut relays = [Relay::start(&dir, port), Relay::start(&dir, port)];
        let mut has_ended = || {
            let ended = |relay: &mut Relay| relay.0.try_wait().expect("look at it").is_some();
            relays.iter_mut().all(ended)
        };
        if is_serving(port, &mut has_ended).await {
            break (port, relays);
        }
        let codes = relays.each_mut().map(Relay::exit_code);
        assert!(codes.contains(&Some(4)), "only a held port is retried");
    };

    // The one that does not serve ends by itself.
    let loser = loop {
        let ended = |relay: &mut Relay| relay.0.try_wait().expect("look at it").is_some();
        if let Some(loser) = relays.iter_mut().position(ended) {
            break loser;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(relays[loser].exit_code(), Some(3));
    let mut client = Client::connect(port).await;
    client.ask(r#"{"type":"quit"}"#).await;
    assert_eq!(relays[1 - loser].exit_code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_start_beside_a_serving_relay_leaves_its_full_log_in_place() {
    let dir = relay_dir("process-log");
    let (port, mut relay) = serving_in(&dir).await;
    let log = dir.join("config").join("relay.log");
    let file = std::fs::OpenOptions::new().write(true).open(&log);
    let file = file.expect("open the log");
    file.set_len(1024 * 1024 + 1).expect("fill the log");

    assert_eq!(Relay::start(&dir, port).exit_code(), Some(3));

    assert!(!log.with_extension("log.1").exists(), "it was set aside");
    let mut client = Client::connect(port).await;
    client.ask(r#"{"type":"quit"}"#).await;
    assert_eq!(relay.exit_code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_process_ends_well_once_a_new_relay_serves() {
    let dir = relay_dir("process-handover");
    let (port, mut relay) = serving_in(&dir).await;
    let mut taker = connected_taker(port);
    take_over(&mut taker, &dir.join("config"));

    taker.ask(r#"say {"type":"serving"}"#);

    assert_eq!(taker.ask("hear"), r#"{"type":"drained"}"#);
    assert_eq!(relay.exit_code(), Some(0));
    let hook = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
    let hook = tokio::spawn(answer(hook.expect("the port is still open")));
    taker.ask("serve after the old one");
    assert_eq!(hook.await.expect("the hook"), "after the old one");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_relay_slower_than_the_standard_waits_still_takes_over() {
    let dir = relay_dir("process-slow");
    let (port, mut relay) = serving_in(&dir).await;
    let mut taker = connected_taker(port);
    let config_dir = dir.join("config");
    // What a loaded machine adds, and more than the product would wait.
    let slowly = Timing::STANDARD.adopted.max(Timing::STANDARD.serving) * 3 / 2;

    adopt(&mut taker, &config_dir);
    std::thread::sleep(slowly);
    hear_yours(&mut taker);
    std::thread::sleep(slowly);
    taker.ask(r#"say {"type":"serving"}"#);

    assert_eq!(taker.ask("hear"), r#"{"type":"drained"}"#);
    assert_eq!(relay.exit_code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn only_a_replacing_start_of_another_build_takes_over() {
    let dir = relay_dir("process-replace");
    // With nobody there, it starts as any other.
    let (port, mut relay) = serving_as(&dir, &[REPLACE_ENV]).await;
    assert_eq!(Relay::replacing(&dir, port, "b1").exit_code(), Some(3));
    let mut other = Relay::start_as(&dir, port, "b2", &[]);
    assert_eq!(other.exit_code(), Some(3));

    let mut client = Client::connect(port).await;
    assert_eq!(client.ask(r#"{"type":"status"}"#).await["build"], "b1");
    client.ask(r#"{"type":"quit"}"#).await;
    assert_eq!(relay.exit_code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_relay_process_reports_how_it_ended() {
    let dir = relay_dir("process");
    let config_dir = dir.join("config");
    std::fs::write(dir.join("session.log"), "kept").expect("write a session's log");

    let foreign = std::net::TcpListener::bind("127.0.0.1:0").expect("a foreign listener");
    let held = foreign.local_addr().expect("its address").port();
    assert_eq!(Relay::start(&dir, held).exit_code(), Some(4));

    let (port, mut relay) = serving_in(&dir).await;
    assert_eq!(Relay::start(&dir, port).exit_code(), Some(3));
    let mut client = Client::connect(port).await;
    let status = client.ask(r#"{"type":"status"}"#).await;
    let shown = Path::new(status["config_dir"].as_str().expect("a path"));
    assert!(shown.is_absolute(), "{}", shown.display());
    let same = |path: &Path| std::fs::canonicalize(path).expect("resolve the config folder");
    assert_eq!(same(shown), same(&config_dir));
    assert_eq!(status["build"], "b1");
    client.ask(r#"{"type":"quit"}"#).await;
    assert_eq!(relay.exit_code(), Some(0));

    assert!(
        config_dir.join("worked-here-0").exists(),
        "its working folder"
    );
    let log = std::fs::read_to_string(config_dir.join("relay.log")).expect("the log");
    for line in [
        "relay: serving",
        "a relay already serves",
        "listen on 127.0.0.1",
        "relay: quit",
    ] {
        assert!(log.contains(line), "{line:?} is missing: {log}");
    }
    let session_log = std::fs::read(dir.join("session.log")).expect("the session's log");
    assert_eq!(session_log, b"kept");
    let _ = std::fs::remove_dir_all(&dir);
}
