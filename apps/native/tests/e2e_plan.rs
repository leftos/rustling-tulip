//! End-to-end specs of the Plan board: the root view on the real network
//! thread, against a real daemon isolated under `.tmp/native-e2e/` that reads
//! its issues from a scripted Linear on loopback
//! (`support/linear_server.rs`). They need the daemon built with
//! `e2e-loopback-peers` and the tracer beside the test binary, so they are
//! ignored by default and run by `.\rt.ps1 native-e2e`.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

#[expect(dead_code, reason = "each spec file uses its own share of the helper")]
mod support;

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use gpui::{TestAppContext, px, size};
use protocol::{
    ClientMessage, DaemonMessage, PlanBoard, PlanColumn, PlanIssue, PlanIssueDetail, PlanRepo,
    PlanTeamSource, SessionSnapshot, SpawnTarget,
};
use support::Harness;
use support::linear_server::{FAKE_KEY, LinearServer, Query, Script, ScriptedIssue, title_of};
use support::live::{LiveClient, LiveDaemon, commit_all, spawn_default_agent_in_place};

/// The scripted issues, one per column.
const TODO: &str = "RT-101";
const DOING: &str = "RT-102";
const BLOCKED: &str = "RT-103";
const DONE: &str = "RT-104";
const BACKLOG: &str = "RT-105";
/// [`TODO`]'s description and its one comment.
const DESCRIPTION: &str = "The scripted description.";
const COMMENT: (&str, &str) = ("Ada", "The scripted comment.");
/// The branch that names [`DOING`].
const DOING_BRANCH: &str = "feat/rt-102-thing";
/// What the daemon logs at start when its Linear is the scripted one.
const LOOPBACK_WARNING: &str = "built with e2e-loopback-peers: Linear requests go to \
     RUSTLING_TULIP_LINEAR_BASE_URL; never ship this build";

/// A workspace with the teams `RT` and `CITY` and one `RT` issue per column,
/// [`BLOCKED`] waiting on [`DOING`].
fn script() -> Script {
    Script {
        team_keys: vec!["RT", "CITY"],
        issues: vec![
            ScriptedIssue {
                description: DESCRIPTION,
                comments: vec![COMMENT],
                ..ScriptedIssue::new(TODO, "Todo", "unstarted")
            },
            ScriptedIssue::new(DOING, "In Progress", "started"),
            ScriptedIssue {
                blocked_by: Some(DOING),
                ..ScriptedIssue::new(BLOCKED, "Blocked", "started")
            },
            ScriptedIssue::new(DONE, "Done", "completed"),
            ScriptedIssue::new(BACKLOG, "Backlog", "backlog"),
        ],
    }
}

/// A daemon on Linear whose key is the fake one and whose Linear is `server`.
fn start_daemon(test: &str, server: &LinearServer) -> LiveDaemon {
    LiveDaemon::start_with_env(
        test,
        &[
            ("RUSTLING_TULIP_LINEAR_OFFLINE", OsString::from("0")),
            ("LINEAR_API_KEY", OsString::from(FAKE_KEY)),
            (
                "RUSTLING_TULIP_LINEAR_BASE_URL",
                OsString::from(server.origin()),
            ),
        ],
    )
}

/// Opens the window, wide enough for every column, and waits until its view
/// is open on `daemon`'s port with no connecting overlay.
fn open_connected<'a>(
    cx: &'a mut TestAppContext,
    daemon: &LiveDaemon,
) -> (Harness<'a>, LiveClient) {
    let (mut h, client) = Harness::open_live(cx, daemon);
    h.cx.simulate_resize(size(px(2000.0), px(1400.0)));
    let port = daemon.handshake().port;
    h.wait_until("the footer to show the daemon's port", |_| {
        client
            .latest()
            .is_some_and(|(open_port, overlay)| open_port == Some(port) && overlay.is_none())
    });
    (h, client)
}

/// Registers the git repo at `repo` and returns its id.
fn register(h: &mut Harness<'_>, client: &LiveClient, daemon: &LiveDaemon, repo: &Path) -> String {
    client.send(ClientMessage::AddRepo {
        path: repo.to_string_lossy().into_owned(),
        name: None,
    });
    let mut id = None;
    h.wait_until("the fixture repo in state.json", |_| {
        id = daemon.repo_id(repo);
        id.is_some()
    });
    id.expect("the wait just found the repo")
}

/// Commits three changes to `repo` whose messages each name an `RT` issue,
/// as many as the daemon needs to infer the team.
fn commit_issue_work(repo: &Path) {
    for issue in [TODO, DOING, BLOCKED] {
        std::fs::write(repo.join(format!("{issue}.txt")), issue).expect("write a fixture file");
        commit_all(repo, &format!("{issue}: work"));
    }
}

