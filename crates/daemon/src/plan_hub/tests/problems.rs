//! Why there is no board, and which reason wins.

use protocol::{LinearKeyState, PlanBoard, PlanProblem, PlanTeamSource};
use serde_json::Value;

use crate::plan_hub::board::feed_problem;
use crate::plan_hub::test_support::{Asked, Rig, identifiers, status, team_list};
use crate::server::linear::LinearFeed;

fn assert_problem(board: &PlanBoard, problem: &PlanProblem, repos: usize) {
    assert_eq!(board.problem.as_ref(), Some(problem));
    assert_eq!(board.repos.len(), repos);
    assert_eq!(board.issues.len(), 0);
    assert_eq!(board.projects.len(), 0);
    assert_eq!(board.fetched_at, None);
}

#[test]
fn the_reasons_rank_offline_off_no_key_rejected() {
    let feed = |offline, enabled, key| LinearFeed {
        generation: 0,
        offline,
        enabled,
        key,
        team_keys: Vec::new(),
        teams_read: false,
    };
    let cases = [
        (
            feed(true, false, LinearKeyState::Missing),
            Some(PlanProblem::Offline),
        ),
        (
            feed(false, false, LinearKeyState::Rejected),
            Some(PlanProblem::Off),
        ),
        (
            feed(false, true, LinearKeyState::Missing),
            Some(PlanProblem::NoKey),
        ),
        (
            feed(false, true, LinearKeyState::Unreachable),
            Some(PlanProblem::NoKey),
        ),
        (
            feed(false, true, LinearKeyState::Rejected),
            Some(PlanProblem::KeyRejected),
        ),
        (feed(false, true, LinearKeyState::Stored), None),
        (feed(false, true, LinearKeyState::Environment), None),
    ];
    for (feed, expected) in cases {
        assert_eq!(feed_problem(&feed), expected, "{feed:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_switch_turned_off_shows_off_and_turned_on_reads_again() {
    let mut rig = Rig::new("plan-off", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.viewer_of(&["RT-1"]).await;

    rig.switch(false).await;
    assert_problem(&viewer.board().await, &PlanProblem::Off, 1);
    rig.pass(100).await;
    rig.switch(true).await;

    assert_eq!(identifiers(&viewer.board().await), ["RT-1"], "the copy");
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 100, "no request while off");
}

#[tokio::test(start_paused = true)]
async fn a_host_with_no_key_shows_it_and_asks_nothing() {
    let mut rig = Rig::new("plan-no-key", &[("r1", Some("RT")), ("r2", None)]).await;
    rig.use_key(None).await;
    let mut viewer = rig.watch(1);

    assert_problem(&viewer.board().await, &PlanProblem::NoKey, 2);
    // Off comes before no key.
    rig.switch(false).await;
    assert_problem(&viewer.board().await, &PlanProblem::Off, 2);
    rig.switch(true).await;
    assert_problem(&viewer.board().await, &PlanProblem::NoKey, 2);
    rig.pass(200).await;

    rig.use_key(Some("key-b")).await;
    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.at.as_secs(), 200, "the first request");
}

#[tokio::test(start_paused = true)]
async fn a_refused_key_shows_it_until_the_key_changes() {
    let mut rig = Rig::new("plan-refused", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    rig.next_call(Asked::Open)
        .await
        .answer(status(401, Value::Null));

    assert_problem(&viewer.board().await, &PlanProblem::KeyRejected, 1);
    // A refused key comes before no teams.
    rig.save_team("r1", None);
    let board = viewer.board().await;
    assert_problem(&board, &PlanProblem::KeyRejected, 1);
    assert_eq!(board.repos[0].source, PlanTeamSource::None);
    rig.pass(200).await;

    rig.use_key(Some("key-b")).await;
    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.at.as_secs(), 200, "no request with the refused key");
}

#[tokio::test(start_paused = true)]
async fn no_repo_with_a_team_shows_no_teams_and_asks_nothing() {
    let mut rig = Rig::new("plan-no-teams", &[("r1", None)]).await;
    let mut viewer = rig.watch(1);

    assert_problem(&viewer.board().await, &PlanProblem::NoTeams, 1);
    rig.pass(200).await;
    rig.save_team("r1", Some("RT"));

    let board = viewer.board().await;
    assert_eq!(board.problem, None);
    assert_eq!(board.repos[0].source, PlanTeamSource::Saved);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 200, "the first request");
}

#[tokio::test(start_paused = true)]
async fn no_teams_is_said_only_once_the_team_list_was_fetched() {
    let mut rig = Rig::without_team_list("plan-teams-unread", &[("r1", None)]).await;
    let mut viewer = rig.watch(1);
    assert_eq!(viewer.board().await.problem, None, "still loading");
    rig.next_call(Asked::Teams)
        .await
        .answer(status(500, Value::Null));
    let board = viewer.board().await;
    assert_eq!(board.problem, None);
    assert_eq!(
        board.error.as_deref(),
        Some("Linear's teams could not be read")
    );

    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.at.as_secs(), 60);
    call.answer(team_list(&["RT"]));

    assert_problem(&viewer.board().await, &PlanProblem::NoTeams, 1);
}
