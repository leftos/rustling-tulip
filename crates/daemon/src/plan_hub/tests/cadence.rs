//! When a read starts, what it asks, and the boards sent around it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::linear::RateHeaders;
use crate::plan_hub::test_support::{Asked, Rig, finished, identifiers, issues, spent, status};

const NONE: [&str; 0] = [];

#[tokio::test(start_paused = true)]
async fn a_first_watch_with_no_copy_gets_the_loading_board_then_the_read_one() {
    let mut rig = Rig::new("plan-first-watch", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);

    let loading = viewer.board().await;
    assert_eq!(loading.fetched_at, None);
    assert_eq!(loading.problem, None);
    assert!(!loading.stale);
    assert_eq!(identifiers(&loading), NONE);
    assert_eq!(loading.repos[0].team_key.as_deref(), Some("RT"));

    rig.serve(&["RT-1"], &["RT-2"]).await;
    let read = viewer.board().await;
    assert_eq!(identifiers(&read), ["RT-1", "RT-2"]);
    assert!(read.fetched_at.is_some());
    assert!(!read.stale);
    assert_eq!(read.projects.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_first_watch_of_a_recent_copy_waits_for_its_minute() {
    let mut rig = Rig::new("plan-copy-20", &[("r1", Some("RT"))]).await;
    let viewer = rig.viewer_of(&["RT-1"]).await;
    rig.unwatch(&viewer).await;
    rig.pass(20).await;

    let mut again = rig.watch(2);

    assert_eq!(identifiers(&again.board().await), ["RT-1"]);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 60);
}

#[tokio::test(start_paused = true)]
async fn a_first_watch_of_an_older_copy_reads_at_once() {
    let mut rig = Rig::new("plan-copy-40", &[("r1", Some("RT"))]).await;
    let viewer = rig.viewer_of(&["RT-1"]).await;
    rig.unwatch(&viewer).await;
    rig.pass(40).await;

    let mut again = rig.watch(2);

    assert_eq!(identifiers(&again.board().await), ["RT-1"]);
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 40);
}

#[tokio::test(start_paused = true)]
async fn a_second_watch_on_one_connection_is_one_subscription() {
    let mut rig = Rig::new("plan-watch-twice", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);
    rig.watch_again(&viewer);
    rig.hub.plan.settled().await;
    assert_eq!(viewer.unread().len(), 1, "the loading board, once");

    rig.serve(&["RT-1"], &[]).await;
    assert_eq!(identifiers(&viewer.board().await), ["RT-1"]);
    rig.hub.plan.settled().await;
    assert!(viewer.unread().is_empty(), "one push per change");

    rig.unwatch(&viewer).await;
    rig.pass(600).await;
    assert!(viewer.unread().is_empty(), "one unwatch ends it");
}

#[tokio::test(start_paused = true)]
async fn no_request_is_made_while_nobody_watches() {
    let mut rig = Rig::new("plan-unwatched", &[("r1", Some("RT"))]).await;
    let viewer = rig.viewer_of(&["RT-1"]).await;
    rig.unwatch(&viewer).await;
    rig.pass_without_a_request(600).await;

    let _viewer = rig.watch(2);

    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 600, "the first request since");
}

#[tokio::test(start_paused = true)]
async fn the_done_issues_are_read_again_only_when_an_issue_left_the_open_ones() {
    let mut rig = Rig::new("plan-done-copy", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.viewer_of(&["RT-1", "RT-2"]).await;
    for minute in 1..=3 {
        let call = rig.next_call(Asked::Open).await;
        assert_eq!(call.at.as_secs(), minute * 60);
        call.answer(issues(&["RT-1", "RT-2"]));
        viewer.board().await;
    }

    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 240, "no done read in four minutes");
    call.answer(issues(&["RT-2"]));
    let call = rig.next_call(Asked::Done).await;
    assert_eq!(call.at.as_secs(), 240);
    call.answer(finished(&["RT-1"]));

    assert_eq!(identifiers(&viewer.board().await), ["RT-2", "RT-1"]);
}

#[tokio::test(start_paused = true)]
async fn the_done_issues_are_read_again_once_their_copy_is_old() {
    let mut rig = Rig::new("plan-done-old", &[("r1", Some("RT"))]).await;
    let viewer = rig.viewer_of(&["RT-1"]).await;
    rig.unwatch(&viewer).await;
    rig.pass(301).await;

    let _viewer = rig.watch(2);

    rig.next_call(Asked::Open).await.answer(issues(&["RT-1"]));
    let call = rig.next_call(Asked::Done).await;
    assert_eq!(call.at.as_secs(), 301);
}