/// Makes the branch `branch` in `repo` and checks it out.
fn switch_to_new_branch(repo: &Path, branch: &str) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["checkout", "-q", "-b", branch])
        .status()
        .expect("run git (is it on PATH?)");
    assert!(
        status.success(),
        "git checkout -b {branch} failed: {status}"
    );
}

/// Fails the spec unless `node`, which runs the fake CLI, is on the PATH.
fn assert_node() {
    let node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(node, "node not on PATH; the fake CLI needs it");
}

/// Whether the latest frame painted the element tagged `selector`.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= px(0.0)
}

fn wait_drawn(h: &mut Harness<'_>, selector: &str) {
    h.wait_until(&format!("{selector} to be drawn"), |h| drawn(h, selector));
}

/// Opens the Plan tab from its icon on the rail, which draws once the daemon
/// has listed the board among its features.
fn open_plan(h: &mut Harness<'_>) {
    wait_drawn(h, "activity-plan");
    h.click_on("activity-plan");
    h.wait_until("the Plan tab to be active", |h| {
        h.root(|root, _| root.plan_active())
    });
}

/// Waits for a Plan board from the daemon that `ready` accepts.
fn wait_board(
    h: &mut Harness<'_>,
    client: &LiveClient,
    what: &str,
    ready: impl Fn(&PlanBoard) -> bool,
) -> PlanBoard {
    let mut found = None;
    h.wait_until(what, |_| {
        found = client.find_message(|msg| match msg {
            DaemonMessage::PlanBoard { board } if ready(board) => Some(board.clone()),
            _ => None,
        });
        found.is_some()
    });
    found.expect("the wait just found the board")
}

/// Waits until the daemon has read its Linear teams, `team` among them; it
/// refuses to save a repo's team before that.
fn wait_team(h: &mut Harness<'_>, client: &LiveClient, team: &str) {
    h.wait_until("the daemon's Linear teams", |_| {
        client
            .find_message(|msg| match msg {
                DaemonMessage::LinearContext { team_keys, .. } => {
                    team_keys.iter().any(|key| key == team).then_some(())
                }
                _ => None,
            })
            .is_some()
    });
}

/// The issue `identifier` on `board`.
fn issue_on<'b>(board: &'b PlanBoard, identifier: &str) -> Option<&'b PlanIssue> {
    board
        .issues
        .iter()
        .find(|issue| issue.identifier == identifier)
}

/// Waits for the daemon's answer to the detail of `identifier`.
fn wait_detail(h: &mut Harness<'_>, client: &LiveClient, identifier: &str) -> PlanIssueDetail {
    let mut found = None;
    h.wait_until("the issue's detail from the daemon", |_| {
        found = client.find_message(|msg| match msg {
            DaemonMessage::PlanIssueDetail { detail, .. }
                if detail.issue.identifier == identifier =>
            {
                Some(detail.as_ref().clone())
            }
            _ => None,
        });
        found.is_some()
    });
    found.expect("the wait just found the detail")
}

/// Waits for the newest snapshot of session `id`, from a `SessionUpdated` or
/// `Sessions` message.
fn wait_snapshot(h: &mut Harness<'_>, client: &LiveClient, id: &str) -> SessionSnapshot {
    let mut found = None;
    h.wait_until("the session's snapshot", |_| {
        found = client.find_message(|msg| match msg {
            DaemonMessage::SessionUpdated { session, .. } if session.id == id => {
                Some(session.clone())
            }
            DaemonMessage::Sessions { sessions } => {
                sessions.iter().find(|session| session.id == id).cloned()
            }
            _ => None,
        });
        found.is_some()
    });
    found.expect("the wait just found the snapshot")
}

