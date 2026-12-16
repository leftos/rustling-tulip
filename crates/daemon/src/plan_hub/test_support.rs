//! A running Plan board over a fake Linear whose every request waits until the
//! test answers it, for the board's tests and the connections'.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "fixtures assert preconditions with expect and panic; failure messages aid debugging"
)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures::future::BoxFuture;
use protocol::{AppearanceOverrides, DaemonMessage, PlanBoard, RepoEntry};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::linear::test_support::{KEY, context_reply};
use crate::linear::{LinearClient, LinearError, LinearReply, LinearTransport, RateHeaders};
use crate::plan_teams::PlanTeams;
use crate::server::linear::{Clock, LinearHub};
use crate::server::test_support::{ScratchDir, enable_plan_hub, test_hub};
use crate::server::{Hub, StateEvent};
use crate::user_env::Secret;

/// The bound on a wait on the paused clock: longer than any wait of the hub,
/// so it passes only once nothing else is due and the test is hung.
const GUARD: Duration = Duration::from_hours(24);

type Answer = Result<LinearReply, LinearError>;

/// What a request asks Linear for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    Teams,
    Open,
    Done,
    Backlog,
    Detail,
    /// Something the Plan board does not ask for.
    Other,
}

/// One request, waiting for its answer.
pub(crate) struct Call {
    pub(crate) asked: Asked,
    /// The key it was posted with.
    pub(crate) key: String,
    /// The team keys it filters on.
    pub(crate) teams: Vec<String>,
    /// The cursor it continues from.
    pub(crate) after: Option<String>,
    /// The issue identifier a detail query asks for.
    pub(crate) identifier: Option<String>,
    /// When it was posted, on tokio's clock, since the rig was made.
    pub(crate) at: Duration,
    reply: oneshot::Sender<Answer>,
}

impl Call {
    pub(crate) fn answer(self, reply: LinearReply) {
        // The read that asked may have been stopped meanwhile.
        let _ = self.reply.send(Ok(reply));
    }
}

/// A transport that hands each request to the test and waits for its answer.
struct Gated {
    calls: mpsc::UnboundedSender<Call>,
    started: Instant,
}

impl LinearTransport for Gated {
    fn post<'a>(
        &'a self,
        key: &'a Secret,
        body: Value,
    ) -> BoxFuture<'a, Result<LinearReply, LinearError>> {
        let (reply, answer) = oneshot::channel();
        let call = Call {
            asked: asked_of(&body),
            key: key.expose().to_owned(),
            teams: serde_json::from_value(body["variables"]["filter"]["team"]["key"]["in"].clone())
                .unwrap_or_default(),
            after: body["variables"]["after"].as_str().map(str::to_owned),
            identifier: body["variables"]["id"].as_str().map(str::to_owned),
            at: self.started.elapsed(),
            reply,
        };
        let _ = self.calls.send(call);
        Box::pin(async move {
            answer
                .await
                .unwrap_or_else(|_| Err(LinearError::Shape("the test dropped a call".to_owned())))
        })
    }
}

fn asked_of(body: &Value) -> Asked {
    let query = body["query"].as_str().unwrap_or_default();
    if query.starts_with("query Context") {
        return Asked::Teams;
    }
    if query.starts_with("query PlanIssue(") {
        return Asked::Detail;
    }
    if !query.starts_with("query PlanBoard") {
        return Asked::Other;
    }
    if body["variables"]["filter"]["state"]["type"]["eq"] == json!("completed") {
        Asked::Done
    } else if body["variables"]["filter"]["state"]["type"]["in"] == json!(["backlog", "triage"]) {
        Asked::Backlog
    } else {
        Asked::Open
    }
}

/// A last page holding an issue to do for each identifier.
pub(crate) fn issues(identifiers: &[&str]) -> LinearReply {
    page(identifiers, "unstarted", None)
}

/// A last page holding a finished issue for each identifier.
pub(crate) fn finished(identifiers: &[&str]) -> LinearReply {
    page(identifiers, "completed", None)
}

/// A last page holding a backlog issue for each identifier.
pub(crate) fn backlog_issues(identifiers: &[&str]) -> LinearReply {
    page(identifiers, "backlog", None)
}

