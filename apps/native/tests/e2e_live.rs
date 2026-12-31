//! End-to-end specs: the root view on the real network thread, against a
//! real daemon isolated under `.tmp/native-e2e/`, with plain shells and the
//! default agent's fake CLI (`crates/agents/claude/fake`). They need the
//! daemon and tracer built beside the test binary, so they are ignored by
//! default and run by `.\rt.ps1 native-e2e`.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

#[expect(dead_code, reason = "each spec file uses its own share of the helper")]
mod support;

use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui::{TestAppContext, px, size};
use protocol::{
    AccountLoginState, AccountSnapshot, ChatEntry, ClientMessage, DaemonMessage, FEATURE_ACCOUNTS,
    InitLayoutKind, PendingInput, PendingQuestion, SessionMode, SessionSnapshot, SessionStatus,
    SplitDirection, SplitPlace, UserHooksWire,
};
use serde_json::{Value, json};
use support::Harness;
use support::live::{
    HANG_GUARD, LiveClient, LiveDaemon, kill_tree, processes_under, spawn_default_agent_in_place,
    spawn_shell, target_bin_dir,
};
use support::profile_server::{ProfileServer, fake_login_token, fake_login_uuids};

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

/// Waits for a session in the sidebar, has the daemon lay out every session
/// for this client, and returns the pane it lands in.
fn place_first_session(h: &mut Harness<'_>, client: &LiveClient) -> String {
    h.wait_until("a session in the sidebar", |h| {
        h.root(|root, _| {
            root.sidebar_containers()
                .iter()
                .any(|c| !c.leaves.is_empty())
        })
    });
    client.send(ClientMessage::InitLayout {
        kind: InitLayoutKind::AllSessions,
    });
    h.wait_until("a pane for the session", |h| h.first_pane().is_some());
    h.first_pane().expect("a pane was just laid out")
}

/// The newest snapshot the daemon sent of a session `pick` accepts.
fn snapshot(
    client: &LiveClient,
    pick: impl Fn(&SessionSnapshot) -> bool,
) -> Option<SessionSnapshot> {
    snapshot_from(client, 0, pick)
}