/// `title`'s words in lower-case ASCII, joined by `-`, as a branch names them.
fn branch_title(title: &str) -> String {
    title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Every request so far carried the fake key and asked something the server
/// knows, and the daemon said at start where its Linear requests go.
fn assert_only_scripted_asks(server: &LinearServer, daemon: &LiveDaemon) {
    let requests = server.requests();
    assert!(!requests.is_empty(), "the daemon asked the scripted Linear");
    for request in &requests {
        assert!(request.keyed, "a request without the fake key: {request:?}");
        assert!(
            !matches!(request.query, Query::Unknown(_)),
            "an unknown query: {request:?}"
        );
    }
    assert!(
        daemon.daemon_log().contains(LOOPBACK_WARNING),
        "the daemon's log names the override"
    );
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn the_plan_board_reads_a_scripted_linear(cx: &mut TestAppContext) {
    let server = LinearServer::start(script());
    let daemon = start_daemon("plan-board", &server);
    let repo = daemon.git_fixture();
    commit_issue_work(&repo);
    let (mut h, client) = open_connected(cx, &daemon);
    let repo_id = register(&mut h, &client, &daemon, &repo);

    open_plan(&mut h);
    for issue in [TODO, DOING, BLOCKED, DONE] {
        wait_drawn(&mut h, &format!("plan-card-{issue}"));
    }
    let board = wait_board(&mut h, &client, "the board with its issues", |board| {
        issue_on(board, DONE).is_some()
    });
    assert_eq!(
        board.repos,
        [PlanRepo {
            repo_id,
            team_key: Some("RT".to_owned()),
            source: PlanTeamSource::Inferred,
        }]
    );
    let columns = [TODO, DOING, BLOCKED, DONE]
        .map(|issue| issue_on(&board, issue).map(|issue| issue.column.clone()));
    assert_eq!(
        columns,
        [
            Some(PlanColumn::Todo),
            Some(PlanColumn::Doing),
            Some(PlanColumn::Blocked),
            Some(PlanColumn::Done),
        ]
    );
    let blockers: Vec<&str> = issue_on(&board, BLOCKED)
        .and_then(|issue| issue.waits_on.as_ref())
        .into_iter()
        .flat_map(|wait| &wait.blockers)
        .map(|blocker| blocker.identifier.as_str())
        .collect();
    assert_eq!(blockers, [DOING]);

    h.click_on(&format!("plan-card-{TODO}"));
    wait_drawn(&mut h, "plan-detail");
    let detail = wait_detail(&mut h, &client, TODO);
    assert_eq!(detail.issue.title, title_of(TODO));
    assert_eq!(detail.description, DESCRIPTION);
    let comments: Vec<(Option<&str>, &str)> = detail
        .comments
        .iter()
        .map(|comment| (comment.author.as_deref(), comment.body.as_str()))
        .collect();
    assert_eq!(comments, [(Some(COMMENT.0), COMMENT.1)]);
    wait_drawn(&mut h, "plan-detail-description");
    wait_drawn(&mut h, "plan-detail-comments=1");
    let asked_for_it = server
        .requests()
        .iter()
        .any(|request| request.query == Query::Issue && request.variables["id"] == TODO);
    assert!(asked_for_it, "{:?}", server.requests());

    h.click_on("plan-backlog");
    wait_drawn(&mut h, &format!("plan-card-{BACKLOG}"));

    assert_only_scripted_asks(&server, &daemon);
}

/// The spawn of the default agent in `repo_id`'s checkout as it stands, on
/// `branch`.
fn spawn_on_branch(repo_id: &str, branch: &str) -> ClientMessage {
    let mut message = spawn_default_agent_in_place(repo_id);
    if let ClientMessage::SpawnSession(request) = &mut message
        && let SpawnTarget::Single { branch_name, .. } = &mut request.target
    {
        branch.clone_into(branch_name);
    }
    message
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn a_session_on_an_issues_branch_joins_its_card(cx: &mut TestAppContext) {
    assert_node();
    let server = LinearServer::start(script());
    let daemon = start_daemon("plan-session", &server);
    let repo = daemon.git_fixture();
    switch_to_new_branch(&repo, DOING_BRANCH);
    let (mut h, client) = open_connected(cx, &daemon);
    let repo_id = register(&mut h, &client, &daemon, &repo);
    open_plan(&mut h);

    wait_team(&mut h, &client, "RT");
    client.send(ClientMessage::SetRepoLinearTeam {
        repo_id: repo_id.clone(),
        team_key: Some("RT".to_owned()),
        request_id: None,
    });
    let saved = PlanRepo {
        repo_id: repo_id.clone(),
        team_key: Some("RT".to_owned()),
        source: PlanTeamSource::Saved,
    };
    let board = wait_board(&mut h, &client, "the saved team's board", |board| {
        board.repos.contains(&saved) && issue_on(board, DOING).is_some()
    });
    let before = issue_on(&board, DOING).map(|issue| issue.session_ids.as_slice());
    assert_eq!(before, Some([].as_slice()), "no session runs yet");
    wait_drawn(&mut h, &format!("plan-card-{DOING}"));

    client.send(spawn_on_branch(&repo_id, DOING_BRANCH));
    let board = wait_board(&mut h, &client, "a session on the Doing issue", |board| {
        issue_on(board, DOING).is_some_and(|issue| !issue.session_ids.is_empty())
    });
    let sessions = issue_on(&board, DOING)
        .map(|issue| issue.session_ids.clone())
        .unwrap_or_default();
    assert_eq!(sessions.len(), 1, "the one session: {sessions:?}");
    wait_drawn(&mut h, &format!("plan-session-{DOING}-{}", sessions[0]));

    assert_only_scripted_asks(&server, &daemon);
}

#[gpui::test]
#[ignore = "e2e: run via .\\rt.ps1 native-e2e"]
fn starting_a_session_from_the_detail_joins_its_card(cx: &mut TestAppContext) {
    assert_node();
    let server = LinearServer::start(script());
    let daemon = start_daemon("plan-start", &server);
    let repo = daemon.git_fixture();
    let (mut h, client) = open_connected(cx, &daemon);
    let repo_id = register(&mut h, &client, &daemon, &repo);
    open_plan(&mut h);

    wait_team(&mut h, &client, "RT");
    client.send(ClientMessage::SetRepoLinearTeam {
        repo_id: repo_id.clone(),
        team_key: Some("RT".to_owned()),
        request_id: None,
    });
    let saved = PlanRepo {
        repo_id: repo_id.clone(),
        team_key: Some("RT".to_owned()),
        source: PlanTeamSource::Saved,
    };
    wait_board(&mut h, &client, "the saved team's board", |board| {
        board.repos.contains(&saved) && issue_on(board, TODO).is_some()
    });
    wait_drawn(&mut h, &format!("plan-card-{TODO}"));

    h.click_on(&format!("plan-card-{TODO}"));
    wait_drawn(&mut h, "plan-detail");
    // The answer settles the pane's layout before Start is pressed.
    wait_detail(&mut h, &client, TODO);
    wait_drawn(&mut h, "plan-detail-meta");
    wait_drawn(&mut h, "plan-detail-start");
    h.click_on("plan-detail-start");
    wait_drawn(&mut h, "plan-start-session");
    let branch = h
        .root(|root, cx| root.plan_start_branch(TODO, cx))
        .expect("the form opened on the issue");
    assert_eq!(
        branch,
        format!("feat/rt-101-{}", branch_title(&title_of(TODO))),
        "the form's branch names the identifier and the title's words"
    );
    let prompt = h
        .root(|root, cx| root.plan_start_prompt(TODO, cx))
        .expect("the form opened on the issue");
    assert!(
        prompt.starts_with("Work on RT-101: "),
        "the form's prompt starts with the issue: {prompt:?}"
    );

    h.click_on("plan-start-session");
    h.wait_until("the Start form to close", |h| {
        !h.root(|root, _| root.plan_start_open(TODO))
    });
    // The board is watched only while its tab shows: return to it, then to
    // the session's own tab.
    h.wait_until("the new session's tab to show", |h| {
        !h.root(|root, _| root.plan_active())
    });
    h.click_on("activity-plan");
    h.wait_until("the Plan tab to show again", |h| {
        h.root(|root, _| root.plan_active())
    });
    let board = wait_board(&mut h, &client, "the session on the To do card", |board| {
        issue_on(board, TODO).is_some_and(|issue| issue.session_ids.len() == 1)
    });
    let session_id = issue_on(&board, TODO)
        .and_then(|issue| issue.session_ids.first())
        .cloned()
        .expect("the wait found the one session");
    let session = wait_snapshot(&mut h, &client, &session_id);
    let member = session.members.first().expect("the session's member");
    assert_eq!(member.branch, branch);
    assert!(
        session.has_per_session_worktree,
        "the spawn makes a worktree"
    );
    assert_eq!(
        session.worktree_paths,
        std::slice::from_ref(&member.worktree_path),
        "the snapshot lists the member's worktree"
    );
    assert_ne!(
        std::fs::canonicalize(Path::new(&member.worktree_path)).expect("the worktree exists"),
        std::fs::canonicalize(&repo).expect("the fixture repo exists"),
        "the session checks out a worktree, not the fixture repo"
    );
    let leaf = format!("leaf-{session_id}");
    h.wait_until("the session's leaf in the sidebar", |h| {
        h.in_model(&leaf) && h.bounds(&leaf).size.height > px(0.0)
    });
    h.click_on(&leaf);
    h.wait_until("a pane of the active tab showing the session", |h| {
        h.root(|root, _| {
            !root.plan_active()
                && root
                    .active_pane_ids()
                    .iter()
                    .any(|pane| root.pane_session(pane).as_deref() == Some(session_id.as_str()))
        })
    });

    assert_only_scripted_asks(&server, &daemon);
}
