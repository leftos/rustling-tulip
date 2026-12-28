//! The relay as a process of its own: its command line, exit codes, working
//! folder and log. The test binary runs itself as the relay, so that these hold
//! on a machine whose tests run elevated too, where the real one would refuse.

#![expect(
    clippy::expect_used,
    clippy::exit,
    reason = "tests fail loudly on setup errors, and one stands in for main"
)]

use super::control::client::Client;
use super::run_as;
use super::tests::{free_port, is_serving, scratch_dir};
use std::ffi::OsString;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// The relay's port, for the test binary run as one; the config folder is
/// `config` in the folder it starts in.
const PORT_ENV: &str = "RT_RELAY_PROCESS_TEST_PORT";

#[test]
#[ignore = "a_relay_process_reports_how_it_ended runs it as the relay"]
fn relay_process() {
    let Ok(port) = std::env::var(PORT_ENV) else {
        return;
    };
    let line = [
        "relay",
        "--config-dir",
        "config",
        "--build",
        "b1",
        "--port",
        &port,
    ];
    let code = run_as(
        line.into_iter().map(OsString::from),
        Ok(false),
        &mut std::io::stderr(),
    );
    // Relative on purpose: it lands in the folder the relay worked in.
    std::fs::write(format!("worked-here-{code}"), "").expect("leave a mark");
    std::process::exit(code);
}

/// A relay process, killed when dropped.
struct Relay(Child);

impl Relay {
    /// Starts one in `dir`, with a session's log named in its environment.
    fn start(dir: &Path, port: u16) -> Self {
        let child = Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "relay::process_tests::relay_process",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .current_dir(dir)
            .env(PORT_ENV, port.to_string())
            .env("RUSTLING_TULIP_TRACER_LOG", dir.join("session.log"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn();
        Self(child.expect("start a relay process"))
    }

    fn exit_code(&mut self) -> Option<i32> {
        self.0.wait().expect("wait for the relay process").code()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn a_relay_process_reports_how_it_ended() {
    let dir = scratch_dir("process");
    let config_dir = dir.join("config");
    std::fs::create_dir(&config_dir).expect("create the config folder");
    std::fs::write(dir.join("session.log"), "kept").expect("write a session's log");

    let foreign = std::net::TcpListener::bind("127.0.0.1:0").expect("a foreign listener");
    let held = foreign.local_addr().expect("its address").port();
    assert_eq!(Relay::start(&dir, held).exit_code(), Some(4));

    let (port, mut relay) = loop {
        let port = free_port();
        let mut relay = Relay::start(&dir, port);
        let has_ended = || relay.0.try_wait().expect("look at the relay").is_some();
        if is_serving(port, has_ended).await {
            break (port, relay);
        }
        assert_eq!(relay.exit_code(), Some(4), "only a held port is retried");
    };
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
        "another relay holds",
        "listen on 127.0.0.1",
        "relay: quit",
    ] {
        assert!(log.contains(line), "{line:?} is missing: {log}");
    }
    let session_log = std::fs::read(dir.join("session.log")).expect("the session's log");
    assert_eq!(session_log, b"kept");
    let _ = std::fs::remove_dir_all(&dir);
}