/// The detail of one issue.
pub(crate) fn detail(identifier: &str) -> LinearReply {
    let team = identifier.split_once('-').map_or("RT", |(team, _)| team);
    status(
        200,
        json!({ "data": { "issue": {
            "id": format!("id-{identifier}"),
            "identifier": identifier,
            "url": format!("https://linear.app/acme/issue/{identifier}"),
            "title": format!("Title of {identifier}"),
            "team": { "key": team },
            "state": { "name": "In Progress", "type": "started", "color": "#8b9cb3" },
            "priority": 2,
            "priorityLabel": "High",
            "description": format!("Description of {identifier}"),
            "comments": { "nodes": [] },
            "children": { "nodes": [] }
        } } }),
    )
}

/// Linear's answer to a detail query for an issue it does not know.
pub(crate) fn not_found() -> LinearReply {
    status(
        200,
        json!({
            "data": null,
            "errors": [ {
                "message": "Entity not found: Issue",
                "extensions": { "code": "INPUT_ERROR" }
            } ]
        }),
    )
}

/// A page of issues whose state is of type `kind`, with `next` as the cursor
/// to the next page.
pub(crate) fn page(identifiers: &[&str], kind: &str, next: Option<&str>) -> LinearReply {
    let nodes: Vec<Value> = identifiers
        .iter()
        .map(|identifier| {
            let team = identifier.split_once('-').map_or("RT", |(team, _)| team);
            json!({
                "id": format!("id-{identifier}"),
                "identifier": identifier,
                "url": format!("https://linear.app/acme/issue/{identifier}"),
                "title": format!("Title of {identifier}"),
                "team": { "key": team },
                "state": { "name": kind, "type": kind, "color": "#8b9cb3" },
                "project": {
                    "id": format!("project-{team}"),
                    "name": format!("Project {team}"),
                    "url": format!("https://linear.app/acme/project/{team}"),
                    "sortOrder": 1.0
                }
            })
        })
        .collect();
    status(
        200,
        json!({ "data": { "issues": {
            "nodes": nodes,
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }
        } } }),
    )
}

/// The team list's reply.
pub(crate) fn team_list(team_keys: &[&str]) -> LinearReply {
    status(200, context_reply(team_keys, "acme"))
}

/// `reply` with no requests left until `seconds` from now on `clock`.
pub(crate) fn spent(mut reply: LinearReply, clock: Clock, seconds: i64) -> LinearReply {
    let reset = clock.now().timestamp_millis() + seconds * 1000;
    reply.rate.requests_remaining = Some(0);
    reply.rate.requests_reset_ms = u64::try_from(reset).ok();
    reply
}

pub(crate) fn status(status: u16, body: Value) -> LinearReply {
    LinearReply {
        status,
        body,
        rate: RateHeaders::default(),
    }
}

/// A connection that asks the board for a backlog or an issue detail.
pub(crate) struct Asker {
    pub(crate) connection: u64,
    pub(crate) out_tx: mpsc::UnboundedSender<DaemonMessage>,
    out_rx: mpsc::UnboundedReceiver<DaemonMessage>,
}

impl Asker {
    /// The next answer or error sent to it.
    pub(crate) async fn reply(&mut self) -> DaemonMessage {
        tokio::time::timeout(GUARD, self.out_rx.recv())
            .await
            .expect("hung: no ask answer arrived")
            .expect("the channel is open")
    }

    /// An answer or error already queued, if any.
    pub(crate) fn try_reply(&mut self) -> Option<DaemonMessage> {
        self.out_rx.try_recv().ok()
    }
}

/// A connection that watches the board.
pub(crate) struct Viewer {
    pub(crate) connection: u64,
    out_tx: mpsc::UnboundedSender<DaemonMessage>,
    out_rx: mpsc::UnboundedReceiver<DaemonMessage>,
}

impl Viewer {
    /// The next board it is sent.
    pub(crate) async fn board(&mut self) -> PlanBoard {
        let message = tokio::time::timeout(GUARD, self.out_rx.recv())
            .await
            .expect("hung: no board arrived")
            .expect("the channel is open");
        board_in(message)
    }

    /// The boards it was sent and did not read yet.
    pub(crate) fn unread(&mut self) -> Vec<PlanBoard> {
        let mut boards = Vec::new();
        while let Ok(message) = self.out_rx.try_recv() {
            boards.push(board_in(message));
        }
        boards
    }
}

