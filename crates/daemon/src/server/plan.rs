//! The Plan board's messages: `WatchPlan` starts and stops a connection's
//! watch with the board's owner task, `SetRepoLinearTeam` saves or forgets a
//! repo's Linear team key and tells it, and `GetPlanBacklog` and `GetPlanIssue`
//! ask the owner task for one team's backlog or one issue's detail.
use super::Hub;
use super::connection::ConnCtx;
use crate::plan_hub::OwnerGone;
use protocol::{ClientMessage, DaemonMessage, error_codes};
use tracing::warn;

/// Handle the Plan messages `dispatch` routes here. None waits: every message
/// only sends the board's owner task a command, so they are applied in the
/// order they came. Every `Error` echoes the `request_id` the message carries;
/// a successful watch or save is answered by the owner's `PlanBoard`, and a
/// backlog or detail ask by the owner's answer.
pub(super) fn handle(hub: &Hub, msg: &ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::SetRepoLinearTeam {
            repo_id,
            team_key,
            request_id,
        } => set_repo_team(hub, repo_id, team_key.as_deref(), request_id.clone(), ctx),
        ClientMessage::WatchPlan { on } => {
            let sent = if *on {
                hub.plan.watch(ctx.connection, ctx.out_tx.clone())
            } else {
                hub.plan.unwatch(ctx.connection)
            };
            answer_gone(sent, None, ctx);
        }
        ClientMessage::GetPlanBacklog {
            team_key,
            request_id,
        } => {
            let sent = hub.plan.backlog(
                ctx.connection,
                team_key.clone(),
                request_id.clone(),
                ctx.out_tx.clone(),
            );
            answer_gone(sent, request_id.clone(), ctx);
        }
        ClientMessage::GetPlanIssue {
            identifier,
            request_id,
        } => {
            let sent = hub.plan.issue(
                ctx.connection,
                identifier.clone(),
                request_id.clone(),
                ctx.out_tx.clone(),
            );
            answer_gone(sent, request_id.clone(), ctx);
        }
        _ => {
            warn!("plan::handle: a message that is not the Plan board's was routed here");
        }
    }
}

/// Answer with an `Error` when `sent` says the board's owner task is gone.
fn answer_gone(sent: Result<(), OwnerGone>, request_id: Option<String>, ctx: &ConnCtx<'_>) {
    if let Err(gone) = sent {
        send_error(ctx, gone.to_string(), error_codes::INTERNAL, request_id);
    }
}

/// Save `team_key` for `repo_id`, or forget it when `None`, refusing an
/// unknown repo, a key the host's Linear teams do not hold, and a save that
/// fails. Success tells the board's owner task, which sends every watcher the
/// board again.
fn set_repo_team(
    hub: &Hub,
    repo_id: &str,
    team_key: Option<&str>,
    request_id: Option<String>,
    ctx: &ConnCtx<'_>,
) {
    let known = hub
        .state
        .with_persisted(|s| s.repos.iter().any(|repo| repo.id == repo_id));
    if !known {
        let message = format!("unknown repo: {repo_id}");
        send_error(ctx, message, error_codes::NOT_FOUND, request_id);
        return;
    }
    let key = match checked_team_key(hub, team_key) {
        Ok(key) => key,
        Err(message) => {
            send_error(ctx, message, error_codes::INVALID_REQUEST, request_id);
            return;
        }
    };
    if let Err(err) = hub.state.set_linear_team(repo_id, key) {
        warn!(
            repo_id = %repo_id,
            error = %format!("{err:#}"),
            "could not save a repo's Linear team"
        );
        send_error(
            ctx,
            "could not save the repo's Linear team".to_owned(),
            error_codes::INTERNAL,
            request_id,
        );
        return;
    }
    answer_gone(hub.plan.team_saved(), request_id, ctx);
}

/// The key to save: `None` when forgetting, else the trimmed, uppercased key
/// when the host's Linear teams hold it.
fn checked_team_key(hub: &Hub, team_key: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = team_key else {
        return Ok(None);
    };
    let key = raw.trim().to_ascii_uppercase();
    let teams = hub.linear.team_keys();
    if teams.is_empty() {
        return Err("this host has not read its Linear teams yet".to_owned());
    }
    if !teams.iter().any(|team| team == &key) {
        return Err(format!("no Linear team {key} in this workspace"));
    }
    Ok(Some(key))
}

