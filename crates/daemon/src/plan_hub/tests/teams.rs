//! The repos and their teams changing under a watched board.

use std::collections::BTreeMap;

use protocol::{PlanRepo, PlanTeamSource};

use crate::plan_hub::board::{InferredTeams, Stamp};
use crate::plan_hub::test_support::{Asked, Rig, finished, folder, identifiers, issues};
use crate::server::linear::LinearFeed;

const TWO: &[(&str, Option<&str>)] = &[("r1", Some("RT")), ("r2", Some("CITY"))];

#[tokio::test(start_paused = true)]
async fn the_same_repos_broadcast_again_start_no_read() {
    let mut rig = Rig::new("plan-same-repos", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.viewer_of(&["RT-1"]).await;
    rig.pass(10).await;

    rig.change_repos(|repos| repos[0].name = "renamed".to_owned());
    rig.hub.plan.settled().await;

    assert!(viewer.unread().is_empty(), "nothing on the board changed");
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 60, "the refresh, not a new read");
}

#[tokio::test(start_paused = true)]
async fn a_removed_repo_leaves_the_board_at_once() {
    let mut rig = Rig::new("plan-repo-removed", TWO).await;
    let mut viewer = rig.viewer_of(&["CITY-1", "RT-1"]).await;

    rig.change_repos(|repos| repos.retain(|repo| repo.id == "r1"));

    let board = viewer.board().await;
    assert_eq!(board.repos.len(), 1);
    assert_eq!(identifiers(&board), ["RT-1"]);
    assert_eq!(board.projects.len(), 1);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 0);
    assert_eq!(call.teams, ["RT"]);
}

#[tokio::test(start_paused = true)]
async fn a_saved_team_leaves_the_old_teams_issues_out_at_once() {
    let mut rig = Rig::new("plan-team-saved", TWO).await;
    let mut viewer = rig.viewer_of(&["CITY-1", "RT-1"]).await;

    rig.save_team("r2", Some("RT"));

    let board = viewer.board().await;
    assert_eq!(board.repos[1].team_key.as_deref(), Some("RT"));
    assert_eq!(identifiers(&board), ["RT-1"]);
    assert_eq!(rig.next_call(Asked::Open).await.teams, ["RT"]);
}

#[tokio::test(start_paused = true)]
async fn a_forgotten_team_leaves_its_issues_out_at_once() {
    let mut rig = Rig::new("plan-team-forgotten", TWO).await;
    let mut viewer = rig.viewer_of(&["CITY-1", "RT-1"]).await;

    rig.save_team("r2", None);

    let board = viewer.board().await;
    assert_eq!(board.repos[1].team_key, None);
    assert_eq!(board.repos[1].source, PlanTeamSource::None);
    assert_eq!(identifiers(&board), ["RT-1"]);
    assert_eq!(rig.next_call(Asked::Open).await.teams, ["RT"]);
}

