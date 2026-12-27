//! Why there is no board, and which reason wins.

use std::sync::Arc;

use protocol::{LinearKeyState, PlanBoard, PlanProblem, PlanTeamSource};
use serde_json::Value;

use crate::plan_hub::board::feed_problem;
use crate::plan_hub::test_support::{Asked, Rig, Viewer, identifiers, spent, status, team_list};
use crate::server::linear::LinearFeed;

const ONE: &[(&str, Option<&str>)] = &[("r1", Some("RT"))];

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

const LIMITED: &str = "Linear's rate limit is used up";

/// Meet the limit with a request of the Linear hub's own, lasting 300 s.
async fn meet_the_limit(rig: &mut Rig) {
    let linear = Arc::clone(&rig.hub.linear);
    let events = rig.hub.state_events.clone();
    let holder = tokio::spawn(async move { linear.request(&["RT-9".to_owned()], &events).await });
    let held = rig.next_call(Asked::Other).await;
    held.answer(spent(status(500, Value::Null), rig.clock, 300));
    assert!(holder.await.is_ok(), "the hub's request ends");
    rig.hub.plan.settled().await;
}

/// The first board `viewer` is sent that says why its read failed.
async fn failed_board(viewer: &mut Viewer) -> PlanBoard {
    loop {
        let board = viewer.board().await;
        if board.error.is_some() {
            return board;
        }
    }
}

fn assert_limited(board: &PlanBoard) {
    assert_eq!(board.error.as_deref(), Some(LIMITED));
    assert_eq!(board.issues.len(), 0);
    assert_eq!(board.fetched_at, None);
}

#[tokio::test(start_paused = true)]
async fn a_first_read_whose_team_list_is_limited_says_so() {
    let mut rig = Rig::without_team_list("plan-held-teams", ONE).await;
    let mut viewer = rig.watch(1);
    rig.next_call(Asked::Teams)
        .await
        .answer(spent(status(429, Value::Null), rig.clock, 300));

    assert_limited(&failed_board(&mut viewer).await);
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_first_read_refused_the_key_after_a_spent_team_list_says_so() {
    let mut rig = Rig::without_team_list("plan-held-loan", ONE).await;
    let mut viewer = rig.watch(1);
    rig.next_call(Asked::Teams)
        .await
        .answer(spent(team_list(&["RT"]), rig.clock, 300));

    assert_limited(&failed_board(&mut viewer).await);
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_plan_opened_during_the_wait_says_so() {
    let mut rig = Rig::new("plan-held-open", ONE).await;
    meet_the_limit(&mut rig).await;
    let mut viewer = rig.watch(1);

    assert_limited(&failed_board(&mut viewer).await);
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_held_read_keeps_the_copy_with_no_error() {
    let mut rig = Rig::new("plan-held-copy", ONE).await;
    let mut viewer = rig.viewer_of(&["RT-1"]).await;
    meet_the_limit(&mut rig).await;
    rig.pass(61).await;
    rig.no_call();

    let mut second = rig.watch(2);
    let board = second.board().await;
    assert_eq!(identifiers(&board), ["RT-1"]);
    assert_eq!(board.error, None);
    assert!(viewer.unread().iter().all(|board| board.error.is_none()));
}

#[tokio::test(start_paused = true)]
async fn a_held_read_keeps_the_failure_it_had() {
    let mut rig = Rig::new("plan-held-failure", ONE).await;
    let mut viewer = rig.watch(1);
    rig.next_call(Asked::Open)
        .await
        .answer(status(500, Value::Null));
    let failed = failed_board(&mut viewer).await;
    assert_eq!(failed.error.as_deref(), Some("Linear answered HTTP 500"));
    meet_the_limit(&mut rig).await;
    rig.pass(61).await;
    rig.no_call();

    let mut second = rig.watch(2);
    let board = second.board().await;
    assert_eq!(board.error, failed.error);
    assert!(
        viewer
            .unread()
            .iter()
            .all(|board| board.error == failed.error)
    );
}

#[tokio::test(start_paused = true)]
async fn the_read_after_the_reset_clears_the_limit() {
    let mut rig = Rig::without_team_list("plan-held-reset", ONE).await;
    let mut viewer = rig.watch(1);
    rig.next_call(Asked::Teams)
        .await
        .answer(spent(status(429, Value::Null), rig.clock, 300));
    assert_limited(&failed_board(&mut viewer).await);

    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.at.as_secs(), 300);
    call.answer(team_list(&["RT"]));
    rig.serve(&["RT-1"], &[]).await;

    let board = loop {
        let board = viewer.board().await;
        if board.fetched_at.is_some() {
            break board;
        }
    };
    assert_eq!(identifiers(&board), ["RT-1"]);
    assert_eq!(board.error, None);
}
