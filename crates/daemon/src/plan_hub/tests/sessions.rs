//! The live sessions joined to the board's issues.

use protocol::{PlanBoard, SessionMember, SessionStatus};

use crate::plan_hub::test_support::{Asked, Rig};
use crate::server::test_support::idle_record;
use crate::session::EVENT_BROADCAST_CAPACITY;

/// The ids of the sessions `board` lists on `identifier`.
fn working_on<'a>(board: &'a PlanBoard, identifier: &str) -> Vec<&'a str> {
    board
        .issues
        .iter()
        .filter(|issue| issue.identifier == identifier)
        .flat_map(|issue| issue.session_ids.iter().map(String::as_str))
        .collect()
}

fn title(rig: &Rig, id: &str, title: &str) {
    rig.hub
        .sessions
        .update(id, |record| record.terminal_title = Some(title.to_owned()));
}

#[tokio::test(start_paused = true)]
async fn a_session_is_listed_while_it_names_the_issue_and_lives() {
    let mut rig = Rig::new("plan-session-life", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.viewer_of(&["RT-1"]).await;
    let _parked = rig.next_call(Asked::Open).await;

    rig.hub.sessions.insert(idle_record("s1"));
    rig.pass(2).await;
    assert!(viewer.unread().is_empty(), "it names no issue yet");

    rig.hub.sessions.update("s1", |record| {
        record.user_label = Some("RT-1 the fix".to_owned());
    });
    assert_eq!(working_on(&viewer.board().await, "RT-1"), ["s1"]);

    rig.hub
        .sessions
        .update("s1", |record| record.status = SessionStatus::Stopped);
    assert_eq!(working_on(&viewer.board().await, "RT-1").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn every_members_branch_counts_and_the_ids_are_sorted() {
    let mut rig = Rig::new("plan-session-branch", &[("r1", Some("RT"))]).await;
    let member = |branch: &str| SessionMember {
        repo_id: "r1".to_owned(),
        repo_name: "r1".to_owned(),
        branch: branch.to_owned(),
        worktree_path: "X:/dev/none".to_owned(),
        start_sha: None,
    };
    let mut second = idle_record("s2");
    second.members = vec![member("main"), member("rt-1-fix")];
    rig.hub.sessions.insert(second);
    let mut first = idle_record("s1");
    first.terminal_title = Some("on RT-1 now".to_owned());
    rig.hub.sessions.insert(first);
    let mut viewer = rig.watch(1);
    viewer.board().await;

    rig.serve(&["RT-1", "RT-2"], &[]).await;

    let board = viewer.board().await;
    assert_eq!(working_on(&board, "RT-1"), ["s1", "s2"]);
    assert_eq!(working_on(&board, "RT-2").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn many_title_changes_within_a_second_are_one_push() {
    let mut rig = Rig::new("plan-session-burst", &[("r1", Some("RT"))]).await;
    rig.hub.sessions.insert(idle_record("s1"));
    let mut viewer = rig.viewer_of(&["RT-1", "RT-2"]).await;
    let _parked = rig.next_call(Asked::Open).await;

    for change in 0..50 {
        title(&rig, "s1", &format!("RT-{} step {change}", change % 2 + 1));
        tokio::time::advance(std::time::Duration::from_millis(10)).await;
        rig.hub.plan.settled().await;
    }
    rig.pass(5).await;

    let boards = viewer.unread();
    assert_eq!(boards.len(), 1, "{boards:?}");
    assert_eq!(working_on(&boards[0], "RT-2"), ["s1"], "the last title");
    assert_eq!(working_on(&boards[0], "RT-1").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_session_stream_that_overflowed_still_joins_the_last_title() {
    let mut rig = Rig::new("plan-session-lagged", &[("r1", Some("RT"))]).await;
    rig.hub.sessions.insert(idle_record("s1"));
    let mut viewer = rig.viewer_of(&["RT-1"]).await;
    let _parked = rig.next_call(Asked::Open).await;

    // No await between them, so the stream drops the title's update before the
    // hub reads it, and what is left says nothing of a changed session.
    title(&rig, "s1", "RT-1 at last");
    for _ in 0..=EVENT_BROADCAST_CAPACITY {
        rig.hub.sessions.announce_agent_exited("s1");
    }

    assert_eq!(working_on(&viewer.board().await, "RT-1"), ["s1"]);
}