fn send_error(ctx: &ConnCtx<'_>, message: String, code: &str, request_id: Option<String>) {
    let _ = ctx.out_tx.send(DaemonMessage::Error {
        message,
        request_id,
        code: Some(code.to_owned()),
    });
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect and panic; failure messages aid debugging"
)]
mod tests {
    use std::path::Path;

    use chrono::Utc;

    use crate::linear::test_support::{Fake, context_reply, keyed};
    use crate::plan_hub::test_support::{Asked, Rig, backlog_issues, detail, issues};
    use crate::server::Hub;
    use crate::server::connection::AuthKind;
    use crate::server::linear::LinearHub;
    use crate::server::test_support::{
        HANG_GUARD, MemClient, ScratchDir, dispatch_all, dispatch_on, dispatch_one,
        enable_plan_hub, hello, mem_session, next_message, repo_entry, test_hub,
    };
    use protocol::{ClientMessage, DaemonMessage, error_codes};

    fn set_team(repo_id: &str, team_key: Option<&str>, request_id: &str) -> ClientMessage {
        ClientMessage::SetRepoLinearTeam {
            repo_id: repo_id.to_owned(),
            team_key: team_key.map(str::to_owned),
            request_id: Some(request_id.to_owned()),
        }
    }

    /// A test hub whose Linear teams are `team_keys`, already read.
    async fn keyed_hub(tag: &str, team_keys: &[&str]) -> (Hub, ScratchDir) {
        let (mut hub, scratch) = test_hub(tag);
        let fake = Fake::with(vec![Ok(context_reply(team_keys, "acme"))]);
        let mut client = keyed(&fake);
        client
            .refresh_context(Utc::now())
            .await
            .expect("the context parses");
        hub.linear = LinearHub::with_client(client);
        enable_plan_hub(&mut hub);
        (hub, scratch)
    }

    fn seed_repo(hub: &Hub, id: &str) {
        hub.state
            .mutate(|s| {
                s.repos
                    .push(repo_entry(id, "alpha", Path::new("X:/dev/alpha")));
            })
            .expect("seed the repo");
    }

