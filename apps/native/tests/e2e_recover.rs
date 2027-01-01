//! End-to-end spec for session recovery: a real daemon isolated under
//! `.tmp/native-e2e/`, its real tracers and `crates/agents/claude/fake`. A
//! session's tracer is killed, the daemon records the session as lost, and
//! the history recovers it as Claude resuming its conversation and as a
//! plain shell typing `claude --settings … --resume`, which runs the
//! harness's `claude` stub. Ignored by default; run by `.\rt.ps1 native-e2e`.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

#[expect(dead_code, reason = "each spec file uses its own share of the helper")]
mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui::TestAppContext;
use protocol::{
    ClientMessage, DaemonMessage, RecoverAs, RecoverItem, RecoverItemResult, SessionEnd,
    SessionHistoryItem, SessionKind, SessionMode, SessionSnapshot,
};
use serde_json::{Value, json};
use support::Harness;
use support::live::{
    HANG_GUARD, LiveClient, LiveDaemon, STUB_MARKER, kill_process, processes_under,
    spawn_default_agent_in_place, spawn_shell,
};

/// The conversation the recovered shell resumes.
const SHELL_CONVERSATION: &str = "abc-123";
/// The line the tracer logs with the program and args it spawns.
const SPAWN_LINE: &str = "about to spawn child";
/// The line the tracer logs once its child is in the kill-on-close job, so
/// killing the tracer alone takes the child with it. Only a Windows tracer
/// binds its child to a job.
#[cfg(windows)]
const BIND_LINE: &str = "supervisor: child bound to kill-on-close job";
/// The lines a tracer logs when its child never reaches the job: no spawn, no
/// pid, or a failed bind.
#[cfg(windows)]
const BIND_FAILURES: [&str; 3] = [
    "supervisor: child spawn failed",
    "supervisor: portable-pty returned no child pid",
    "supervisor: could not bind child to kill-on-close job",
];
/// The branch the fixture repo switches to after its Claude session ends.
const MOVED_ON: &str = "moved-on";
/// A key the daemon seals by its name: it has a `KEY` segment.
const SECRET_KEY: &str = "RT_TEST_API_KEY";
/// The service the daemon files secrets under; an isolated daemon's carries a
/// `:<hash>` suffix after it.
const SECRET_SERVICE: &str = "rustling-tulip";
/// How many hex characters of the config dir's hash an isolated service
/// carries, as `crates/daemon/src/env_secrets.rs` cuts it.
const SERVICE_HASH_LEN: usize = 8;
/// The endpoint the daemon's provider table routes a `DeepSeek` session to.
const DEEPSEEK_BASE_URL: &str = "https://api.deepseek.com/anthropic";

/// Asserts the shim's runtime is on `PATH`: `fake-claude` runs under `node`.
fn require_node() {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");
}

/// Runs `git -C repo <args>`, asserting it succeeded, and returns its
/// trimmed stdout.
fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Waits until the view's latest state is open on `daemon`'s port with no
/// connecting overlay.
fn wait_connected(h: &mut Harness<'_>, client: &LiveClient, daemon: &LiveDaemon) {
    let port = daemon.handshake().port;
    h.wait_until("the footer to show the daemon's port", |_| {
        client
            .latest()
            .is_some_and(|(open_port, overlay)| open_port == Some(port) && overlay.is_none())
    });
}

/// The newest snapshot the daemon sent of a session `pick` accepts.
fn snapshot(
    client: &LiveClient,
    pick: impl Fn(&SessionSnapshot) -> bool,
) -> Option<SessionSnapshot> {
    client.find_message(|msg| match msg {
        DaemonMessage::SessionUpdated { session, .. } => pick(session).then(|| session.clone()),
        DaemonMessage::Sessions { sessions } => sessions.iter().find(|s| pick(s)).cloned(),
        _ => None,
    })
}

/// Waits for a snapshot `pick` accepts and returns it.
fn wait_snapshot(
    h: &mut Harness<'_>,
    client: &LiveClient,
    what: &str,
    pick: impl Fn(&SessionSnapshot) -> bool,
) -> SessionSnapshot {
    let mut found = None;
    h.wait_until(what, |_| {
        found = snapshot(client, &pick);
        found.is_some()
    });
    found.expect("the wait just found it")
}

/// `session_id`'s tracer log, once the tracer has written it.
fn tracer_log(daemon: &LiveDaemon, session_id: &str) -> Option<String> {
    let log = daemon
        .config_dir()
        .join("logs")
        .join(format!("tracer-{session_id}.log"));
    std::fs::read_to_string(log).ok()
}

/// The first line of `log` containing `needle`.
fn line_with<'a>(log: &'a str, needle: &str) -> Option<&'a str> {
    log.lines().find(|line| line.contains(needle))
}

/// The first line of `session_id`'s tracer log containing `needle`, once the
/// log has one.
fn tracer_log_line(daemon: &LiveDaemon, session_id: &str, needle: &str) -> Option<String> {
    line_with(&tracer_log(daemon, session_id)?, needle).map(str::to_owned)
}

fn wait_spawn_line(h: &mut Harness<'_>, daemon: &LiveDaemon, session_id: &str) -> String {
    let mut line = None;
    h.wait_until("the tracer's spawn line", |_| {
        line = tracer_log_line(daemon, session_id, SPAWN_LINE);
        line.is_some()
    });
    line.expect("the wait just found it")
}

