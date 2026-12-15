//! The Plan board's messages on a daemon that serves no board: a repo's
//! Linear team key is saved or forgotten by `SetRepoLinearTeam`, and every
//! board message is refused with `unsupported_message`, since this host lists
//! no Plan board feature.
use super::Hub;
use super::connection::ConnCtx;
use protocol::{ClientMessage, DaemonMessage, error_codes};
use tracing::warn;

/// The `Error` every board message gets on a daemon that serves no board.
pub(super) const NO_PLAN_BOARD: &str = "this host serves no Plan board";

/// Handle the Plan messages `dispatch` routes here: `SetRepoLinearTeam` saves
/// or forgets a repo's Linear team key, and each board message is answered
/// with an `Error` saying this host serves no Plan board. Every `Error` echoes
/// the `request_id` the message carries; a successful save sends no reply.
pub(super) fn handle(hub: &Hub, msg: &ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::SetRepoLinearTeam {
            repo_id,
            team_key,
            request_id,
        } => set_repo_team(hub, repo_id, team_key.as_deref(), request_id.clone(), ctx),
        ClientMessage::WatchPlan { .. }
        | ClientMessage::GetPlanBacklog { .. }
        | ClientMessage::GetPlanIssue { .. } => refuse(msg, ctx),
        _ => {
            warn!("plan::handle: a message that is not the Plan board's was routed here");
        }
    }
}

/// Answer a board message with `unsupported_message`, echoing `request_id`.
fn refuse(msg: &ClientMessage, ctx: &ConnCtx<'_>) {
    let request_id = match msg {
        ClientMessage::GetPlanBacklog { request_id, .. }
        | ClientMessage::GetPlanIssue { request_id, .. } => request_id.clone(),
        _ => None,
    };
    send_error(
        ctx,
        NO_PLAN_BOARD.to_owned(),
        error_codes::UNSUPPORTED_MESSAGE,
        request_id,
    );
}

/// Save `team_key` for `repo_id`, or forget it when `None`, refusing an
/// unknown repo, a key the host's Linear teams do not hold, and a save that
/// fails. Success sends nothing.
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
    }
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

    use super::NO_PLAN_BOARD;
    use crate::linear::test_support::{Fake, context_reply, keyed};
    use crate::server::Hub;
    use crate::server::linear::LinearHub;
    use crate::server::test_support::{
        ScratchDir, dispatch_all, dispatch_one, repo_entry, test_hub,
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
    async fn the_board_messages_are_refused_as_unsupported() {
        let (hub, _scratch) = test_hub("plan-unsupported");
        let cases = [
            (ClientMessage::WatchPlan { on: true }, None),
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
                error_codes::UNSUPPORTED_MESSAGE,
                NO_PLAN_BOARD,
                expected_id,
            );
        }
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
}
