//! Inputs and watchers changing while a read is under way: each request waits
//! until the test answers it.

use std::sync::Arc;

use protocol::{LinearKeyState, PlanProblem};
use serde_json::Value;

use crate::linear::test_support::KEY;
use crate::plan_hub::test_support::{
    Asked, Rig, identifiers, issues, page, spent, status, team_list,
};

const ONE: &[(&str, Option<&str>)] = &[("r1", Some("RT"))];

#[tokio::test(start_paused = true)]
async fn a_read_under_the_old_key_never_reaches_the_board() {
    let mut rig = Rig::new("plan-race-key", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let old = rig.next_call(Asked::Open).await;
    assert_eq!(old.key, KEY);

    rig.use_key(Some("key-b")).await;
    let teams = rig.next_call(Asked::Teams).await;
    assert_eq!(teams.key, "key-b");
    old.answer(issues(&["RT-66"]));
    teams.answer(team_list(&["RT"]));
    rig.serve(&["RT-1"], &[]).await;

    let board = viewer.board().await;
    assert_eq!(identifiers(&board), ["RT-1"]);
    rig.hub.plan.settled().await;
    assert!(viewer.unread().is_empty(), "one board, of the new key");
}

#[tokio::test(start_paused = true)]
async fn a_copy_of_the_old_key_leaves_the_board_with_it() {
    let mut rig = Rig::new("plan-race-copy", ONE).await;
    let mut viewer = rig.viewer_of(&["RT-66"]).await;

    rig.use_key(Some("key-b")).await;

    let board = viewer.board().await;
    assert_eq!(board.issues.len(), 0);
    assert_eq!(board.fetched_at, None, "the new key's board is loading");
}

#[tokio::test(start_paused = true)]
async fn an_old_keys_refusal_does_not_refuse_the_new_one() {
    let mut rig = Rig::new("plan-race-refusal", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let old = rig.next_call(Asked::Open).await;

    rig.use_key(Some("key-b")).await;
    let teams = rig.next_call(Asked::Teams).await;
    old.answer(status(401, Value::Null));
    teams.answer(team_list(&["RT"]));
    rig.serve(&["RT-1"], &[]).await;

    let board = viewer.board().await;
    assert_eq!(board.problem, None);
    assert_eq!(identifiers(&board), ["RT-1"]);
    let feed = rig.hub.linear.feed();
    assert_eq!(feed.borrow().key, LinearKeyState::Stored);
}

#[tokio::test(start_paused = true)]
async fn a_new_key_before_any_team_list_starts_a_new_read() {
    let mut rig = Rig::without_team_list("plan-race-no-list", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let first = rig.next_call(Asked::Teams).await;
    assert_eq!(first.key, KEY);
    first.answer(status(500, Value::Null));
    // The saved team is read all the same.
    let parked = rig.next_call(Asked::Open).await;
    assert_eq!(parked.key, KEY);

    rig.use_key(Some("key-b")).await;

    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.key, "key-b");
    assert_eq!(call.at.as_secs(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_read_that_fetched_the_team_list_itself_goes_on() {
    let mut rig = Rig::without_team_list("plan-own-list", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    rig.next_call(Asked::Teams)
        .await
        .answer(team_list(&["RT", "CITY"]));
    let open = rig.next_call(Asked::Open).await;
    // The hub saw the new team list by now.
    rig.hub.plan.settled().await;
    open.answer(issues(&["RT-1"]));
    // One open read: the next request is for the done issues.
    rig.next_call(Asked::Done).await.answer(issues(&[]));

    assert_eq!(identifiers(&viewer.board().await), ["RT-1"]);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 60, "the refresh");
}

#[tokio::test(start_paused = true)]
async fn a_second_watcher_joins_the_running_read() {
    let mut rig = Rig::new("plan-race-second", ONE).await;
    let mut first = rig.watch(1);
    first.board().await;
    let parked = rig.next_call(Asked::Open).await;

    let mut second = rig.watch(2);
    assert_eq!(second.board().await.fetched_at, None, "the loading board");
    parked.answer(issues(&["RT-1"]));
    rig.next_call(Asked::Done).await.answer(issues(&[]));

    assert_eq!(identifiers(&first.board().await), ["RT-1"]);
    assert_eq!(identifiers(&second.board().await), ["RT-1"]);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 60, "one read served both");
}

#[tokio::test(start_paused = true)]
async fn unwatching_and_watching_again_keeps_the_running_read() {
    let mut rig = Rig::new("plan-race-rewatch", ONE).await;
    let viewer = rig.watch(1);
    let parked = rig.next_call(Asked::Open).await;
    rig.unwatch(&viewer).await;

    let mut again = rig.watch(1);
    assert_eq!(again.board().await.fetched_at, None);
    parked.answer(issues(&["RT-1"]));
    rig.next_call(Asked::Done).await.answer(issues(&[]));

    assert_eq!(identifiers(&again.board().await), ["RT-1"]);
    rig.hub.plan.settled().await;
    assert!(again.unread().is_empty(), "one result, pushed once");
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 60);
}

#[tokio::test(start_paused = true)]
async fn a_read_the_last_watcher_left_finishes_and_is_kept() {
    let mut rig = Rig::new("plan-race-left", ONE).await;
    let viewer = rig.watch(1);
    let parked = rig.next_call(Asked::Open).await;
    rig.unwatch(&viewer).await;
    parked.answer(issues(&["RT-1"]));
    rig.next_call(Asked::Done).await.answer(issues(&[]));
    // The answered read ends before the clock moves.
    rig.hub.plan.settled().await;
    rig.pass(20).await;

    let mut later = rig.watch(2);

    assert_eq!(identifiers(&later.board().await), ["RT-1"]);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 60);
}

#[tokio::test(start_paused = true)]
async fn turning_the_switch_off_stops_a_read_between_its_pages() {
    let mut rig = Rig::new("plan-race-pages", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let first_page = rig.next_call(Asked::Open).await;

    rig.switch(false).await;
    assert_eq!(viewer.board().await.problem, Some(PlanProblem::Off));
    first_page.answer(page(&["RT-1"], "unstarted", Some("cursor-1")));
    rig.pass(100).await;
    rig.switch(true).await;

    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.after, None, "a new read, not the old one's next page");
    assert_eq!(call.at.as_secs(), 100);
}

#[tokio::test(start_paused = true)]
async fn an_aborted_read_keeps_its_rate_limit_wait() {
    // Stopped between its two reads.
    let mut rig = Rig::new("plan-race-spent", ONE).await;
    let _viewer = rig.watch(1);
    let open = rig.next_call(Asked::Open).await;
    open.answer(spent(issues(&["RT-1"]), rig.clock, 300));
    let _parked = rig.next_call(Asked::Done).await;
    rig.save_team("r1", Some("CITY"));
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.teams, ["CITY"]);
    assert_eq!(call.at.as_secs(), 300);

    // Stopped while it waits for the Linear hub's lock to tell it of a 429.
    let mut rig = Rig::new("plan-race-settling", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let open = rig.next_call(Asked::Open).await;
    let linear = Arc::clone(&rig.hub.linear);
    let events = rig.hub.state_events.clone();
    let holder = tokio::spawn(async move { linear.request(&["RT-9".to_owned()], &events).await });
    let held = rig.next_call(Asked::Other).await;
    open.answer(spent(status(429, Value::Null), rig.clock, 300));
    rig.hub.plan.settled().await;
    assert!(viewer.unread().is_empty(), "the read has not ended");
    rig.save_team("r1", Some("CITY"));
    assert_eq!(viewer.board().await.error, None, "only the wait is kept");
    held.answer(status(500, Value::Null));
    assert!(holder.await.is_ok(), "the hub's request ends");
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.teams, ["CITY"]);
    assert_eq!(call.at.as_secs(), 300);
}

#[tokio::test(start_paused = true)]
async fn a_key_change_drops_an_aborted_reads_wait() {
    let mut rig = Rig::new("plan-race-spent-key", ONE).await;
    let _viewer = rig.watch(1);
    let open = rig.next_call(Asked::Open).await;

    // The key changes before the read handles the reply, so the hub learns of
    // the new key first and of the old key's limit after it.
    open.answer(spent(issues(&["RT-1"]), rig.clock, 300));
    rig.use_key(Some("key-b")).await;

    let old = rig.next_call(Asked::Done).await;
    assert_eq!(old.key, KEY);
    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.key, "key-b");
    assert_eq!(call.at.as_secs(), 0);
}