/// The daemon's history entry for `session_id`, as it wrote it.
fn history_entry(daemon: &LiveDaemon, session_id: &str) -> Option<Value> {
    let path = daemon
        .config_dir()
        .join("history")
        .join(format!("{session_id}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Waits for `session_id`'s history entry and returns it, failing at once
/// when the session ended any other way than `tracer_lost`.
fn wait_tracer_lost(h: &mut Harness<'_>, daemon: &LiveDaemon, session_id: &str) -> Value {
    let mut entry = None;
    h.wait_until("a tracer_lost history entry", |_| {
        entry = history_entry(daemon, session_id);
        if let Some(found) = &entry {
            let end = &found["end"]["type"];
            let end_type = end.as_str().map_or_else(|| end.to_string(), str::to_owned);
            assert!(
                end_type == "tracer_lost",
                "expected a tracer_lost history entry for {session_id}, found {end_type}: {found}"
            );
        }
        entry.is_some()
    });
    entry.expect("the wait just found it")
}

/// The folder the daemon recovers `entry` in: its last reported folder, else
/// the one it started in, else its first member's.
fn entry_folder(entry: &Value) -> String {
    ["current_cwd", "primary_cwd"]
        .iter()
        .find_map(|key| entry[key].as_str())
        .or_else(|| entry["members"][0]["worktree_path"].as_str())
        .filter(|folder| !folder.is_empty())
        .expect("the history entry names a folder")
        .to_owned()
}

/// Kills `session_id`'s tracer alone, found by the pid its sidecar names
/// among the processes running from this daemon's own binaries dir, once its
/// log shows the child bound to its kill-on-close job. Killing the tree could
/// end the child first, and the tracer would then report an exit, not a loss.
fn kill_session_tracer(h: &mut Harness<'_>, daemon: &LiveDaemon, session_id: &str) {
    let meta = daemon
        .config_dir()
        .join("sessions")
        .join(session_id)
        .join("meta.json");
    let binaries = daemon.binaries_dir();
    let mut target: Option<(u32, PathBuf)> = None;
    h.wait_until("the session's tracer in its sidecar and running", |_| {
        let pid = std::fs::read_to_string(&meta)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|meta| meta["tracer_pid"].as_u64())
            .and_then(|pid| u32::try_from(pid).ok());
        target = pid.and_then(|pid| {
            processes_under(&binaries)
                .into_iter()
                .find(|(running, _)| *running == pid)
        });
        target.is_some()
    });
    let (pid, _) = target.expect("the wait just found it");
    assert_running_tracer(pid, &binaries);
    #[cfg(windows)]
    wait_child_bound(h, daemon, session_id, pid, &binaries);
    assert_running_tracer(pid, &binaries);
    kill_process(pid);
}

/// Asserts `pid` is still running a tracer image from `binaries`, so the kill
/// never lands on a process that reused the pid.
fn assert_running_tracer(pid: u32, binaries: &Path) {
    let image = processes_under(binaries)
        .into_iter()
        .find_map(|(running, image)| (running == pid).then_some(image));
    assert!(
        image.is_some(),
        "tracer pid {pid} is no longer running from {}",
        binaries.display()
    );
    let image = image.expect("asserted just above");
    let name = image
        .file_name()
        .map_or_default(|name| name.to_string_lossy().to_ascii_lowercase());
    assert!(
        image.starts_with(binaries) && name.starts_with("rt-tracer"),
        "pid {pid} runs {}, not a tracer from {}",
        image.display(),
        binaries.display()
    );
}

/// Waits until `session_id`'s tracer logs its child bound to its kill-on-close
/// job, failing at once when the log shows the bind cannot happen or the
/// tracer `pid` is gone.
#[cfg(windows)]
fn wait_child_bound(
    h: &mut Harness<'_>,
    daemon: &LiveDaemon,
    session_id: &str,
    pid: u32,
    binaries: &Path,
) {
    h.wait_until("the tracer's child bound to its job", |_| {
        let log = tracer_log(daemon, session_id).unwrap_or_default();
        if line_with(&log, BIND_LINE).is_some() {
            return true;
        }
        let failure = BIND_FAILURES
            .iter()
            .find_map(|needle| line_with(&log, needle));
        assert!(
            failure.is_none(),
            "the tracer for {session_id} never bound its child to its job: {}",
            failure.unwrap_or_default()
        );
        assert!(
            processes_under(binaries)
                .iter()
                .any(|(running, _)| *running == pid),
            "the tracer {pid} for {session_id} exited before binding its child to its job"
        );
        false
    });
}

/// The folder name Claude Code files `cwd`'s transcripts under.
fn encode_project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// A two-line transcript of conversation `id` recorded in `cwd`.
fn write_transcript(daemon: &LiveDaemon, cwd: &str, id: &str) {
    let dir = daemon
        .agent_home(&agent_registry::default_agent())
        .join("projects")
        .join(encode_project_dir(cwd));
    std::fs::create_dir_all(&dir).expect("create the transcript's project folder");
    let head = json!({ "type": "system", "cwd": cwd, "sessionId": id });
    let user = json!({
        "type": "user",
        "cwd": cwd,
        "sessionId": id,
        "message": { "role": "user", "content": "recover this conversation" },
    });
    std::fs::write(dir.join(format!("{id}.jsonl")), format!("{head}\n{user}\n"))
        .expect("write the transcript");
}

/// Asks for the history and returns the item for `session_id`.
fn list_history(
    h: &mut Harness<'_>,
    client: &LiveClient,
    request_id: &str,
    session_id: &str,
) -> SessionHistoryItem {
    client.send(ClientMessage::ListSessionHistory {
        request_id: Some(request_id.to_owned()),
    });
    let mut items = None;
    h.wait_until("the session history reply", |_| {
        items = client.find_message(|msg| match msg {
            DaemonMessage::SessionHistory {
                request_id: Some(id),
                items,
            } if id == request_id => Some(items.clone()),
            _ => None,
        });
        items.is_some()
    });
    items
        .expect("the wait just found it")
        .into_iter()
        .find(|item| item.entry.session_id == session_id)
        .expect("the history lists the ended session")
}

/// Sends one recovery and returns the daemon's results for it.
fn recover(
    h: &mut Harness<'_>,
    client: &LiveClient,
    request_id: &str,
    item: RecoverItem,
) -> Vec<RecoverItemResult> {
    client.send(ClientMessage::RecoverSessions {
        request_id: Some(request_id.to_owned()),
        items: vec![item],
    });
    let mut results = None;
    h.wait_until("the recover result", |_| {
        results = client.find_message(|msg| match msg {
            DaemonMessage::RecoverResult {
                request_id: Some(id),
                results,
            } if id == request_id => Some(results.clone()),
            _ => None,
        });
        results.is_some()
    });
    results.expect("the wait just found it")
}

/// The one new session a recovery reports, asserting it succeeded.
fn recovered_session(results: &[RecoverItemResult], history_id: &str) -> String {
    assert_eq!(results.len(), 1, "one result per item: {results:?}");
    let result = &results[0];
    assert_eq!(result.history_id, history_id);
    assert_eq!(result.error, None, "the recovery failed: {result:?}");
    let new_id = result.session_id.clone().expect("a recovered session id");
    assert_ne!(new_id, history_id, "the recovery is a new session");
    new_id
}

/// The session's persisted scrollback, as the daemon replies to one
/// `LoadScrollback`. The reply is taken out of the client's message log, so a
/// long poll holds no more than the reply in flight.
fn scrollback(
    h: &mut Harness<'_>,
    client: &LiveClient,
    session_id: &str,
    request_id: &str,
) -> String {
    client.send(ClientMessage::LoadScrollback {
        session_id: session_id.to_owned(),
        request_id: Some(request_id.to_owned()),
    });
    let mut data = None;
    h.wait_until("the scrollback reply", |_| {
        data = client.take_message(|msg| match msg {
            DaemonMessage::Scrollback {
                request_id: Some(id),
                data_b64,
                ..
            } if id == request_id => Some(data_b64.clone()),
            _ => None,
        });
        data.is_some()
    });
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.expect("the wait just found it"))
        .expect("scrollback is base64");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `text` with quotes and all whitespace removed, so a wrapped scrollback line
/// and the shell's own quote stripping cannot fail a command comparison.
fn squeeze(text: &str) -> String {
    text.chars()
        .filter(|c| *c != '"' && !c.is_whitespace())
        .collect()
}

/// Polls the session's scrollback until it contains `want`, up to
/// [`HANG_GUARD`].
fn wait_scrollback_contains(
    h: &mut Harness<'_>,
    client: &LiveClient,
    session_id: &str,
    want: &str,
) {
    let deadline = Instant::now() + HANG_GUARD;
    for attempt in 0.. {
        let text = scrollback(h, client, session_id, &format!("scrollback-{attempt}"));
        if text.contains(want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "hung: waited {HANG_GUARD:?} for {want:?} in the scrollback; it holds {text:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Waits until fake-claude is up in the session and the session's scrollback,
/// squeezed, holds `want` squeezed: an interactive Claude session's PTY child
/// is its shell, and the daemon types the agent's command line into it.
/// Returns the squeezed scrollback.
fn wait_typed_command(
    h: &mut Harness<'_>,
    client: &LiveClient,
    session_id: &str,
    want: &str,
) -> String {
    wait_scrollback_contains(h, client, session_id, "[fake-claude] ready");
    let expected = squeeze(want);
    let deadline = Instant::now() + HANG_GUARD;
    let mut attempt = 0;
    loop {
        let typed = squeeze(&scrollback(
            h,
            client,
            session_id,
            &format!("typed-{session_id}-{attempt}"),
        ));
        if typed.contains(&expected) {
            return typed;
        }
        assert!(
            Instant::now() < deadline,
            "hung: waited {HANG_GUARD:?} for the typed command to hold \
             {expected:?}; the scrollback holds {typed:?}"
        );
        attempt += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Registers `repo` with the daemon and returns its id.
fn register_repo(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    repo: &Path,
) -> String {
    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut repo_id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        repo_id = daemon.repo_id(repo);
        repo_id.is_some()
    });
    repo_id.expect("the repo was registered")
}

/// Steps 2–7: a Claude session loses its tracer and is recovered as Claude
/// resuming its conversation, once.
fn recover_claude_session(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    repo_id: &str,
) {
    client.send(spawn_default_agent_in_place(repo_id));
    let session = wait_snapshot(h, client, "the claude session's snapshot", |s| {
        s.mode == SessionMode::Interactive
    });
    let conversation = session
        .conversation_id
        .clone()
        .expect("a spawned claude session carries its conversation id");
    wait_spawn_line(h, daemon, &session.id);
    wait_typed_command(
        h,
        client,
        &session.id,
        &format!("--session-id {conversation}"),
    );
    let cwd = &session
        .members
        .first()
        .expect("an in-place session has a member")
        .worktree_path;
    write_transcript(daemon, cwd, &conversation);

    kill_session_tracer(h, daemon, &session.id);
    wait_tracer_lost(h, daemon, &session.id);
    let item = list_history(h, client, "history-claude", &session.id);
    assert_eq!(item.entry.end, SessionEnd::TracerLost);
    let candidates: Vec<&str> = item.candidates.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        candidates,
        [conversation.as_str()],
        "the one known conversation"
    );

    // The repo moves on after the session ended: recovery must run on the
    // branch it has now, not check the recorded `main` out again.
    let repo = Path::new(cwd);
    git_out(repo, &["switch", "-q", "-c", MOVED_ON]);
    let status_before = git_out(repo, &["status", "--porcelain"]);

    let recover_item = RecoverItem {
        history_id: session.id.clone(),
        conversation_id: Some(conversation.clone()),
        how: RecoverAs::Agent,
    };
    let results = recover(h, client, "recover-claude", recover_item.clone());
    let new_id = recovered_session(&results, &session.id);
    let recovered = wait_snapshot(h, client, "the recovered claude's snapshot", |s| {
        s.id == new_id
    });
    assert_eq!(recovered.kind, SessionKind::Single, "{recovered:?}");
    let member = recovered
        .members
        .first()
        .expect("a single session has a member");
    assert_eq!(member.repo_id, repo_id, "recovered under the fixture repo");
    assert_eq!(
        member.branch, MOVED_ON,
        "labelled with the branch it runs on"
    );
    assert!(
        recovered.label.contains(MOVED_ON),
        "the label names the branch it runs on: {}",
        recovered.label
    );
    assert_eq!(git_out(repo, &["branch", "--show-current"]), MOVED_ON);
    assert_eq!(git_out(repo, &["status", "--porcelain"]), status_before);
    wait_spawn_line(h, daemon, &new_id);
    let typed = wait_typed_command(h, client, &new_id, &format!("--resume {conversation}"));
    assert!(
        !typed.contains("--session-id"),
        "the recovered launch takes no fresh --session-id: {typed}"
    );
    h.wait_until("recovered_at on the history entry", |_| {
        history_entry(daemon, &session.id).is_some_and(|entry| entry["recovered_at"].is_string())
    });
    let again = recover(h, client, "recover-claude-again", recover_item);
    assert_eq!(again.len(), 1, "one result per item: {again:?}");
    assert_eq!(again[0].error.as_deref(), Some("already recovered"));
    assert_eq!(again[0].session_id, None);
}

/// Step 8: a plain shell loses its tracer and is recovered as a shell that
/// types `claude --settings <path> --resume <conversation>`, naming the hook
/// settings file its spawn wrote.
fn recover_shell_session(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    folder: &Path,
) {
    client.send(spawn_shell(folder));
    let session = wait_snapshot(h, client, "the shell's snapshot", |s| {
        s.mode == SessionMode::PlainShell
    });
    kill_session_tracer(h, daemon, &session.id);
    let entry = wait_tracer_lost(h, daemon, &session.id);
    write_transcript(daemon, &entry_folder(&entry), SHELL_CONVERSATION);

    let results = recover(
        h,
        client,
        "recover-shell",
        RecoverItem {
            history_id: session.id.clone(),
            conversation_id: Some(SHELL_CONVERSATION.to_owned()),
            how: RecoverAs::ShellResume,
        },
    );
    let new_id = recovered_session(&results, &session.id);
    wait_snapshot(h, client, "the recovered shell's snapshot", |s| {
        s.id == new_id && s.mode == SessionMode::PlainShell
    });
    // The stub prints its marker and arguments: the typed command ran, and
    // ran the stub rather than the user's `claude`. The command names the
    // recovered session's own hook settings file, so its status is
    // hook-driven. The scrollback is the raw ConPTY stream, so the PTY's
    // wrapping and the shell's quote stripping must not fail the comparison.
    let settings = daemon
        .config_dir()
        .join("sessions")
        .join(&new_id)
        .join("hook-settings.json");
    wait_scrollback_contains(h, client, &new_id, STUB_MARKER);
    let expected = squeeze(&format!(
        "{STUB_MARKER} --settings {} --resume {SHELL_CONVERSATION}",
        settings.display()
    ));
    let deadline = Instant::now() + HANG_GUARD;
    for attempt in 0.. {
        let typed = squeeze(&scrollback(
            h,
            client,
            &new_id,
            &format!("scrollback-shell-{attempt}"),
        ));
        if typed.contains(&expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "hung: waited {HANG_GUARD:?} for the recovered shell to run \
             {expected:?}; the scrollback holds {typed:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// An interactive spawn of the agent selection `agent`, in place in
/// `repo_id`'s checkout, with `extra_env` rows on it.
fn spawn_agent_in_place(repo_id: &str, agent: &Value, extra_env: &[(&str, &str)]) -> ClientMessage {
    serde_json::from_value(json!({
        "type": "spawn_session",
        "label": null,
        "target": {
            "kind": "single",
            "repo_id": repo_id,
            "branch_name": "main",
            "base_branch": null,
            "use_worktree": false,
        },
        "mode": "interactive",
        "initial_prompt": null,
        "dangerously_skip_permissions": false,
        "agent": agent,
        "extra_env": extra_env,
    }))
    .expect("spawn request fixture")
}

/// Types `line` into `session_id` as the client would, with a carriage return
/// that ends it.
fn type_line(client: &LiveClient, session_id: &str, line: &str) {
    client.send(ClientMessage::SendInput {
        session_id: session_id.to_owned(),
        data_b64: base64::engine::general_purpose::STANDARD.encode(format!("{line}\r")),
        automatic: false,
    });
}

/// The lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The Credential Manager service `daemon` files its secrets under:
/// `rustling-tulip:` and the first hex of the SHA-256 of its config dir, made
/// absolute as the daemon's `paths::config_dir` makes it.
fn isolated_service(daemon: &LiveDaemon) -> String {
    let config = std::path::absolute(daemon.config_dir()).expect("the config dir made absolute");
    let mut hex = sha256_hex(config.to_string_lossy().as_bytes());
    hex.truncate(SERVICE_HASH_LEN);
    format!("{SECRET_SERVICE}:{hex}")
}

/// The generic credential `windows-native-keyring-store`'s default store files
/// (`service`, `user`) under: `{user}.{service}`, the daemon's user being
/// `env/<key>/<id>`.
fn credential_target(service: &str, key: &str, id: &str) -> String {
    format!("env/{key}/{id}.{service}")
}

/// The (key, id) of every value the daemon under `config` indexed as sealed.
fn indexed_secrets(config: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(config.join("env-secrets.json")) else {
        return Vec::new();
    };
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let key = entry["key"].as_str()?;
            let id = entry["id"].as_str()?;
            Some((key.to_owned(), id.to_owned()))
        })
        .collect()
}

/// Whether Credential Manager lists a credential named `target`.
fn credential_listed(target: &str) -> bool {
    Command::new("cmdkey")
        .arg(format!("/list:{target}"))
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout).contains(&format!("Target: {target}"))
        })
}

/// Every generic credential target Credential Manager lists whose service part
/// is exactly `service`: the target ends in `.{service}`.
fn targets_of_service(service: &str) -> Vec<String> {
    let Ok(out) = Command::new("cmdkey").arg("/list").output() else {
        return Vec::new();
    };
    let suffix = format!(".{service}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("Target: "))
        .map(|target| {
            target
                .strip_prefix("LegacyGeneric:target=")
                .unwrap_or(target)
        })
        .filter(|target| target.ends_with(&suffix))
        .map(str::to_owned)
        .collect()
}

/// Deletes, on drop, every Credential Manager entry filed under this run's
/// isolated service, so a failed spec leaves none behind. A target it cannot
/// delete fails the spec, or, when the spec is already failing, is named in
/// `leftover-credentials.txt` in the run's kept dir.
struct SealedSecretsCleanup {
    root: PathBuf,
    service: String,
}

impl SealedSecretsCleanup {
    fn new(daemon: &LiveDaemon) -> Self {
        let isolated = daemon
            .envs()
            .iter()
            .any(|(key, value)| *key == "RUSTLING_TULIP_CONFIG_DIR" && !value.is_empty());
        assert!(
            isolated,
            "the live daemon runs without RUSTLING_TULIP_CONFIG_DIR, so it files secrets \
             under the user's own service; this spec never touches that store"
        );
        Self {
            root: daemon.dir().to_path_buf(),
            service: isolated_service(daemon),
        }
    }
}

impl Drop for SealedSecretsCleanup {
    fn drop(&mut self) {
        for target in targets_of_service(&self.service) {
            // A failure shows as the target still listed below.
            let _ = Command::new("cmdkey")
                .arg(format!("/delete:{target}"))
                .output();
        }
        let leftovers = targets_of_service(&self.service);
        if leftovers.is_empty() {
            return;
        }
        if std::thread::panicking() {
            let mut names = leftovers.join("\n");
            names.push('\n');
            let _ = std::fs::write(self.root.join("leftover-credentials.txt"), names);
        } else {
            assert!(
                leftovers.is_empty(),
                "the teardown could not delete these test credentials: {leftovers:?}"
            );
        }
    }
}

/// Reads `path`, retrying a `PermissionDenied` (the daemon replacing the file)
/// 100 ms apart until `deadline`. `None` when the file is gone.
fn read_settled(path: &Path, deadline: Instant) -> Option<Vec<u8>> {
    let read = loop {
        match std::fs::read(path) {
            // The one transient error retried: `PermissionDenied` while the
            // daemon replaces the file. Any other error ends the read.
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            read => break read,
        }
    };
    match read {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        read => Some(
            read.map_err(|err| format!("{}: {err}", path.display()))
                .expect("read every file under the config dir"),
        ),
    }
}

/// Asserts no file under `dir` holds `needle`, naming the first that does.
/// `daemon.lock` is skipped: the running daemon holds it locked, and it carries
/// no spawn data. A file or folder the daemon removed mid-walk is skipped.
/// The whole walk shares one [`HANG_GUARD`] deadline.
fn assert_no_file_holds(dir: &Path, needle: &[u8]) {
    let deadline = Instant::now() + HANG_GUARD;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            listed => listed
                .map_err(|err| format!("{}: {err}", folder.display()))
                .expect("list a folder under the config dir"),
        };
        for entry in entries {
            let path = entry.expect("read a config dir entry").path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.file_name().is_some_and(|name| name == "daemon.lock") {
                continue;
            }
            let Some(bytes) = read_settled(&path, deadline) else {
                continue;
            };
            assert!(
                !bytes.windows(needle.len()).any(|window| window == needle),
                "{} holds the sealed secret's value",
                path.display()
            );
        }
    }
}

/// A Claude session spawned with a secret row sees its value, loses its
/// tracer and, recovered as Claude, sees it again. Returns the ended session's
/// id, which names its history entry.
fn recover_sealed_session(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    repo_id: &str,
    sentinel: &str,
) -> String {
    let hash_line = format!(
        "RT_ENV {SECRET_KEY} sha256={}",
        sha256_hex(sentinel.as_bytes())
    );
    let ask = format!("/env {SECRET_KEY}");
    client.send(spawn_agent_in_place(
        repo_id,
        &json!({ "agent": "claude", "options": {} }),
        &[(SECRET_KEY, sentinel)],
    ));
    let session = wait_snapshot(h, client, "the claude session's snapshot", |s| {
        s.mode == SessionMode::Interactive
    });
    let conversation = session
        .conversation_id
        .clone()
        .expect("a spawned claude session carries its conversation id");
    let cwd = &session
        .members
        .first()
        .expect("an in-place session has a member")
        .worktree_path;
    write_transcript(daemon, cwd, &conversation);
    wait_scrollback_contains(h, client, &session.id, "[fake-claude] ready");
    type_line(client, &session.id, &ask);
    wait_scrollback_contains(h, client, &session.id, &hash_line);

    kill_session_tracer(h, daemon, &session.id);
    wait_tracer_lost(h, daemon, &session.id);
    let results = recover(
        h,
        client,
        "recover-sealed",
        RecoverItem {
            history_id: session.id.clone(),
            conversation_id: Some(conversation),
            how: RecoverAs::Agent,
        },
    );
    let new_id = recovered_session(&results, &session.id);
    wait_snapshot(h, client, "the recovered claude's snapshot", |s| {
        s.id == new_id
    });
    wait_scrollback_contains(h, client, &new_id, "[fake-claude] ready");
    type_line(client, &new_id, &ask);
    wait_scrollback_contains(h, client, &new_id, &hash_line);
    session.id
}

/// Asserts the sealed value lives in Credential Manager and in no file under
/// the config dir, whose stored files carry its reference instead.
fn assert_sealed_on_disk(daemon: &LiveDaemon, history_id: &str, sentinel: &str) {
    let config = daemon.config_dir();
    assert_no_file_holds(&config, sentinel.as_bytes());
    assert!(
        config.join("env-secrets.json").is_file(),
        "the daemon indexed the sealed value"
    );
    let entry_path = config.join("history").join(format!("{history_id}.json"));
    let entry = std::fs::read_to_string(&entry_path).expect("read the history entry");
    assert!(
        entry.contains("${secret:"),
        "{} carries a secret reference: {entry}",
        entry_path.display()
    );
    let service = isolated_service(daemon);
    let secrets = indexed_secrets(&config);
    assert!(!secrets.is_empty(), "the index lists the sealed value");
    for (key, id) in &secrets {
        let target = credential_target(&service, key, id);
        assert!(
            credential_listed(&target),
            "Credential Manager lists no {target}: the spec's service hash or target format \
             is wrong"
        );
    }
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_a_sealed_secret_reaches_the_child_and_no_file(cx: &mut TestAppContext) {
    require_node();
    let daemon = LiveDaemon::start("sealed-secret");
    let _cleanup = SealedSecretsCleanup::new(&daemon);
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    let repo_id = register_repo(&mut h, &client, &daemon, &repo);
    let sentinel = format!("rt-sentinel-{}", uuid::Uuid::new_v4().simple());
    let history_id = recover_sealed_session(&mut h, &client, &daemon, &repo_id, &sentinel);
    assert_sealed_on_disk(&daemon, &history_id, &sentinel);
}

/// Types `/env <name>` into `session_id` and waits, up to [`HANG_GUARD`], for
/// fake-claude's `RT_ENV <name> <report>` answer.
fn wait_env_report(
    h: &mut Harness<'_>,
    client: &LiveClient,
    session_id: &str,
    name: &str,
    report: &str,
) {
    type_line(client, session_id, &format!("/env {name}"));
    let want = format!("RT_ENV {name} {report}");
    let deadline = Instant::now() + HANG_GUARD;
    for attempt in 0.. {
        let request_id = format!("env-{session_id}-{name}-{attempt}");
        let text = scrollback(h, client, session_id, &request_id);
        if text.contains(&want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "hung: waited {HANG_GUARD:?} for {want:?} in the scrollback; it holds {text:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A `DeepSeek` session sees the provider table's routing, the key only as
/// `ANTHROPIC_AUTH_TOKEN` (compared by hash) and no `ANTHROPIC_API_KEY`; it
/// loses its tracer and, recovered as Claude, sees the same routing again.
/// Returns the ended session's id, which names its history entry.
fn recover_deepseek_session(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    repo_id: &str,
    key: &str,
) -> String {
    client.send(spawn_agent_in_place(
        repo_id,
        &json!({ "agent": "claude", "options": { "provider": "deepseek" } }),
        &[],
    ));
    let session = wait_snapshot(h, client, "the deepseek session's snapshot", |s| {
        s.mode == SessionMode::Interactive
    });
    let conversation = session
        .conversation_id
        .clone()
        .expect("a spawned claude session carries its conversation id");
    let cwd = &session
        .members
        .first()
        .expect("an in-place session has a member")
        .worktree_path;
    write_transcript(daemon, cwd, &conversation);
    assert_deepseek_routing(h, client, &session.id, key);

    kill_session_tracer(h, daemon, &session.id);
    wait_tracer_lost(h, daemon, &session.id);
    let results = recover(
        h,
        client,
        "recover-deepseek",
        RecoverItem {
            history_id: session.id.clone(),
            conversation_id: Some(conversation),
            how: RecoverAs::Agent,
        },
    );
    let new_id = recovered_session(&results, &session.id);
    wait_snapshot(
        h,
        client,
        "the recovered deepseek session's snapshot",
        |s| s.id == new_id,
    );
    assert_deepseek_routing(h, client, &new_id, key);
    session.id
}

/// Waits for `session_id`'s banner, then asserts it sees the provider table's
/// routing: `key` only as `ANTHROPIC_AUTH_TOKEN` (compared by hash), no
/// `ANTHROPIC_API_KEY`, and the table's endpoint and session marker.
fn assert_deepseek_routing(h: &mut Harness<'_>, client: &LiveClient, session_id: &str, key: &str) {
    wait_scrollback_contains(h, client, session_id, "[fake-claude] ready");
    let token = format!("sha256={}", sha256_hex(key.as_bytes()));
    wait_env_report(h, client, session_id, "ANTHROPIC_AUTH_TOKEN", &token);
    wait_env_report(h, client, session_id, "ANTHROPIC_API_KEY", "unset");
    wait_env_report(
        h,
        client,
        session_id,
        "ANTHROPIC_BASE_URL",
        DEEPSEEK_BASE_URL,
    );
    wait_env_report(h, client, session_id, "CLAUDE_DEEPSEEK_SESSION", "1");
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn deepseek_routing_reaches_the_child_and_the_key_reaches_no_file(cx: &mut TestAppContext) {
    require_node();
    let key = format!("rt-deepseek-key-{}", uuid::Uuid::new_v4().simple());
    let anthropic_key = format!("rt-anthropic-key-{}", uuid::Uuid::new_v4().simple());
    let daemon = LiveDaemon::start_with_env(
        "deepseek",
        &[
            ("DEEPSEEK_API_KEY", OsString::from(&key)),
            ("ANTHROPIC_API_KEY", OsString::from(&anthropic_key)),
        ],
    );
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    let repo_id = register_repo(&mut h, &client, &daemon, &repo);
    let history_id = recover_deepseek_session(&mut h, &client, &daemon, &repo_id, &key);
    let config = daemon.config_dir();
    assert!(
        history_entry(&daemon, &history_id).is_some(),
        "the ended session's history entry is on disk to search"
    );
    assert_no_file_holds(&config, key.as_bytes());
    assert_no_file_holds(&config, anthropic_key.as_bytes());
}

/// Sets whether the host's new sessions go on under another account, and waits
/// for the daemon's answer to report it.
fn set_continue_across_accounts(h: &mut Harness<'_>, client: &LiveClient, on: bool, id: &str) {
    let id = id.to_owned();
    client.send(ClientMessage::SetAutoSwitchRules {
        hysteresis_pct: None,
        cooldown_secs: None,
        strategy: None,
        rate_window_minutes: None,
        continue_across_accounts: Some(on),
        request_id: Some(id.clone()),
    });
    let mut reported = None;
    h.wait_until("the daemon's answer to the setting", |_| {
        reported = client.find_message(|msg| match msg {
            DaemonMessage::Accounts {
                auto: Some(auto),
                request_id: Some(answered),
                ..
            } if *answered == id => Some(auto.continue_across_accounts),
            _ => None,
        });
        reported.is_some()
    });
    assert_eq!(reported.flatten(), Some(on), "the setting is saved");
}

/// A session started while the host's setting is on sees Claude Code's off
/// switch for its other-account dialog, and one started after it is turned
/// off again does not.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_the_continue_setting_reaches_new_sessions(cx: &mut TestAppContext) {
    const DIALOG_VAR: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";
    require_node();
    // A daemon started from a session with the setting on inherits the
    // variable; it must not reach a session started with the setting off.
    let daemon =
        LiveDaemon::start_with_env("continue-sessions", &[(DIALOG_VAR, OsString::from("1"))]);
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let repo_id = register_repo(&mut h, &client, &daemon, &repo);

    let mut earlier = Vec::new();
    let cases = [(false, "unset"), (true, "1"), (false, "unset")];
    for (case, (on, report)) in cases.into_iter().enumerate() {
        set_continue_across_accounts(&mut h, &client, on, &format!("continue-{case}"));
        client.send(spawn_default_agent_in_place(&repo_id));
        let session = wait_snapshot(&mut h, &client, "the new session's snapshot", |s| {
            s.mode == SessionMode::Interactive && !earlier.contains(&s.id)
        });
        wait_scrollback_contains(&mut h, &client, &session.id, "[fake-claude] ready");
        wait_env_report(&mut h, &client, &session.id, DIALOG_VAR, report);
        earlier.push(session.id);
    }
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_recovers_sessions_whose_tracer_died(cx: &mut TestAppContext) {
    require_node();
    let daemon = LiveDaemon::start("recover");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    let repo_id = register_repo(&mut h, &client, &daemon, &repo);
    recover_claude_session(&mut h, &client, &daemon, &repo_id);
    recover_shell_session(&mut h, &client, &daemon, &repo);
}

/// A Claude session the reboot is about to kill: its id, the name the user
/// gave it and the conversation its transcript holds.
struct LostClaude {
    id: String,
    label: String,
    conversation: String,
}

/// Waits until `session_id`'s tracer logs its child bound to its kill-on-close
/// job, so killing the tracer takes the child with it, failing at once when
/// the log shows the bind cannot happen.
#[cfg(windows)]
fn wait_bound(h: &mut Harness<'_>, daemon: &LiveDaemon, session_id: &str) {
    h.wait_until("the tracer's child bound to its job", |_| {
        let log = tracer_log(daemon, session_id).unwrap_or_default();
        let failure = BIND_FAILURES
            .iter()
            .find_map(|needle| line_with(&log, needle));
        assert!(
            failure.is_none(),
            "the tracer for {session_id} never bound its child to its job: {}",
            failure.unwrap_or_default()
        );
        line_with(&log, BIND_LINE).is_some()
    });
}

/// Spawns an interactive Claude session in place in `repo_id`'s checkout,
/// waits for its tracer to start it, writes a transcript of its conversation
/// and renames it `name`. `others` are the sessions spawned before it.
fn spawn_claude_with_transcript(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    repo_id: &str,
    name: &str,
    others: &[LostClaude],
) -> LostClaude {
    client.send(spawn_default_agent_in_place(repo_id));
    let session = wait_snapshot(h, client, "a new claude session's snapshot", |s| {
        s.mode == SessionMode::Interactive && others.iter().all(|other| other.id != s.id)
    });
    let conversation = session
        .conversation_id
        .clone()
        .expect("a spawned claude session carries its conversation id");
    wait_spawn_line(h, daemon, &session.id);
    #[cfg(windows)]
    wait_bound(h, daemon, &session.id);
    let cwd = &session
        .members
        .first()
        .expect("an in-place session has a member")
        .worktree_path;
    write_transcript(daemon, cwd, &conversation);
    client.send(ClientMessage::RenameSession {
        session_id: session.id.clone(),
        label: Some(name.to_owned()),
    });
    wait_snapshot(h, client, &format!("the session renamed {name:?}"), |s| {
        s.id == session.id && s.user_label.as_deref() == Some(name)
    });
    LostClaude {
        id: session.id,
        label: name.to_owned(),
        conversation,
    }
}

/// Spawns a plain shell in `folder` and waits for its tracer to start it;
/// returns its id.
fn spawn_started_shell(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
    folder: &Path,
) -> String {
    client.send(spawn_shell(folder));
    let shell = wait_snapshot(h, client, "the shell's snapshot", |s| {
        s.mode == SessionMode::PlainShell
    });
    wait_spawn_line(h, daemon, &shell.id);
    #[cfg(windows)]
    wait_bound(h, daemon, &shell.id);
    shell.id
}

/// Asserts the reboot-killed `old` came back as a new session continuing its
/// conversation under the name the user gave it, and that the client's
/// sidebar lists it by that name.
fn assert_resumed(h: &mut Harness<'_>, client: &LiveClient, daemon: &LiveDaemon, old: &LostClaude) {
    let what = format!("a new session resuming conversation {}", old.conversation);
    let resumed = wait_snapshot(h, client, &what, |s| {
        s.mode == SessionMode::Interactive
            && s.id != old.id
            && s.conversation_id.as_deref() == Some(old.conversation.as_str())
    });
    wait_spawn_line(h, daemon, &resumed.id);
    let typed = wait_typed_command(
        h,
        client,
        &resumed.id,
        &format!("--resume {}", old.conversation),
    );
    assert!(
        !typed.contains("--session-id"),
        "the resumed launch takes no fresh --session-id: {typed}"
    );
    let what = format!("a sidebar leaf for {} labelled {:?}", resumed.id, old.label);
    h.wait_until(&what, |h| {
        h.root(|root, _| {
            root.sidebar_containers().iter().any(|container| {
                container
                    .leaves
                    .iter()
                    .any(|leaf| leaf.id == resumed.id && leaf.label == old.label)
            })
        })
    });
    let newest = snapshot(client, |s| s.id == resumed.id).expect("the wait above found it");
    assert_eq!(
        newest.user_label.as_deref(),
        Some(old.label.as_str()),
        "the resumed session keeps the name the user gave the session it resumed"
    );
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_sessions_a_reboot_killed_resume_on_the_next_start(cx: &mut TestAppContext) {
    require_node();
    let mut daemon = LiveDaemon::start("reboot-resume");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let repo_id = register_repo(&mut h, &client, &daemon, &repo);

    let first = spawn_claude_with_transcript(&mut h, &client, &daemon, &repo_id, "resume-a", &[]);
    let second = spawn_claude_with_transcript(
        &mut h,
        &client,
        &daemon,
        &repo_id,
        "resume-b",
        std::slice::from_ref(&first),
    );
    let shell_id = spawn_started_shell(&mut h, &client, &daemon, &repo);
    let lost = [first, second];

    daemon.restart_after_reboot();
    wait_connected(&mut h, &client, &daemon);

    let mut report = None;
    h.wait_until("the start-up resume's report", |_| {
        report = client.find_message(|msg| match msg {
            DaemonMessage::ResumeReport {
                resumed,
                left_in_recover,
            } => Some((*resumed, *left_in_recover)),
            _ => None,
        });
        report.is_some()
    });
    assert_eq!(
        report,
        Some((2, 1)),
        "the report counts both Claude sessions resumed and the shell left in Recover"
    );
    for old in &lost {
        assert_resumed(&mut h, &client, &daemon, old);
    }
    wait_tracer_lost(&mut h, &daemon, &shell_id);
    let respawned = snapshot(&client, |s| {
        s.mode == SessionMode::PlainShell && s.id != shell_id
    });
    assert!(
        respawned.is_none(),
        "the lost shell stays in Recover and no shell is spawned for it: {respawned:?}"
    );
}

/// A session a client has been told of has its sidecar on disk, so a reboot
/// or a daemon crash right after the spawn's snapshot still leaves it to
/// orphan recovery.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_a_spawned_sessions_sidecar_is_on_disk_when_its_snapshot_arrives(cx: &mut TestAppContext) {
    require_node();
    let daemon = LiveDaemon::start("sidecar-first");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    client.send(spawn_shell(&repo));
    let shell = wait_snapshot(&mut h, &client, "the shell's snapshot", |s| {
        s.mode == SessionMode::PlainShell
    });
    let meta = daemon
        .config_dir()
        .join("sessions")
        .join(&shell.id)
        .join("meta.json");
    assert!(
        meta.is_file(),
        "the shell's sidecar is written before its first snapshot is sent: {} is missing",
        meta.display()
    );
}