    fn assert_error(reply: &DaemonMessage, code: &str, message: &str, request_id: Option<&str>) {
        match reply {
            DaemonMessage::Error {
                message: got_message,
                request_id: got_request_id,
                code: got_code,
            } => {
                assert_eq!(got_message, message);
                assert_eq!(got_request_id.as_deref(), request_id);
                assert_eq!(got_code.as_deref(), Some(code));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn backlog_and_detail_without_an_owner_task_are_internal() {
        let (hub, _scratch) = test_hub("plan-ask-no-owner");
        let cases = [
            (
                ClientMessage::GetPlanBacklog {
                    team_key: "RT".to_owned(),
                    request_id: Some("req-pb".to_owned()),
                },
                Some("req-pb"),
            ),
            (
                ClientMessage::GetPlanIssue {
                    identifier: "RT-1".to_owned(),
                    request_id: Some("req-pi".to_owned()),
                },
                Some("req-pi"),
            ),
        ];
        for (msg, expected_id) in cases {
            let reply = dispatch_one(&hub, msg).await;
            assert_error(
                &reply,
                error_codes::INTERNAL,
                "the Plan board stopped; restart the host's daemon",
                expected_id,
            );
        }
    }

    /// The next `PlanBoard` a connection is sent, past everything else.
    async fn next_board(client: &mut MemClient) -> protocol::PlanBoard {
        loop {
            let message = tokio::time::timeout(HANG_GUARD, client.next(true))
                .await
                .expect("hung: no board arrived")
                .expect("the connection is open");
            if let DaemonMessage::PlanBoard { board } = message {
                return board;
            }
        }
    }

    #[tokio::test]
    async fn watching_without_an_owner_task_is_internal() {
        let (hub, _scratch) = test_hub("plan-no-owner");
        for on in [true, false] {
            let reply = dispatch_one(&hub, ClientMessage::WatchPlan { on }).await;
            assert_error(
                &reply,
                error_codes::INTERNAL,
                "the Plan board stopped; restart the host's daemon",
                None,
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_saved_team_pushes_the_board_to_a_watcher() {
        let mut rig = Rig::new("plan-dispatch-save", &[("r1", Some("RT"))]).await;
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        dispatch_on(&rig.hub, ClientMessage::WatchPlan { on: true }, 7, &out_tx).await;
        let first = next_message(&mut out_rx).await;
        let _parked = rig.next_call(Asked::Open).await;

        let reply = dispatch_all(&rig.hub, set_team("r1", Some("CITY"), "req-save")).await;

        assert!(reply.is_empty(), "the board is the answer: {reply:?}");
        let second = next_message(&mut out_rx).await;
        let teams: Vec<Option<String>> = [first, second]
            .iter()
            .map(|message| match message {
                DaemonMessage::PlanBoard { board } => board.repos[0].team_key.clone(),
                other => panic!("unexpected message: {other:?}"),
            })
            .collect();
        assert_eq!(teams, [Some("RT".to_owned()), Some("CITY".to_owned())]);
    }

    /// A connection that goes without an unwatch leaves no watcher, so the
    /// next request is the one a later watcher's read makes, long after a
    /// refresh was due.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_connection_stops_the_reads() {
        let mut rig = Rig::new("plan-dropped", &[("r1", Some("RT"))]).await;
        let token = rig.hub.auth_token.clone();
        let (mut client, session) = mem_session(&rig.hub, AuthKind::Local);
        client.send(&hello(&token, None));
        client.send(&ClientMessage::WatchPlan { on: true });
        assert!(next_board(&mut client).await.fetched_at.is_none());
        rig.serve(&["RT-1"], &[]).await;
        assert_eq!(next_board(&mut client).await.issues.len(), 1);

        drop(client);
        session.await.expect("the connection ends");
        rig.pass_without_a_request(600).await;

        let mut later = rig.watch(9);
        later.board().await;
        let call = rig.next_call(Asked::Open).await;
        assert_eq!(call.at.as_secs(), 600, "no request came before");
        call.answer(issues(&["RT-1"]));
    }

    #[tokio::test]
    async fn saving_a_team_stores_the_uppercased_key() {
        let (hub, _scratch) = keyed_hub("plan-save-team", &["RT"]).await;
        seed_repo(&hub, "repo-1");

        let reply = dispatch_all(&hub, set_team("repo-1", Some(" rt "), "req-save")).await;

        assert!(
            reply.is_empty(),
            "a successful save sends no reply: {reply:?}"
        );
        assert_eq!(
            hub.state.linear_teams().get("repo-1").map(String::as_str),
            Some("RT")
        );
    }

    #[tokio::test]
    async fn forgetting_a_team_removes_the_saved_key() {
        let (hub, _scratch) = keyed_hub("plan-forget-team", &["RT"]).await;
        seed_repo(&hub, "repo-1");
        dispatch_all(&hub, set_team("repo-1", Some("RT"), "req-save")).await;

        let reply = dispatch_all(&hub, set_team("repo-1", None, "req-forget")).await;

        assert!(reply.is_empty(), "forgetting sends no reply: {reply:?}");
        assert!(
            hub.state.linear_teams().is_empty(),
            "the saved key is forgotten"
        );
    }

    #[tokio::test]
    async fn saving_a_team_for_an_unknown_repo_is_not_found() {
        let (hub, _scratch) = keyed_hub("plan-unknown-repo", &["RT"]).await;

        let reply = dispatch_one(&hub, set_team("ghost", Some("RT"), "req-404")).await;

        assert_error(
            &reply,
            error_codes::NOT_FOUND,
            "unknown repo: ghost",
            Some("req-404"),
        );
    }

    #[tokio::test]
    async fn saving_a_team_the_host_does_not_know_is_invalid() {
        let (hub, _scratch) = keyed_hub("plan-unknown-team", &["RT"]).await;
        seed_repo(&hub, "repo-1");

        let reply = dispatch_one(&hub, set_team("repo-1", Some(" nope "), "req-bad")).await;

        assert_error(
            &reply,
            error_codes::INVALID_REQUEST,
            "no Linear team NOPE in this workspace",
            Some("req-bad"),
        );
    }

    #[tokio::test]
    async fn saving_a_team_before_the_teams_are_read_is_invalid() {
        let (hub, _scratch) = test_hub("plan-no-teams");
        seed_repo(&hub, "repo-1");

        let reply = dispatch_one(&hub, set_team("repo-1", Some("RT"), "req-early")).await;

        assert_error(
            &reply,
            error_codes::INVALID_REQUEST,
            "this host has not read its Linear teams yet",
            Some("req-early"),
        );
    }

    #[tokio::test]
    async fn a_team_that_cannot_be_saved_is_internal() {
        let (hub, _scratch) = keyed_hub("plan-team-unsaved", &["RT"]).await;
        seed_repo(&hub, "repo-1");
        let _ = std::fs::remove_file(&hub.dirs.state_file);
        std::fs::create_dir_all(hub.dirs.state_file.join("blocker"))
            .expect("a folder where state.json goes");

        let reply = dispatch_one(&hub, set_team("repo-1", Some("RT"), "req-fail")).await;

        assert_error(
            &reply,
            error_codes::INTERNAL,
            "could not save the repo's Linear team",
            Some("req-fail"),
        );
        assert!(
            hub.state.linear_teams().is_empty(),
            "a failed save stores nothing"
        );
    }

    async fn next_matching(
        client: &mut MemClient,
        matches: impl Fn(&DaemonMessage) -> bool,
    ) -> DaemonMessage {
        loop {
            let message = tokio::time::timeout(HANG_GUARD, client.next(true))
                .await
                .expect("hung: no message arrived")
                .expect("the connection is open");
            if matches(&message) {
                return message;
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_closing_asker_drops_its_waiter_and_the_other_is_answered() {
        let mut rig = Rig::new("plan-close-ask", &[("r1", Some("RT"))]).await;
        let token = rig.hub.auth_token.clone();
        let (client, session) = mem_session(&rig.hub, AuthKind::Local);
        client.send(&hello(&token, None));
        client.send(&ClientMessage::GetPlanIssue {
            identifier: "RT-1".to_owned(),
            request_id: Some("a".to_owned()),
        });
        let call = rig.next_call(Asked::Detail).await;
        let mut other = Rig::asker(1000);
        rig.ask_issue(&other, "RT-1", Some("b"));
        rig.hub.plan.settled().await;

        drop(client);
        let ended = tokio::time::timeout(HANG_GUARD, session)
            .await
            .expect("hung: the connection did not end");
        ended.expect("the connection task ends");

        call.answer(detail("RT-1"));
        let reply = other.reply().await;
        assert!(
            matches!(
                reply,
                DaemonMessage::PlanIssueDetail {
                    request_id: Some(ref id),
                    ref detail,
                } if id == "b" && detail.issue.identifier == "RT-1"
            ),
            "{reply:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn unwatching_leaves_a_parked_ask_answered() {
        let mut rig = Rig::new("plan-unwatch-ask", &[("r1", Some("RT"))]).await;
        let token = rig.hub.auth_token.clone();
        let (mut client, session) = mem_session(&rig.hub, AuthKind::Local);
        client.send(&hello(&token, None));
        client.send(&ClientMessage::WatchPlan { on: true });
        assert!(next_board(&mut client).await.fetched_at.is_none());
        let board_open = rig.next_call(Asked::Open).await;

        client.send(&ClientMessage::GetPlanBacklog {
            team_key: "RT".to_owned(),
            request_id: Some("b1".to_owned()),
        });
        let call = rig.next_call(Asked::Backlog).await;
        client.send(&ClientMessage::WatchPlan { on: false });
        client.send(&ClientMessage::GetPlanIssue {
            identifier: "RT-x".to_owned(),
            request_id: Some("sync".to_owned()),
        });
        let sync = next_matching(&mut client, |message| {
            matches!(message, DaemonMessage::Error { request_id: Some(id), .. } if id == "sync")
        })
        .await;
        assert!(
            matches!(&sync, DaemonMessage::Error { code: Some(code), .. } if code == error_codes::INVALID_REQUEST),
            "{sync:?}"
        );

        call.answer(backlog_issues(&["RT-1"]));
        let reply = next_matching(&mut client, |message| {
            matches!(message, DaemonMessage::PlanBacklog { .. })
        })
        .await;
        assert!(
            matches!(
                reply,
                DaemonMessage::PlanBacklog {
                    request_id: Some(ref id),
                    ref issues,
                    ..
                } if id == "b1" && issues.len() == 1 && issues[0].identifier == "RT-1"
            ),
            "{reply:?}"
        );

        board_open.answer(issues(&["RT-1"]));
        rig.next_call(Asked::Done).await.answer(issues(&[]));
        drop(client);
        session.await.expect("the connection ends");
    }
}