#[tokio::test(start_paused = true)]
async fn a_failed_done_read_keeps_the_last_copy_stale() {
    let mut rig = Rig::new("plan-done-fails", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.viewer_of(&["RT-1"]).await;
    rig.next_call(Asked::Open).await.answer(issues(&["RT-2"]));
    rig.next_call(Asked::Done)
        .await
        .answer(status(500, Value::Null));

    let board = viewer.board().await;

    assert_eq!(identifiers(&board), ["RT-1"], "the last good read");
    assert!(board.stale);
    assert_eq!(board.error.as_deref(), Some("Linear answered HTTP 500"));
    assert!(board.fetched_at.is_some());

    rig.serve(&["RT-2"], &["RT-1"]).await;
    let board = viewer.board().await;
    assert_eq!(identifiers(&board), ["RT-2", "RT-1"]);
    assert!(!board.stale);
    assert_eq!(board.error, None);
}

#[tokio::test(start_paused = true)]
async fn a_failed_read_with_no_copy_is_an_empty_stale_board() {
    let mut rig = Rig::new("plan-first-fails", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    rig.next_call(Asked::Open)
        .await
        .answer(status(500, Value::Null));

    let board = viewer.board().await;

    assert!(board.stale);
    assert_eq!(board.error.as_deref(), Some("Linear answered HTTP 500"));
    assert_eq!(board.fetched_at, None);
    assert_eq!(identifiers(&board), NONE);
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_holds_every_read_until_its_reset() {
    let mut rig = Rig::new("plan-limited", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let reset = rig.clock.now().timestamp_millis() + 300_000;
    let mut limited = status(429, Value::Null);
    limited.rate = RateHeaders {
        requests_remaining: Some(0),
        requests_reset_ms: u64::try_from(reset).ok(),
        ..RateHeaders::default()
    };
    rig.next_call(Asked::Open).await.answer(limited);
    assert_eq!(
        viewer.board().await.error.as_deref(),
        Some("Linear's rate limit is used up")
    );

    // Neither a new first watcher nor a saved team gets past the wait.
    rig.unwatch(&viewer).await;
    rig.pass(100).await;
    let _viewer = rig.watch(2);
    rig.save_team("r1", Some("CITY"));

    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 300);
    assert_eq!(call.teams, ["CITY"]);
}

#[tokio::test(start_paused = true)]
async fn a_key_change_clears_the_rate_limit() {
    let mut rig = Rig::new("plan-limited-key", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    rig.next_call(Asked::Open)
        .await
        .answer(status(429, Value::Null));
    viewer.board().await;

    rig.use_key(Some("key-b")).await;

    let call = rig.next_call(Asked::Teams).await;
    assert_eq!(call.at.as_secs(), 0);
    assert_eq!(call.key, "key-b");
}

#[tokio::test(start_paused = true)]
async fn a_hub_429_holds_the_plan_reads_too() {
    let mut rig = Rig::new("plan-hub-limited", &[("r1", Some("RT"))]).await;
    let linear = Arc::clone(&rig.hub.linear);
    let events = rig.hub.state_events.clone();
    let hover = tokio::spawn(async move { linear.request(&["RT-9".to_owned()], &events).await });
    rig.next_call(Asked::Other)
        .await
        .answer(spent(status(429, Value::Null), rig.clock, 300));
    assert!(hover.await.is_ok(), "the hub's request ends");

    let mut viewer = rig.watch(1);
    viewer.board().await;

    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 300);
}

#[tokio::test(start_paused = true)]
async fn a_plan_429_holds_the_hubs_requests_too() {
    let mut rig = Rig::new("plan-limits-hub", &[("r1", Some("RT"))]).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    rig.next_call(Asked::Open)
        .await
        .answer(spent(status(429, Value::Null), rig.clock, 300));
    viewer.board().await;

    let wanted = ["RT-9".to_owned()];
    let request = rig.hub.linear.request(&wanted, &rig.hub.state_events);
    let answer = tokio::time::timeout(Duration::from_secs(10), request).await;

    assert_eq!(
        answer.ok().flatten().map(|issues| issues.len()),
        Some(0),
        "the hub asks nothing during the wait, and has no copy to answer with"
    );
    rig.no_call();
}
