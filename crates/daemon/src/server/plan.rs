//! The Plan board's messages on a daemon that serves no board: every Plan
//! message is refused with `unsupported_message`, since this host lists no
//! Plan board feature.
use super::connection::ConnCtx;
use protocol::{ClientMessage, DaemonMessage, error_codes};
use tracing::warn;

/// The `Error` every Plan message gets on a daemon that serves no board.
pub(super) const NO_PLAN_BOARD: &str = "this host serves no Plan board";

/// Handle the Plan messages `dispatch` routes here: each is answered with an
/// `Error` saying this host serves no Plan board, echoing the `request_id`
/// the message carries.
pub(super) fn handle(msg: &ClientMessage, ctx: &ConnCtx<'_>) {
    let request_id = match msg {
        ClientMessage::WatchPlan { .. } => None,
        ClientMessage::GetPlanBacklog { request_id, .. }
        | ClientMessage::GetPlanIssue { request_id, .. }
        | ClientMessage::SetRepoLinearTeam { request_id, .. } => request_id.clone(),
        _ => {
            warn!("plan::handle: a message that is not the Plan board's was routed here");
            return;
        }
    };
    let _ = ctx.out_tx.send(DaemonMessage::Error {
        message: NO_PLAN_BOARD.to_owned(),
        request_id,
        code: Some(error_codes::UNSUPPORTED_MESSAGE.to_owned()),
    });
}

#[cfg(test)]
#[expect(
    clippy::panic,
    reason = "tests assert preconditions with panic; failure messages aid debugging"
)]
mod tests {
    use super::NO_PLAN_BOARD;
    use crate::server::test_support::{dispatch_one, test_hub};
    use protocol::{ClientMessage, DaemonMessage, error_codes};

    #[tokio::test]
    async fn every_plan_message_is_refused_as_unsupported() {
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
            (
                ClientMessage::SetRepoLinearTeam {
                    repo_id: "repo-1".to_owned(),
                    team_key: Some("RT".to_owned()),
                    request_id: Some("req-st".to_owned()),
                },
                Some("req-st"),
            ),
        ];
        for (msg, expected_id) in cases {
            let reply = dispatch_one(&hub, msg).await;
            match &reply {
                DaemonMessage::Error {
                    message,
                    request_id,
                    code,
                } => {
                    assert_eq!(message, NO_PLAN_BOARD);
                    assert_eq!(request_id.as_deref(), expected_id);
                    assert_eq!(code.as_deref(), Some(error_codes::UNSUPPORTED_MESSAGE));
                }
                other => panic!("unexpected reply: {other:?}"),
            }
        }
    }
}