/// The newest snapshot of a session `pick` accepts among the messages from
/// index `from` on.
fn snapshot_from(
    client: &LiveClient,
    from: usize,
    pick: impl Fn(&SessionSnapshot) -> bool,
) -> Option<SessionSnapshot> {
    client.find_message_from(from, |msg| match msg {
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

/// Waits until a snapshot of `session_id` received at or after message `from`
/// reports `want`, and returns the newest such snapshot. Looking back from
/// the cue's cursor keeps a transient status observable even when a later
/// snapshot has already superseded it.
fn wait_status(
    h: &mut Harness<'_>,
    client: &LiveClient,
    from: usize,
    session_id: &str,
    want: SessionStatus,
) -> SessionSnapshot {
    let mut found = None;
    h.wait_until(&format!("session {session_id} to report {want:?}"), |_| {
        found = snapshot_from(client, from, |s| s.id == session_id && s.status == want);
        found.is_some()
    });
    found.expect("the wait just found it")
}

/// Waits until fake-claude shows its prompt box in `pane`. A Claude session's
/// PTY child is its shell, which the daemon types the agent into, so a cue
/// typed before then reaches the shell.
fn wait_claude_prompt(h: &mut Harness<'_>, pane: &str) {
    h.wait_for_row(pane, "fake-claude's prompt box", |row| {
        row.trim_start().starts_with('\u{276f}')
    });
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_connects_and_reports_connected(cx: &mut TestAppContext) {
    let daemon = LiveDaemon::start("connects");
    let (mut h, client) = Harness::open_live(cx, &daemon);

    wait_connected(&mut h, &client, &daemon);

    let labels = client.footer_labels();
    let last = labels.last().expect("the view was sent a state");
    assert_eq!(last, "0 sessions", "footer labels: {labels:?}");
}

/// Waits until `pick` answers a message the daemon sent this client, newest
/// first, and returns the answer.
fn wait_message<R>(
    h: &mut Harness<'_>,
    client: &LiveClient,
    what: &str,
    mut pick: impl FnMut(&DaemonMessage) -> Option<R>,
) -> R {
    let mut found = None;
    h.wait_until(what, |_| {
        found = client.find_message(&mut pick);
        found.is_some()
    });
    found.expect("the wait just found it")
}

/// Whether the live login specs run on this host: they need the Windows
/// credential file the fake CLI's login writes (a macOS daemon captures a
/// login from the Keychain), so elsewhere a spec says it skipped and returns
/// before it starts a daemon.
#[expect(
    clippy::print_stderr,
    reason = "a skipped spec says so in the run's output"
)]
fn login_specs_run_here() -> bool {
    if cfg!(windows) {
        return true;
    }
    eprintln!("skipped: the live login specs need Windows");
    false
}

/// Waits until an `AccountsUpdated` or `Accounts` message lists `email` as
/// account 1, and returns that message's accounts.
fn wait_captured(h: &mut Harness<'_>, client: &LiveClient, email: &str) -> Vec<AccountSnapshot> {
    wait_message(
        h,
        client,
        &format!("an accounts list holding {email} as account 1"),
        |msg| match msg {
            DaemonMessage::AccountsUpdated { accounts, .. }
            | DaemonMessage::Accounts { accounts, .. }
                if accounts
                    .iter()
                    .any(|account| account.email == email && account.number == 1) =>
            {
                Some(accounts.clone())
            }
            _ => None,
        },
    )
}

/// Waits for the daemon's `Welcome` and fails at once when it offers no
/// accounts feature, which an account login needs.
fn require_accounts_feature(h: &mut Harness<'_>, client: &LiveClient) {
    let features = wait_message(h, client, "the daemon's welcome", |msg| match msg {
        DaemonMessage::Welcome { features, .. } => Some(features.clone()),
        _ => None,
    });
    assert!(
        features.iter().any(|feature| feature == FEATURE_ACCOUNTS),
        "the isolated daemon offers no accounts feature; the live login specs need 64-bit Windows"
    );
}

/// The answer to request `id`: the `AccountLogin` or `Error` echoing it.
fn login_answer(h: &mut Harness<'_>, client: &LiveClient, id: &str) -> DaemonMessage {
    wait_message(h, client, &format!("the answer to {id}"), |msg| match msg {
        DaemonMessage::AccountLogin {
            request_id: Some(echoed),
            ..
        }
        | DaemonMessage::Error {
            request_id: Some(echoed),
            ..
        } if echoed == id => Some(msg.clone()),
        _ => None,
    })
}

/// Starts an account login as request `l1` and returns its session id once
/// the daemon says it started.
fn start_login(h: &mut Harness<'_>, client: &LiveClient) -> String {
    client.send(ClientMessage::StartAccountLogin {
        account: None,
        request_id: Some("l1".to_owned()),
    });
    let answer = login_answer(h, client, "l1");
    let session = match &answer {
        DaemonMessage::AccountLogin {
            state: AccountLoginState::Started,
            session_id: Some(session),
            ..
        } => Some(session.clone()),
        _ => None,
    };
    assert!(session.is_some(), "the login did not start: {answer:?}");
    session.expect("checked just above")
}

/// The first `AccountLogin` that ends the login (any state but `Started`):
/// its state and message.
fn wait_login_end(h: &mut Harness<'_>, client: &LiveClient) -> (AccountLoginState, Option<String>) {
    wait_message(h, client, "the login to end", |msg| match msg {
        DaemonMessage::AccountLogin { state, message, .. }
            if *state != AccountLoginState::Started =>
        {
            Some((*state, message.clone()))
        }
        _ => None,
    })
}

/// The accounts the daemon lists, asked as request `id`.
fn list_accounts(h: &mut Harness<'_>, client: &LiveClient, id: &str) -> Vec<AccountSnapshot> {
    client.send(ClientMessage::ListAccounts {
        request_id: Some(id.to_owned()),
    });
    wait_message(
        h,
        client,
        &format!("the accounts answer to {id}"),
        |msg| match msg {
            DaemonMessage::Accounts {
                accounts,
                request_id: Some(echoed),
                ..
            } if echoed == id => Some(accounts.clone()),
            _ => None,
        },
    )
}

/// Every folder named `name` under `root`, and under
/// `<local_app_data>/leftos/rustling-tulip` (the ordinary profile's data),
/// for a failure that says where a login's folder went.
fn folders_named(name: &str, root: &Path, local_app_data: Option<OsString>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    if let Some(local) = local_app_data {
        pending.push(PathBuf::from(local).join("leftos").join("rustling-tulip"));
    }
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for path in entries.filter_map(|entry| Some(entry.ok()?.path())) {
            if path.is_dir() {
                if path.file_name().is_some_and(|file| file == name) {
                    found.push(path.clone());
                }
                pending.push(path);
            }
        }
    }
    found
}

/// The values the fake CLI's `loginFiles` and `uuidOf` give for its default
/// email, worked from the SHA-256 of `login@example.com`
/// (`9f514e36d9d6164173b6156375a68021` `41c49447e2142b1c4b8ca7409a1a9cf9`).
/// Here, not in `support`, so it runs once rather than in every binary.
#[test]
fn the_fake_login_identity_matches_the_fake_cli() {
    let (account, organization) = fake_login_uuids("login@example.com");
    assert_eq!(account, "9f514e36-d9d6-1641-73b6-156375a68021");
    assert_eq!(organization, "41c49447-e214-2b1c-4b8c-a7409a1a9cf9");
    assert_eq!(
        fake_login_token("login@example.com"),
        "fake-access-9f514e36d9d6"
    );
}

/// A client that connects and sends nothing holds the profile server only
/// until its read timeout: a later request is still answered, and dropping
/// the server returns.
#[test]
fn the_profile_server_answers_after_a_stalled_connection() {
    let server = ProfileServer::start(&["login@example.com"]);
    let origin = server.origin();
    let addr = origin.trim_start_matches("http://");
    let stalled = TcpStream::connect(addr).expect("the stalling client connects");
    let mut asking = TcpStream::connect(addr).expect("the asking client connects");
    asking
        .set_read_timeout(Some(HANG_GUARD))
        .expect("a read timeout can be set");
    write!(
        asking,
        "GET /api/oauth/profile HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\r\n",
        fake_login_token("login@example.com")
    )
    .expect("the request is sent");
    let mut answer = String::new();
    asking
        .read_to_string(&mut answer)
        .expect("the answer arrives before the hang guard");

    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
    let (account, _) = fake_login_uuids("login@example.com");
    assert!(answer.contains(&account), "{answer}");
    drop(stalled);
    drop(server);
}

/// The folder the daemon logs in from, for every login of `daemon`.
fn login_root(daemon: &LiveDaemon) -> PathBuf {
    daemon.config_dir().join("account-login")
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn an_account_login_adds_the_account_it_captured(cx: &mut TestAppContext) {
    if !login_specs_run_here() {
        return;
    }
    let server = ProfileServer::start(&["login@example.com"]);
    let daemon = LiveDaemon::start_with_env(
        "login-ok",
        &[
            (
                "RUSTLING_TULIP_ACCOUNTS_BASE_URL",
                OsString::from(server.origin()),
            ),
            ("FAKE_CLAUDE_LOGIN", OsString::from("ok")),
        ],
    );
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    require_accounts_feature(&mut h, &client);

    let session = start_login(&mut h, &client);
    let (state, message) = wait_login_end(&mut h, &client);

    assert_eq!(
        state,
        AccountLoginState::Succeeded,
        "the login ended: {message:?}"
    );
    let accounts = wait_captured(&mut h, &client, "login@example.com");
    assert_eq!(accounts.len(), 1, "{accounts:?}");
    assert_eq!(accounts[0].email, "login@example.com");
    assert_eq!(accounts[0].number, 1);
    let scratch = login_root(&daemon).join(&session);
    assert!(
        !scratch.exists(),
        "the login's scratch folder {} is left",
        scratch.display()
    );
    let requests = server.requests();
    assert!(
        requests.iter().any(|request| {
            let mut lines = request.lines();
            lines
                .next()
                .is_some_and(|line| line.starts_with("GET /api/oauth/profile "))
                && lines.next().is_some_and(|auth| auth.starts_with("Bearer "))
        }),
        "the profile server saw no bearer GET of the profile: {requests:?}"
    );
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn a_failed_account_login_says_why(cx: &mut TestAppContext) {
    if !login_specs_run_here() {
        return;
    }
    let daemon = LiveDaemon::start_with_env(
        "login-fail",
        &[("FAKE_CLAUDE_LOGIN", OsString::from("fail"))],
    );
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    require_accounts_feature(&mut h, &client);

    let session = start_login(&mut h, &client);
    let (state, message) = wait_login_end(&mut h, &client);

    assert_eq!(state, AccountLoginState::Failed, "{message:?}");
    let message = message.expect("a failed login says why");
    assert!(
        message.starts_with("the login exited with code 1"),
        "{message:?}"
    );
    assert!(message.contains("Login failed. (fake)"), "{message:?}");
    let accounts = list_accounts(&mut h, &client, "a1");
    assert!(accounts.is_empty(), "{accounts:?}");
    let scratch = login_root(&daemon).join(&session);
    assert!(
        !scratch.exists(),
        "the login's scratch folder {} is left",
        scratch.display()
    );
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn a_cancelled_account_login_leaves_no_scratch_folder(cx: &mut TestAppContext) {
    if !login_specs_run_here() {
        return;
    }
    let daemon = LiveDaemon::start_with_env(
        "login-cancel",
        &[("FAKE_CLAUDE_LOGIN", OsString::from("hang"))],
    );
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    require_accounts_feature(&mut h, &client);

    let session = start_login(&mut h, &client);
    let root = login_root(&daemon);
    let scratch = root.join(&session);
    // The daemon makes the folder before it says the login started; a folder
    // elsewhere fails with where it went and what the daemon logged.
    assert!(
        scratch.is_dir(),
        "no login scratch folder at {}; folders named for the login: {:?}; the daemon logged:\n{}",
        scratch.display(),
        folders_named(&session, daemon.dir(), std::env::var_os("LOCALAPPDATA")),
        daemon
            .daemon_log()
            .lines()
            .filter(|line| line.contains("login"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    // Cancel with the fake's own process up, which holds the folder as its
    // cwd until the session's tracer ends it.
    wait_scrollback(&mut h, &client, &session, "Opening the browser to sign in");
    client.send(ClientMessage::CancelAccountLogin {
        request_id: Some("c1".to_owned()),
    });
    let answer = login_answer(&mut h, &client, "c1");

    assert!(
        matches!(
            answer,
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Cancelled,
                ..
            }
        ),
        "{answer:?}"
    );
    assert!(
        !scratch.exists(),
        "the login's scratch folder {} is left",
        scratch.display()
    );
    let listed = std::fs::read_dir(&root).and_then(|entries| {
        entries
            .map(|entry| Ok(entry?.path()))
            .collect::<std::io::Result<Vec<PathBuf>>>()
    });
    let left = match listed {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        listed => listed
            .map_err(|err| format!("{}: {err}", root.display()))
            .expect("the login folder can be listed"),
    };
    assert!(left.is_empty(), "the login folder holds {left:?}");
    let accounts = list_accounts(&mut h, &client, "a1");
    assert!(accounts.is_empty(), "{accounts:?}");
}

/// Runs one `rustling-tulipd` verb against `daemon`, under its isolation
/// variables, and returns what it printed.
fn drive(daemon: &LiveDaemon, args: &[&str]) -> String {
    let binary = target_bin_dir().join(format!("rustling-tulipd{}", std::env::consts::EXE_SUFFIX));
    let output = Command::new(binary)
        .args(args)
        .envs(daemon.envs().iter().map(|(key, value)| (*key, value)))
        .output()
        .expect("run rustling-tulipd");
    assert!(
        output.status.success(),
        "rustling-tulipd {args:?}: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the verbs print UTF-8")
}

#[test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn cli_drives_a_shell() {
    let daemon = LiveDaemon::start("cli-drive");
    let guard = HANG_GUARD.as_secs().to_string();
    let scratch = daemon.dir().to_string_lossy().into_owned();

    let spawned = drive(&daemon, &["spawn", "--cwd", &scratch]);
    let id = spawned.trim();
    drive(
        &daemon,
        &["wait", id, "--text", "(?m)>$", "--timeout", &guard],
    );
    drive(&daemon, &["send", id, "--", "echo rt761-marker"]);
    drive(
        &daemon,
        &[
            "wait",
            id,
            "--text",
            "(?m)^rt761-marker$",
            "--timeout",
            &guard,
        ],
    );

    let screen = drive(&daemon, &["read", id]);
    assert!(
        screen.lines().any(|row| row.trim() == "rt761-marker"),
        "{screen}"
    );

    drive(&daemon, &["kill", id]);
    let listed = drive(&daemon, &["sessions"]);
    assert!(listed.starts_with(&format!("{id}\tstopped\t")), "{listed}");
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_plain_shell_appears_in_pane_and_echoes_input(cx: &mut TestAppContext) {
    let daemon = LiveDaemon::start("shell");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    client.send(spawn_shell(daemon.dir()));
    let pane = place_first_session(&mut h, &client);
    h.wait_for_row(&pane, "the shell's prompt", |row| {
        row.trim_end().ends_with('>')
    });
    h.type_into(&pane, "echo rt-e2e-marker\n");

    h.wait_for_row(&pane, "the echoed marker on a line of its own", |row| {
        row.trim() == "rt-e2e-marker"
    });
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_fake_claude_streams_ready_banner(cx: &mut TestAppContext) {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");
    let daemon = LiveDaemon::start("fake-claude");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut repo_id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        repo_id = daemon.repo_id(&repo);
        repo_id.is_some()
    });
    client.send(spawn_default_agent_in_place(
        &repo_id.expect("the repo was registered"),
    ));
    let pane = place_first_session(&mut h, &client);

    h.wait_for_row(&pane, "fake-claude's ready banner", |row| {
        row.contains("[fake-claude] ready")
    });
}

/// The hook chain end to end: `fake-claude` runs the hook commands the daemon
/// injected through `--settings`, and the session's snapshots follow
/// `Working` → `AwaitingInput` with the question → `Idle`.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_hook_status_reports_working_asking_and_idle(cx: &mut TestAppContext) {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");
    let daemon = LiveDaemon::start("hook-status");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut repo_id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        repo_id = daemon.repo_id(&repo);
        repo_id.is_some()
    });
    client.send(spawn_default_agent_in_place(
        &repo_id.expect("the repo was registered"),
    ));
    let pane = place_first_session(&mut h, &client);

    let session = wait_snapshot(&mut h, &client, "the claude session", |_| true);
    let id = session.id.clone();
    // The daemon writes the injected settings before it spawns the CLI, so a
    // spawn that lost them is named here instead of timing out cue by cue.
    let settings_path = daemon
        .config_dir()
        .join("sessions")
        .join(&id)
        .join("hook-settings.json");
    let text = std::fs::read_to_string(&settings_path)
        .map_err(|err| format!("reading {}: {err}", settings_path.display()))
        .expect("the hook settings file");
    let settings: Value = serde_json::from_str(&text).expect("the hook settings parse");
    let hook = &settings["hooks"]["PreToolUse"][0]["hooks"][0];
    let command = hook["command"].as_str().expect("the hook names a command");
    assert!(
        std::path::Path::new(command).extension().is_none_or(|ext| {
            ext.eq_ignore_ascii_case(std::env::consts::EXE_SUFFIX.trim_start_matches('.'))
        }),
        "the hook command is not the cached tracer: {command}"
    );
    assert_eq!(
        hook["args"],
        json!([
            "hook",
            "--session",
            id,
            "--config-dir",
            daemon.config_dir().to_string_lossy(),
        ]),
        "the hook args do not name this session and config dir"
    );

    // The spawn paints the idle box, which matches the seeded Idle.
    wait_claude_prompt(&mut h, &pane);
    let settled = wait_status(&mut h, &client, 0, &id, SessionStatus::Idle);
    assert_eq!(settled.pending_input, None, "nothing is pending at spawn");

    let from = client.message_count();
    h.type_into(&pane, "/rt-hook prompt\n");
    let working = wait_status(&mut h, &client, from, &id, SessionStatus::Working);
    assert_eq!(
        working.pending_input, None,
        "submitting a prompt leaves nothing pending"
    );

    let from = client.message_count();
    h.type_into(&pane, "/rt-hook ask\n");
    let asking = wait_status(&mut h, &client, from, &id, SessionStatus::AwaitingInput);
    assert_eq!(
        asking.pending_input,
        Some(PendingInput::Question {
            questions: vec![PendingQuestion {
                question: "Do you prefer tea or coffee?".to_owned(),
                header: "Drink".to_owned(),
                options: vec!["Tea".to_owned(), "Coffee".to_owned()],
                option_descriptions: vec![String::new(), String::new()],
                multi_select: false,
                preview: false,
            }],
        }),
        "the question the hook reported"
    );

    // The fake runs the Stop hook on its own timer and then paints its idle
    // box. The Stop leaves the question waiting, since the question's own tool
    // has not finished, so the Idle at or after this cursor is the screen
    // seeing the dialog go, however late the AwaitingInput wait returned.
    let stopped = wait_status(&mut h, &client, from, &id, SessionStatus::Idle);
    assert_eq!(
        stopped.pending_input, None,
        "the screen's own end clears the pending input"
    );
}

/// An Esc mid-turn fires no hook: the interrupt row on the screen alone ends
/// the turn, so the session drops from Working to Idle.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_esc_mid_turn_drops_working_to_idle_from_the_screen(cx: &mut TestAppContext) {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");
    let daemon = LiveDaemon::start("esc-interrupt");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut repo_id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        repo_id = daemon.repo_id(&repo);
        repo_id.is_some()
    });
    client.send(spawn_default_agent_in_place(
        &repo_id.expect("the repo was registered"),
    ));
    let pane = place_first_session(&mut h, &client);

    let session = wait_snapshot(&mut h, &client, "the claude session", |_| true);
    let id = session.id.clone();
    wait_claude_prompt(&mut h, &pane);
    let settled = wait_status(&mut h, &client, 0, &id, SessionStatus::Idle);
    assert_eq!(settled.pending_input, None, "nothing is pending at spawn");

    let from = client.message_count();
    h.type_into(&pane, "/rt-hook prompt\n");
    wait_status(&mut h, &client, from, &id, SessionStatus::Working);
    h.wait_for_row(&pane, "the turn's spinner", |row| row.contains("Cooking…"));
    let from = client.message_count();
    h.keys("escape");
    h.wait_for_row(&pane, "the interrupt row", |row| {
        row.contains("Interrupted ·")
    });
    let idle = wait_status(&mut h, &client, from, &id, SessionStatus::Idle);
    assert_eq!(
        idle.pending_input, None,
        "an interrupt leaves nothing pending"
    );
}