fn board_in(message: DaemonMessage) -> PlanBoard {
    match message {
        DaemonMessage::PlanBoard { board } => board,
        other => panic!("the hub sends only boards, got {other:?}"),
    }
}

/// A hub whose Plan board runs over [`Gated`].
pub(crate) struct Rig {
    pub(crate) hub: Hub,
    pub(crate) clock: Clock,
    calls: mpsc::UnboundedReceiver<Call>,
    teams: Arc<PlanTeams>,
    _scratch: ScratchDir,
}

impl Rig {
    /// A rig whose workspace has the teams `RT` and `CITY`, already fetched,
    /// and whose plain folders `repos` have these saved teams.
    pub(crate) async fn new(tag: &str, repos: &[(&str, Option<&str>)]) -> Self {
        Self::build(tag, repos, true, false).await
    }

    /// [`Self::new`], but the host is off Linear.
    pub(crate) async fn offline(tag: &str, repos: &[(&str, Option<&str>)]) -> Self {
        Self::build(tag, repos, true, true).await
    }

    /// [`Self::new`], but the team list was never fetched.
    pub(crate) async fn without_team_list(tag: &str, repos: &[(&str, Option<&str>)]) -> Self {
        Self::build(tag, repos, false, false).await
    }

    async fn build(
        tag: &str,
        repos: &[(&str, Option<&str>)],
        teams_read: bool,
        offline: bool,
    ) -> Self {
        let (mut hub, scratch) = test_hub(tag);
        let (sender, mut calls) = mpsc::unbounded_channel();
        let transport = Gated {
            calls: sender,
            started: Instant::now(),
        };
        let key = Secret::new(KEY.to_owned());
        let mut client = LinearClient::new(Some(key), Box::new(transport));
        if teams_read {
            let answer = async {
                let call: Call = calls.recv().await.expect("the team list is asked");
                call.answer(team_list(&["RT", "CITY"]));
            };
            let (read, ()) = tokio::join!(client.refresh_context(Utc::now()), answer);
            read.expect("the team list parses");
        }
        hub.linear = if offline {
            LinearHub::with_client_offline(client)
        } else {
            LinearHub::with_client(client)
        };
        hub.state
            .mutate(|s| {
                for (id, team) in repos {
                    s.repos.push(folder(id));
                    if let Some(team) = team {
                        s.linear_teams.insert((*id).to_owned(), (*team).to_owned());
                    }
                }
            })
            .expect("seed the repos");
        let (clock, teams) = enable_plan_hub(&mut hub);
        Self {
            hub,
            clock,
            calls,
            teams,
            _scratch: scratch,
        }
    }

    /// Watch the board from a new connection.
    pub(crate) fn watch(&self, connection: u64) -> Viewer {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let viewer = Viewer {
            connection,
            out_tx,
            out_rx,
        };
        self.watch_again(&viewer);
        viewer
    }

    /// Send `viewer`'s watch once more.
    pub(crate) fn watch_again(&self, viewer: &Viewer) {
        self.hub
            .plan
            .watch(viewer.connection, viewer.out_tx.clone())
            .expect("the owner runs");
    }

    pub(crate) async fn unwatch(&self, viewer: &Viewer) {
        self.hub
            .plan
            .unwatch(viewer.connection)
            .expect("the owner runs");
        self.hub.plan.settled().await;
    }

    pub(crate) fn asker(connection: u64) -> Asker {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        Asker {
            connection,
            out_tx,
            out_rx,
        }
    }

    pub(crate) fn ask_backlog(&self, asker: &Asker, team_key: &str, request_id: Option<&str>) {
        self.hub
            .plan
            .backlog(
                asker.connection,
                team_key.to_owned(),
                request_id.map(str::to_owned),
                asker.out_tx.clone(),
            )
            .expect("the owner runs");
    }

    pub(crate) fn ask_issue(&self, asker: &Asker, identifier: &str, request_id: Option<&str>) {
        self.hub
            .plan
            .issue(
                asker.connection,
                identifier.to_owned(),
                request_id.map(str::to_owned),
                asker.out_tx.clone(),
            )
            .expect("the owner runs");
    }

    /// Check that no request is pending.
    pub(crate) fn no_call(&mut self) {
        if let Ok(call) = self.calls.try_recv() {
            panic!("unexpected {:?} request at {:?}", call.asked, call.at);
        }
    }