#[tokio::test(start_paused = true)]
async fn a_team_saved_again_pushes_the_same_board_and_reads() {
    let mut rig = Rig::new("plan-team-same", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.viewer_of(&["RT-1"]).await;
    rig.watch_again(&viewer);
    rig.hub.plan.settled().await;
    assert!(viewer.unread().is_empty(), "an equal board is skipped");

    rig.save_team("r1", Some("RT"));

    assert_eq!(identifiers(&viewer.board().await), ["RT-1"]);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_team_added_reads_the_done_issues_again_for_both() {
    let mut rig = Rig::new("plan-team-added", &[("r1", Some("RT")), ("r2", None)]).await;
    let _viewer = rig.viewer_of(&["RT-1"]).await;

    rig.save_team("r2", Some("CITY"));

    let open = rig.next_call(Asked::Open).await;
    assert_eq!(open.teams, ["CITY", "RT"]);
    open.answer(issues(&["CITY-1", "RT-1"]));
    let done = rig.next_call(Asked::Done).await;
    assert_eq!(done.teams, ["CITY", "RT"]);
}

/// The stamp of one git repo at `path` in a workspace of `team_keys`.
fn git_stamp(path: &str, team_keys: &[&str]) -> Stamp {
    let mut repo = folder("r1");
    path.clone_into(&mut repo.path);
    repo.is_git = true;
    let feed = LinearFeed {
        generation: 0,
        offline: false,
        enabled: true,
        key: protocol::LinearKeyState::Stored,
        team_keys: team_keys.iter().map(|key| (*key).to_owned()).collect(),
        teams_read: true,
    };
    Stamp::of(&feed, BTreeMap::new(), &[repo])
}

#[test]
fn an_inferred_team_holds_for_its_path_while_the_team_exists() {
    let stamp = git_stamp("X:/a", &["RT"]);
    let mut inferred = InferredTeams::default();
    assert!(!inferred.list(&stamp).settled, "no read inferred it yet");

    inferred.learn(
        &stamp,
        &[PlanRepo {
            repo_id: "r1".to_owned(),
            team_key: Some("RT".to_owned()),
            source: PlanTeamSource::Inferred,
        }],
    );

    let cases = [
        (stamp, Some("RT"), true),
        (git_stamp("X:/a", &["RT", "CITY"]), Some("RT"), false),
        (git_stamp("X:/a", &["CITY"]), None, false),
        (git_stamp("X:/b", &["RT"]), None, false),
    ];
    for (stamp, team, settled) in cases {
        let list = inferred.list(&stamp);
        assert_eq!(list.repos[0].team_key.as_deref(), team, "{stamp:?}");
        assert_eq!(list.settled, settled, "{stamp:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_newly_inferred_team_reads_done_again() {
    let mut rig = Rig::new("plan-newly-inferred", &[("r1", Some("RT")), ("r2", None)]).await;
    rig.infer("r2", None);
    let mut viewer = rig.viewer_of(&["RT-1"]).await;

    // No input changes: the refresh finds the team in the repo's history.
    rig.infer("r2", Some("CITY"));

    let open = rig.next_call(Asked::Open).await;
    assert_eq!(open.at.as_secs(), 60);
    assert_eq!(open.teams, ["CITY", "RT"]);
    open.answer(issues(&["CITY-1", "RT-1"]));
    let done = rig.next_call(Asked::Done).await;
    assert_eq!(done.at.as_secs(), 60);
    assert_eq!(done.teams, ["CITY", "RT"]);
    done.answer(finished(&["CITY-2"]));
    assert_eq!(
        identifiers(&viewer.board().await),
        ["CITY-1", "RT-1", "CITY-2"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_team_no_longer_inferred_reads_done_again() {
    let mut rig = Rig::new("plan-no-more-inferred", &[("r1", Some("RT")), ("r2", None)]).await;
    rig.infer("r2", Some("CITY"));
    let _viewer = rig.viewer_of(&["RT-1"]).await;

    rig.infer("r2", None);

    rig.next_call(Asked::Open).await.answer(issues(&["RT-1"]));
    let done = rig.next_call(Asked::Done).await;
    assert_eq!(done.at.as_secs(), 60);
    assert_eq!(done.teams, ["RT"]);
}

#[tokio::test(start_paused = true)]
async fn the_same_teams_in_another_order_keep_the_done_copy() {
    let mut rig = Rig::new("plan-teams-swapped", &[("r1", None), ("r2", None)]).await;
    rig.infer("r1", Some("RT"));
    rig.infer("r2", Some("CITY"));
    let _viewer = rig.viewer_of(&["RT-1"]).await;

    rig.infer("r1", Some("CITY"));
    rig.infer("r2", Some("RT"));

    rig.next_call(Asked::Open).await.answer(issues(&["RT-1"]));
    let next = rig.next_call(Asked::Open).await;
    assert_eq!(next.at.as_secs(), 120, "no done read between");
}