/// A turn that ends with a background shell still running: the session is
/// `Idle` with the background flag set, and the next prompt clears it.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_hook_status_reports_background_beside_idle(cx: &mut TestAppContext) {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");
    let daemon = LiveDaemon::start("hook-background");
    let repo = daemon.git_fixture();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut repo_id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        repo_id = daemon.repo_id(&repo);
        repo_id.is_some()
    });
    client.send(spawn_default_agent_in_place(
        &repo_id.expect("the repo was registered"),
    ));
    let pane = place_first_session(&mut h, &client);

    let session = wait_snapshot(&mut h, &client, "the claude session", |_| true);
    let id = session.id.clone();

    // The ready banner is briefly classified `Working`; cue only once the
    // spawn has settled.
    wait_claude_prompt(&mut h, &pane);
    let settled = wait_status(&mut h, &client, 0, &id, SessionStatus::Idle);
    assert!(
        !settled.background,
        "nothing runs in the background at spawn"
    );

    let from = client.message_count();
    h.type_into(&pane, "/rt-hook bg\n");
    let mut found = None;
    h.wait_until(
        &format!("session {id} to report Idle with background work"),
        |_| {
            found = snapshot_from(&client, from, |s| {
                s.id == id && s.status == SessionStatus::Idle && s.background
            });
            found.is_some()
        },
    );
    let background = found.expect("a background snapshot was found");
    assert_eq!(background.status, SessionStatus::Idle);

    let from = client.message_count();
    h.type_into(&pane, "/rt-hook prompt\n");
    let working = wait_status(&mut h, &client, from, &id, SessionStatus::Working);
    assert!(!working.background, "a new turn clears the background flag");
}