    /// Let `seconds` pass, and the hub handle what came due.
    pub(crate) async fn pass(&self, seconds: u64) {
        tokio::time::advance(Duration::from_secs(seconds)).await;
        self.hub.plan.settled().await;
    }

    /// Let `seconds` pass in steps shorter than a refresh, the hub handling
    /// what came due at each, and check that no request is made.
    pub(crate) async fn pass_without_a_request(&mut self, seconds: u64) {
        const STEP: u64 = 20;
        for step in 1..=seconds / STEP {
            self.pass(STEP).await;
            // A second turn, so a read the first one started has asked.
            self.hub.plan.settled().await;
            if let Ok(call) = self.calls.try_recv() {
                panic!("{:?} was asked {} s in", call.asked, step * STEP);
            }
        }
    }

    /// Make `repo` a git repo whose history names `team` from now on.
    pub(crate) fn infer(&self, repo: &str, team: Option<&str>) {
        self.change_repos(|repos| {
            for entry in repos.iter_mut().filter(|entry| entry.id == repo) {
                entry.is_git = true;
            }
        });
        let team_keys = self.hub.linear.feed().borrow().team_keys.clone();
        self.hub.state.with_persisted(|s| {
            for entry in s.repos.iter().filter(|entry| entry.id == repo) {
                self.teams.assume(entry, &team_keys, team);
            }
        });
    }

    /// The next request, which must ask for `asked`.
    pub(crate) async fn next_call(&mut self, asked: Asked) -> Call {
        let call = tokio::time::timeout(GUARD, self.calls.recv())
            .await
            .expect("hung: no request came")
            .expect("the transport is alive");
        assert_eq!(call.asked, asked, "the next request, at {:?}", call.at);
        call
    }

    /// Answer the next read: an open one, then a done one.
    pub(crate) async fn serve(&mut self, open: &[&str], done: &[&str]) {
        self.next_call(Asked::Open).await.answer(issues(open));
        self.next_call(Asked::Done).await.answer(finished(done));
    }

    /// A viewer that was sent the board of one read of `open`.
    pub(crate) async fn viewer_of(&mut self, open: &[&str]) -> Viewer {
        let mut viewer = self.watch(1);
        viewer.board().await;
        self.serve(open, &[]).await;
        let board = viewer.board().await;
        assert_eq!(identifiers(&board), open, "the board was read");
        viewer
    }

    /// Change the registered repos and tell the hub, as a registry change
    /// does.
    pub(crate) fn change_repos(&self, change: impl FnOnce(&mut Vec<RepoEntry>)) {
        self.hub
            .state
            .mutate(|s| change(&mut s.repos))
            .expect("change the repos");
        let repos = self.hub.state.with_persisted(|s| s.repos.clone());
        let _ = self.hub.state_events.send(StateEvent::Repos(repos));
    }

    /// Save or forget `repo`'s team and tell the hub, as the handler does.
    pub(crate) fn save_team(&self, repo: &str, team: Option<&str>) {
        self.hub
            .state
            .set_linear_team(repo, team.map(str::to_owned))
            .expect("save the team");
        self.hub.plan.team_saved().expect("the owner runs");
    }

    pub(crate) async fn switch(&self, enabled: bool) {
        self.hub
            .linear
            .set_enabled(&self.hub.state, enabled, &self.hub.state_events)
            .await
            .expect("the switch saves");
    }

    pub(crate) async fn use_key(&self, key: Option<&str>) {
        let key = key.map(|key| Secret::new(key.to_owned()));
        self.hub.linear.swap_key(key, &self.hub.state_events).await;
    }
}

/// A registered folder that is no git repo, so its team is never inferred.
pub(crate) fn folder(id: &str) -> RepoEntry {
    RepoEntry {
        id: id.to_owned(),
        name: id.to_owned(),
        path: Path::new("X:/dev").join(id).to_string_lossy().into_owned(),
        default_branch: None,
        default_use_worktree: false,
        is_git: false,
        appearance: AppearanceOverrides::default(),
        last_agent: None,
        last_spawn_config: None,
    }
}

pub(crate) fn identifiers(board: &PlanBoard) -> Vec<&str> {
    board
        .issues
        .iter()
        .map(|issue| issue.identifier.as_str())
        .collect()
}