/// The processes still running from under `dir`: none once they are gone,
/// else the ones left at [`HANG_GUARD`].
fn survivors_under(dir: &Path) -> Vec<(u32, PathBuf)> {
    let deadline = Instant::now() + HANG_GUARD;
    loop {
        let survivors = processes_under(dir);
        if survivors.is_empty() || Instant::now() >= deadline {
            return survivors;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_kill_leaves_no_tracer_behind(cx: &mut TestAppContext) {
    let mut daemon = LiveDaemon::start("kill-tracers");
    let binaries = daemon.binaries_dir();
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    client.send(spawn_shell(daemon.dir()));
    h.wait_until("the shell in the sidebar and its tracer running", |h| {
        let listed = h.root(|root, _| {
            root.sidebar_containers()
                .iter()
                .any(|c| !c.leaves.is_empty())
        });
        listed && !processes_under(&binaries).is_empty()
    });

    daemon.kill();
    drop(daemon);

    let survivors = survivors_under(&binaries);
    // Every survivor runs from this spec's own binaries dir, so it is ours.
    for (pid, _) in &survivors {
        kill_tree(*pid);
    }
    assert!(
        survivors.is_empty(),
        "hung: processes from {} still ran {HANG_GUARD:?} after the daemon's drop: {survivors:#?}",
        binaries.display()
    );
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_daemon_death_shows_reconnecting(cx: &mut TestAppContext) {
    let mut daemon = LiveDaemon::start("death");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let before = client.footer_labels().len();

    daemon.kill();

    h.wait_until(
        "the footer to show the drop, then a reconnect attempt",
        |_| {
            let labels = client.footer_labels();
            let after = &labels[before..];
            after
                .iter()
                .position(|label| label == "disconnected")
                .is_some_and(|dropped| after[dropped..].iter().any(|label| label == "connecting…"))
        },
    );
    let (port, overlay) = client.latest().expect("the view was sent a state");
    assert_eq!(
        overlay, None,
        "no startup overlay once the client has connected"
    );
    assert_eq!(port, None, "no port while the daemon is gone");
}

/// Waits until the chat rows of `session_id` satisfy `done`; on a timeout
/// the failure shows the rows, what the composer holds and says, and the
/// chat messages `client` received.
fn wait_chat(
    h: &mut Harness<'_>,
    client: &LiveClient,
    session_id: &str,
    what: &str,
    done: impl Fn(&[ChatEntry]) -> bool,
) {
    let deadline = Instant::now() + HANG_GUARD;
    loop {
        h.cx.run_until_parked_with_frame();
        let rows = h.root(|root, _| root.chat_rows(session_id));
        if done(&rows) {
            return;
        }
        if Instant::now() >= deadline {
            let composer = h.root(|root, cx| {
                (
                    root.chat_composer_text(session_id, cx),
                    root.chat_composer_note(session_id),
                    root.chat_composer_error(session_id),
                )
            });
            let newest = client.find_message(|msg| match msg {
                DaemonMessage::Chat { .. } | DaemonMessage::ChatAppend { .. } => {
                    Some(format!("{msg:?}"))
                }
                _ => None,
            });
            assert!(
                Instant::now() < deadline,
                "hung: {what} still not seen after {HANG_GUARD:?}; composer (text, note, error) {composer:?}; rows {rows:#?}; newest chat message {newest:?}"
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Registers the daemon's fixture repo and has the daemon spawn the default
/// agent (the fake claude) in it.
fn request_fake_claude(h: &mut Harness<'_>, client: &LiveClient, daemon: &LiveDaemon) {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");
    let repo = daemon.git_fixture();
    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut repo_id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        repo_id = daemon.repo_id(&repo);
        repo_id.is_some()
    });
    client.send(spawn_default_agent_in_place(
        &repo_id.expect("the repo was registered"),
    ));
}

/// Spawns the fake claude and waits for its prompt box and `Idle`. Returns the
/// pane the session landed in and the session's id.
fn spawn_fake_claude(
    h: &mut Harness<'_>,
    client: &LiveClient,
    daemon: &LiveDaemon,
) -> (String, String) {
    request_fake_claude(h, client, daemon);
    let pane = place_first_session(h, client);
    let id = wait_snapshot(h, client, "the claude session", |_| true).id;
    wait_claude_prompt(h, &pane);
    wait_status(h, client, 0, &id, SessionStatus::Idle);
    (pane, id)
}

/// The subagent the fake CLI's first `rt-subagent` cue writes, and its
/// sidebar leaf.
const CUE_SUBAGENT: &str = "a1c0ffee00000001";
const CUE_SUBAGENT_LEAF: &str = "leaf-a1c0ffee00000001";
/// The subagent the cue launches once the first one's end woke the host
/// with a task notification; it stays running.
const SECOND_SUBAGENT: &str = "a1c0ffee00000101";

/// Subagent `id`'s leaf's status, and whether it nests under session
/// `host`: tagged `SA`, naming `host`, in the container of `host`'s leaf and
/// after it. `None` while the sidebar lists no such leaf.
fn subagent_leaf(h: &mut Harness<'_>, id: &str, host: &str) -> Option<(SessionStatus, bool)> {
    h.root(|root, _| {
        root.sidebar_containers().iter().find_map(|container| {
            let at = container.leaves.iter().position(|leaf| leaf.id == id)?;
            let leaf = container.leaves.get(at)?;
            let host_at = container.leaves.iter().position(|leaf| leaf.id == host);
            let nested = leaf.runtime.as_deref() == Some("SA")
                && leaf.host_session.as_deref() == Some(host)
                && host_at.is_some_and(|host_at| host_at < at);
            Some((leaf.status, nested))
        })
    })
}

/// Waits until subagent `id`'s leaf reports `want`, then asserts it sits
/// under session `host`.
fn wait_subagent_leaf(h: &mut Harness<'_>, id: &str, host: &str, want: SessionStatus) {
    h.wait_until(&format!("subagent {id}'s leaf to report {want:?}"), |h| {
        subagent_leaf(h, id, host).is_some_and(|(status, _)| status == want)
    });
    let nested = subagent_leaf(h, id, host).is_some_and(|(_, nested)| nested);
    assert!(nested, "subagent {id}'s leaf nests under its host session");
}

/// The transcript lines pane `pane` draws for the subagent it follows.
fn subagent_lines(h: &mut Harness<'_>, pane: &str) -> Vec<String> {
    h.root(|root, _| root.subagent_view_lines(pane))
}

/// Waits until pane `pane`'s transcript holds a line containing `want`.
fn wait_subagent_line(h: &mut Harness<'_>, pane: &str, want: &str) {
    h.wait_until(&format!("the followed transcript to show {want}"), |h| {
        subagent_lines(h, pane)
            .iter()
            .any(|line| line.contains(want))
    });
}

/// Clicks the subagent's leaf and waits for a pane following it to show
/// the first batch's tool output; returns the pane.
fn follow_subagent(h: &mut Harness<'_>) -> String {
    h.wait_until("the subagent's leaf laid out in the sidebar", |h| {
        h.in_model(CUE_SUBAGENT_LEAF) && h.bounds(CUE_SUBAGENT_LEAF).size.height > px(0.0)
    });
    h.click_on(CUE_SUBAGENT_LEAF);
    let mut pane = None;
    h.wait_until("a pane following the subagent with rt-sub-1", |h| {
        pane = h.root(|root, _| {
            root.active_pane_ids().into_iter().find(|id| {
                root.subagent_view_lines(id)
                    .iter()
                    .any(|line| line.contains("rt-sub-1"))
            })
        });
        pane.is_some()
    });
    pane.expect("the wait just found the pane")
}

/// Lets the fake CLI's first subagent cue take its next step: it waits for
/// release file `k` in its Claude home.
fn release_subagent(daemon: &LiveDaemon, k: u8) {
    let home = daemon.agent_home(&agent_registry::default_agent());
    std::fs::write(home.join(format!("rt-subagent-1-release-{k}")), "")
        .expect("write the subagent's release file");
}

/// Brings session `session_id`'s pane `pane` back on screen by clicking
/// its leaf, then types `text` into it.
fn type_into_session(h: &mut Harness<'_>, session_id: &str, pane: &str, text: &str) {
    h.click_on(&format!("leaf-{session_id}"));
    h.wait_until("the session's pane back on screen", |h| {
        h.root(|root, _| root.active_pane_ids().iter().any(|id| id == pane))
    });
    h.type_into(pane, text);
}

/// Asserts pane `pane` still follows the subagent: its header is drawn and
/// its transcript keeps every step.
fn assert_follow_kept(h: &mut Harness<'_>, pane: &str) {
    let header = h.root(|root, _| root.subagent_view_header(pane));
    assert!(header.is_some(), "the follow pane keeps its header");
    let lines = subagent_lines(h, pane);
    for want in ["rt-sub-1", "rt-sub-2", "rt-sub-done"] {
        assert!(
            lines.iter().any(|line| line.contains(want)),
            "the follow pane keeps {want}: {lines:#?}"
        );
    }
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_subagent_row_streams_finishes_and_leaves_after_a_typed_prompt(cx: &mut TestAppContext) {
    let daemon = LiveDaemon::start("subagent");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let (session_pane, session_id) = spawn_fake_claude(&mut h, &client, &daemon);

    h.type_into(&session_pane, "rt-subagent go\n");
    wait_subagent_leaf(&mut h, CUE_SUBAGENT, &session_id, SessionStatus::Working);
    let pane = follow_subagent(&mut h);

    release_subagent(&daemon, 1);
    wait_subagent_line(&mut h, &pane, "rt-sub-2");

    release_subagent(&daemon, 2);
    wait_subagent_leaf(&mut h, CUE_SUBAGENT, &session_id, SessionStatus::Idle);
    h.wait_until("the follow pane's header to read finished", |h| {
        h.root(|root, _| root.subagent_view_header(&pane))
            .is_some_and(|(_, _, state)| state.starts_with("finished"))
    });
    wait_subagent_line(&mut h, &pane, "rt-sub-done");

    // The finish wakes the host with a task notification and a second
    // subagent; seeing that one listed proves a list pass read past the
    // notification, which must leave the finished one listed.
    release_subagent(&daemon, 3);
    wait_subagent_leaf(&mut h, SECOND_SUBAGENT, &session_id, SessionStatus::Working);
    assert!(
        subagent_leaf(&mut h, CUE_SUBAGENT, &session_id).is_some(),
        "the finished subagent stays listed after a task notification"
    );

    type_into_session(&mut h, &session_id, &session_pane, "next prompt\n");
    h.wait_until("the finished subagent's leaf to leave the sidebar", |h| {
        subagent_leaf(h, CUE_SUBAGENT, &session_id).is_none()
    });
    assert!(
        subagent_leaf(&mut h, SECOND_SUBAGENT, &session_id).is_some(),
        "the running subagent stays listed after the typed prompt"
    );
    assert_follow_kept(&mut h, &pane);
}

/// Waits until the session's persisted scrollback holds `want`, asking the
/// daemon for it again until it does.
fn wait_scrollback(h: &mut Harness<'_>, client: &LiveClient, session_id: &str, want: &str) {
    let deadline = Instant::now() + HANG_GUARD;
    for attempt in 0.. {
        let request_id = format!("scrollback-{attempt}");
        client.send(ClientMessage::LoadScrollback {
            session_id: session_id.to_owned(),
            request_id: Some(request_id.clone()),
        });
        let mut data = None;
        h.wait_until("the scrollback reply", |_| {
            data = client.take_message(|msg| match msg {
                DaemonMessage::Scrollback {
                    request_id: Some(id),
                    data_b64,
                    ..
                } if *id == request_id => Some(data_b64.clone()),
                _ => None,
            });
            data.is_some()
        });
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.expect("the wait just found it"))
            .expect("scrollback is base64");
        let text = String::from_utf8_lossy(&bytes);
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

/// No pane ever shows this session, so no terminal answers `ConPTY`'s startup
/// query. fake-claude echoes a slash line whole, so a stray reply that reaches
/// it would change the echoed line.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn an_unattended_agent_session_starts_and_takes_one_line(cx: &mut TestAppContext) {
    let daemon = LiveDaemon::start("unattended");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);

    request_fake_claude(&mut h, &client, &daemon);
    let id = wait_snapshot(&mut h, &client, "the claude session", |_| true).id;
    wait_scrollback(&mut h, &client, &id, "[fake-claude] ready");

    client.send(ClientMessage::SendInput {
        session_id: id.clone(),
        data_b64: base64::engine::general_purpose::STANDARD.encode("/rt-one-line\r"),
        automatic: false,
    });
    wait_scrollback(&mut h, &client, &id, "[fake-claude] echo: /rt-one-line");
    assert_eq!(h.first_pane(), None, "this spec's session has no pane");
}

/// Splits `pane` with a second pane on session `session_id` to its right
/// and returns the new pane once it shows the fake's prompt box.
fn split_beside(h: &mut Harness<'_>, client: &LiveClient, pane: &str, session_id: &str) -> String {
    let tab = h
        .root(|root, _| root.active_tab_id().map(str::to_owned))
        .expect("a tab holds the session's pane");
    client.send(ClientMessage::SplitPane {
        tab_id: tab,
        pane_id: pane.to_owned(),
        direction: SplitDirection::Horizontal,
        place: SplitPlace::Second,
        touch: false,
        new_session_id: Some(session_id.to_owned()),
        host: None,
        request_id: None,
        follow: None,
    });
    h.wait_until("a second pane beside the first", |h| {
        h.root(|root, _| root.active_pane_ids().len() == 2)
    });
    let second = h
        .root(|root, _| root.active_pane_ids())
        .into_iter()
        .find(|p| p != pane)
        .expect("the split made a second pane");
    wait_claude_prompt(h, &second);
    second
}

/// Spawns a plain shell, runs the agent in it by hand with the line
/// `launch` gives for the shell's folder and the fake CLI's full path, and
/// waits until the session's
/// snapshot reports an interactive agent session and, after one message to
/// the agent, its conversation id: no rustling-tulip hook runs in it, so the
/// screen and the agent's transcript are all the daemon has.
fn agent_typed_by_hand_gets_chat(
    cx: &mut TestAppContext,
    tag: &str,
    launch: impl FnOnce(&Path, &str) -> String,
) {
    let daemon = LiveDaemon::start(tag);
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");

    client.send(spawn_shell(daemon.dir()));
    let pane = place_first_session(&mut h, &client);
    let shell = wait_snapshot(&mut h, &client, "the plain shell", |_| true);
    assert_eq!(shell.mode, SessionMode::PlainShell);
    assert_eq!(shell.agent, None, "a plain shell names no agent");
    h.wait_for_row(&pane, "the shell's prompt", |row| {
        row.trim_end().ends_with('>')
    });

    let line = launch(daemon.dir(), &fake_agent_path(&daemon));
    h.type_into(&pane, &format!("{line}\n"));
    wait_claude_prompt(&mut h, &pane);
    let promoted = wait_snapshot(
        &mut h,
        &client,
        "the shell reported as an interactive agent session",
        |s| s.id == shell.id && s.mode == SessionMode::Interactive && s.agent.is_some(),
    );
    assert_eq!(promoted.agent, Some(agent_registry::default_agent()));

    h.type_into(&pane, "hello from rt-758\r");
    let found = wait_snapshot(&mut h, &client, "the session's conversation id", |s| {
        s.id == shell.id && s.conversation_id.is_some()
    });
    assert_eq!(found.mode, SessionMode::Interactive);
}

/// The full path of the default agent's fake CLI, as the harness gives it to
/// `daemon` in the agent's program override. The `PATH` stub under the
/// agent's name only prints a marker, so a spec starts the fake by its path.
fn fake_agent_path(daemon: &LiveDaemon) -> String {
    let plugin = agent_registry::plugin(&agent_registry::default_agent())
        .expect("the default agent is registered");
    let var = plugin.program_env_var();
    daemon
        .envs()
        .iter()
        .rev()
        .find(|(key, _)| *key == var)
        .map(|(_, value)| value.to_string_lossy().into_owned())
        .expect("the harness overrides the agent's program")
}

/// `path` quoted for the test shell (`cmd.exe` on Windows, `sh` elsewhere).
fn shell_quoted(path: &str) -> String {
    if cfg!(windows) {
        format!("\"{path}\"")
    } else {
        format!("'{path}'")
    }
}

/// The agent's CLI typed into a plain shell by hand turns the shell into an
/// agent session the client offers Chat for.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn typed_agent_in_plain_shell_gets_chat(cx: &mut TestAppContext) {
    agent_typed_by_hand_gets_chat(cx, "typed-agent", |_, fake| shell_quoted(fake));
}

/// With the daemon's hooks installed in the agent's user settings (the
/// isolated agent home under `.tmp`), the agent's CLI started by hand in a
/// plain shell reports its conversation id before any message is typed: no
/// transcript exists yet, so only its `SessionStart` hook can have said it.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn user_hooks_report_a_hand_started_agents_conversation(cx: &mut TestAppContext) {
    let daemon = LiveDaemon::start("user-hooks");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; fake-claude needs it");

    let request_id = "rt-943-install".to_owned();
    client.send(ClientMessage::SetAgentUserHooks {
        agent: agent_registry::default_agent(),
        enabled: true,
        request_id: Some(request_id.clone()),
    });
    let mut reply = None;
    h.wait_until("the daemon's answer to the install", |_| {
        reply = client.find_message(|msg| match msg {
            DaemonMessage::AgentUserHooks {
                state,
                path,
                error,
                request_id: Some(id),
                ..
            } if *id == request_id => Some((*state, path.clone(), error.clone())),
            _ => None,
        });
        reply.is_some()
    });
    let (state, path, error) = reply.expect("the wait just found it");
    assert_eq!(error, None, "the install succeeds");
    assert_eq!(state, UserHooksWire::On);
    let path = PathBuf::from(path.expect("the answer names the settings file"));
    assert!(
        path.starts_with(daemon.dir()),
        "the daemon edits a settings file under its scratch dir {}, not {}",
        daemon.dir().display(),
        path.display()
    );

    client.send(spawn_shell(daemon.dir()));
    let pane = place_first_session(&mut h, &client);
    let shell = wait_snapshot(&mut h, &client, "the plain shell", |_| true);
    assert_eq!(shell.mode, SessionMode::PlainShell);
    h.wait_for_row(&pane, "the shell's prompt", |row| {
        row.trim_end().ends_with('>')
    });

    let fake = shell_quoted(&fake_agent_path(&daemon));
    h.type_into(&pane, &format!("{fake}\n"));
    let found = wait_snapshot(
        &mut h,
        &client,
        "the hand-started agent's session with its conversation id",
        |s| {
            s.id == shell.id
                && s.mode == SessionMode::Interactive
                && s.agent.is_some()
                && s.conversation_id.is_some()
        },
    );
    assert_eq!(found.agent, Some(agent_registry::default_agent()));
}

/// An agent started through a custom command of the user's own (here `cui`,
/// a script in the shell's folder that runs the agent's CLI) is found the
/// same way.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn agent_started_through_a_wrapper_gets_chat(cx: &mut TestAppContext) {
    agent_typed_by_hand_gets_chat(cx, "wrapped-agent", |dir, fake| {
        let fake = shell_quoted(fake);
        if cfg!(windows) {
            std::fs::write(dir.join("cui.cmd"), format!("@{fake} %*\r\n"))
                .expect("write the wrapper");
            "cui".to_owned()
        } else {
            std::fs::write(dir.join("cui.sh"), format!("exec {fake} \"$@\"\n"))
                .expect("write the wrapper");
            "sh ./cui.sh".to_owned()
        }
    });
}

/// What the chat spec types: it holds fake-claude's permission cue.
const CHAT_MESSAGE: &str = "please rt-perm now";
/// fake-claude's answer once the permitted tool call has run.
const TOOL_ANSWER: &str = "Ran echo rt-fake and it printed rt-fake.";

/// The chat mirror end to end: a message typed into the chat reaches
/// fake-claude through its prompt box, the transcript it writes comes back as
/// the chat's entries, the permission it asks shows as a card whose Allow once
/// answers the dialog, and the turn ends in the chat and in the terminal pane
/// beside it.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_chat_mirror_sends_a_message_allows_the_prompt_and_sees_the_turn_end(
    cx: &mut TestAppContext,
) {
    let daemon = LiveDaemon::start("chat-mirror");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    let (pane, id) = spawn_fake_claude(&mut h, &client, &daemon);
    let terminal = split_beside(&mut h, &client, &pane, &id);

    // The split focuses the new pane; a click on the first pane's terminal
    // gives the key to the first. The test window starts inactive and gets
    // no focus events until it is activated, as the desktop does.
    h.cx.update(|window, _| window.activate_window());
    h.type_into(&pane, "");
    h.wait_until("the first pane to take the focus", |h| {
        h.root(|root, _| root.focused_pane()).as_deref() == Some(pane.as_str())
    });
    h.keys("ctrl-shift-m");
    h.wait_until("the first pane to show its chat", |h| {
        h.root(|root, _| root.pane_shows_chat(&pane))
    });
    assert!(
        !h.root(|root, _| root.pane_shows_chat(&terminal)),
        "the second pane keeps its terminal"
    );
    h.wait_until("the chat's composer", |h| {
        h.bounds("chat-composer").origin.x >= gpui::px(0.0)
    });
    h.click_on("chat-composer");
    let keys: Vec<String> = CHAT_MESSAGE
        .chars()
        .map(|c| {
            if c == ' ' {
                "space".to_owned()
            } else {
                c.to_string()
            }
        })
        .collect();
    h.keys(&keys.join(" "));
    h.keys("ctrl-enter");

    wait_chat(
        &mut h,
        &client,
        &id,
        "the message as a sent user entry",
        |rows| {
            rows.iter().any(|entry| {
            matches!(entry, ChatEntry::User { text, pending: false, .. } if text == CHAT_MESSAGE)
        })
        },
    );
    h.wait_for_row(&terminal, "the permission dialog", |row| {
        row.contains("Do you want to proceed?")
    });
    h.wait_until("the permission card", |h| {
        h.root(|root, _| root.chat_card(&id).is_some())
            && h.bounds("chat-card-1").origin.x >= gpui::px(0.0)
    });

    let from = client.message_count();
    h.click_on("chat-card-1");
    wait_chat(
        &mut h,
        &client,
        &id,
        "the answer, then the turn's end",
        |rows| {
            let answer = rows.iter().position(
                |entry| matches!(entry, ChatEntry::Answer { text, .. } if text == TOOL_ANSWER),
            );
            let end = rows
                .iter()
                .rposition(|entry| matches!(entry, ChatEntry::TurnEnd { .. }));
            matches!((answer, end), (Some(answer), Some(end)) if answer < end)
        },
    );
    let rows = h.root(|root, _| root.chat_rows(&id));
    assert!(
        rows.iter().any(|entry| matches!(
            entry,
            ChatEntry::Tool { name, result: Some(outcome), .. } if name == "Bash" && !outcome.is_error
        )),
        "the allowed tool call carries its result: {rows:#?}"
    );
    h.wait_until("the answered card to leave the chat", |h| {
        h.root(|root, _| root.chat_card(&id).is_none())
    });
    let idle = wait_status(&mut h, &client, from, &id, SessionStatus::Idle);
    assert_eq!(
        idle.pending_input, None,
        "the turn's end leaves nothing pending"
    );
    h.wait_for_row(&terminal, "the turn's answer in the terminal pane", |row| {
        row.contains(TOOL_ANSWER)
    });
}

/// The pane the client's layout shows the session in, laying every session
/// out first when the client has none.
fn session_pane(h: &mut Harness<'_>, client: &LiveClient) -> String {
    h.wait_until("a session in the sidebar", |h| {
        h.root(|root, _| {
            root.sidebar_containers()
                .iter()
                .any(|c| !c.leaves.is_empty())
        })
    });
    if h.first_pane().is_none() {
        client.send(ClientMessage::InitLayout {
            kind: InitLayoutKind::AllSessions,
        });
    }
    h.wait_until("a pane for the session", |h| h.first_pane().is_some());
    h.first_pane().expect("a pane was just laid out")
}

/// Waits until `session_id`'s PTY has as many rows as `pane` shows, asking
/// the daemon for a screen dump over `client`'s connection, one at a time,
/// until one reports them. Returns the rows.
fn wait_pty_rows_match_pane(
    h: &mut Harness<'_>,
    client: &LiveClient,
    session_id: &str,
    pane: &str,
) -> usize {
    let mut asked = 0_u32;
    let mut pending: Option<String> = None;
    let mut matched = 0;
    h.wait_until("the PTY's rows to match the relaunched pane's", |h| {
        let request_id = pending
            .get_or_insert_with(|| {
                asked += 1;
                let request_id = format!("relaunch-size-{asked}");
                client.send(ClientMessage::DumpScreen {
                    session_id: session_id.to_owned(),
                    request_id: Some(request_id.clone()),
                });
                request_id
            })
            .clone();
        let Some(pty_rows) = client.take_message(|m| match m {
            DaemonMessage::ScreenDump {
                request_id: Some(answered),
                rows,
                ..
            } if *answered == request_id => Some(*rows),
            _ => None,
        }) else {
            return false;
        };
        pending = None;
        matched = h.grid_text(pane).len();
        matched == usize::from(pty_rows)
    });
    matched
}

/// A client relaunched at a new pane size gets its session's PTY resized to
/// that pane, so `ConPTY` repaints the screen at the size the pane draws,
/// instead of the pane showing paints positioned for the previous size.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_a_relaunch_into_a_shorter_pane_sizes_the_pty_to_it(
    first_cx: &mut TestAppContext,
    relaunch_cx: &mut TestAppContext,
) {
    let daemon = LiveDaemon::start("relaunch-size");
    let (mut first, first_client) = Harness::open_live(first_cx, &daemon);
    first.cx.simulate_resize(size(px(1600.0), px(1000.0)));
    wait_connected(&mut first, &first_client, &daemon);
    first_client.send(spawn_shell(daemon.dir()));
    let pane = session_pane(&mut first, &first_client);
    first.wait_for_row(&pane, "the shell's prompt", |row| {
        row.trim_end().ends_with('>')
    });
    first.type_into(&pane, "echo before-relaunch\n");
    first.wait_for_row(&pane, "the echoed marker", |row| {
        row.trim() == "before-relaunch"
    });
    let session_id = first
        .root(|root, _| root.pane_session(&pane))
        .expect("the pane shows the session");
    let first_rows = first.grid_text(&pane).len();

    // The client quits, as a relaunch does: its window closes and every
    // sender to its network thread drops, so it sends nothing more.
    first.cx.update(|window, _| window.remove_window());
    first.cx.run_until_parked_with_frame();
    drop(first);
    drop(first_client);

    // The same client again (its id file is shared), in a shorter window,
    // sized before any pane attaches: nothing this client does claims.
    let (mut relaunch, relaunch_client) = Harness::open_live(relaunch_cx, &daemon);
    relaunch.cx.simulate_resize(size(px(1600.0), px(450.0)));
    wait_connected(&mut relaunch, &relaunch_client, &daemon);
    let relaunch_pane = session_pane(&mut relaunch, &relaunch_client);
    relaunch.wait_for_row(&relaunch_pane, "the replayed marker", |row| {
        row.trim() == "before-relaunch"
    });
    let pane_rows =
        wait_pty_rows_match_pane(&mut relaunch, &relaunch_client, &session_id, &relaunch_pane);
    assert!(
        pane_rows < first_rows,
        "the relaunched pane is shorter: {pane_rows} rows against {first_rows}"
    );
    relaunch.wait_for_row(&relaunch_pane, "the prompt line whole, repainted", |row| {
        row.ends_with(">echo before-relaunch") && !row.starts_with(' ')
    });
}

/// The ids fake-claude's `stop` ran with, one a line, as its log in the
/// agent home holds them.
fn stopped_log(daemon: &LiveDaemon) -> String {
    let home = daemon.agent_home(&agent_registry::default_agent());
    std::fs::read_to_string(home.join("fake-claude-stopped.log")).unwrap_or_default()
}

/// Moves session `id` to the background with the fake CLI's cue and returns
/// the copy it went on in, once the session's snapshot names it.
fn move_to_background(h: &mut Harness<'_>, client: &LiveClient, id: &str) -> String {
    wait_scrollback(h, client, id, "[fake-claude] ready");
    let settled = wait_status(h, client, 0, id, SessionStatus::Idle);
    let before = settled.conversation_id;
    client.send(ClientMessage::SendInput {
        session_id: id.to_owned(),
        data_b64: base64::engine::general_purpose::STANDARD.encode("/rt-hook moved\r"),
        automatic: false,
    });
    let moved = wait_snapshot(h, client, "the session on its background copy", |s| {
        s.id == id && s.conversation_id.is_some() && s.conversation_id != before
    });
    moved.conversation_id.expect("the wait just found it")
}

/// Two sessions moved to the background, one killed: the kill stops that
/// session's copy, never its idle spare and never the other session's copy.
#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn live_a_killed_session_stops_its_own_background_copy_alone(cx: &mut TestAppContext) {
    let daemon = LiveDaemon::start("background-copies");
    let (mut h, client) = Harness::open_live(cx, &daemon);
    wait_connected(&mut h, &client, &daemon);
    request_fake_claude(&mut h, &client, &daemon);
    let first = wait_snapshot(&mut h, &client, "the first claude session", |_| true).id;
    let repo_id = daemon
        .repo_id(&daemon.dir().join("fixture"))
        .expect("the fixture repo is registered");
    client.send(spawn_default_agent_in_place(&repo_id));
    let second = wait_snapshot(&mut h, &client, "the second claude session", |s| {
        s.id != first
    })
    .id;

    let copy = move_to_background(&mut h, &client, &first);
    let other = move_to_background(&mut h, &client, &second);
    assert_ne!(copy, other, "each session has its own copy");
    assert_eq!(
        stopped_log(&daemon),
        "",
        "nothing is stopped before the kill"
    );

    let from = client.message_count();
    client.send(ClientMessage::StopSession {
        session_id: first.clone(),
        cleanup: Vec::new(),
    });
    wait_status(&mut h, &client, from, &first, SessionStatus::Stopped);
    h.wait_until("the first session's copy stopped", |_| {
        !stopped_log(&daemon).is_empty()
    });
    // The daemon's stop of the first session is over once it says so: any
    // other id it would run the program with is in the fake's log by then.
    h.wait_until(
        "the daemon done stopping the first session's copies",
        |_| {
            daemon
                .daemon_log()
                .lines()
                .any(|line| line.contains("background copies stopped") && line.contains(&first))
        },
    );
    assert_eq!(
        stopped_log(&daemon),
        format!("{}\n", &copy[..8]),
        "only the killed session's copy is stopped: never its spare, never {other}"
    );
}
