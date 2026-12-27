//! Backlog and issue detail asks: the copies, the shared reads, the refusals
//! and the rate-limit wait.
#![expect(
    clippy::panic,
    reason = "tests assert preconditions with panic; failure messages aid debugging"
)]

use std::sync::Arc;

use chrono::{DateTime, Utc};
use protocol::{DaemonMessage, LinearKeyState, PlanIssue, PlanIssueDetail};
use serde_json::Value;

use crate::linear::test_support::KEY;
use crate::plan_hub::test_support::{
    Asked, Asker, Rig, backlog_issues, detail, finished, identifiers, issues, not_found, page,
    spent, status,
};
use crate::server::test_support::idle_record;

const ONE: &[(&str, Option<&str>)] = &[("r1", Some("RT"))];
const TWO: &[(&str, Option<&str>)] = &[("r1", Some("RT")), ("r2", Some("CITY"))];

fn names(issues: &[PlanIssue]) -> Vec<&str> {
    issues
        .iter()
        .map(|issue| issue.identifier.as_str())
        .collect()
}

fn expect_backlog(
    message: DaemonMessage,
) -> (
    Option<String>,
    String,
    Vec<PlanIssue>,
    Option<DateTime<Utc>>,
    bool,
) {
    match message {
        DaemonMessage::PlanBacklog {
            request_id,
            team_key,
            issues,
            fetched_at,
            stale,
        } => (request_id, team_key, issues, fetched_at, stale),
        other => panic!("unexpected reply: {other:?}"),
    }
}

fn expect_error(message: DaemonMessage) -> (Option<String>, String, String) {
    match message {
        DaemonMessage::Error {
            message,
            request_id,
            code,
        } => (request_id, code.unwrap_or_default(), message),
        other => panic!("unexpected reply: {other:?}"),
    }
}

fn expect_detail(message: DaemonMessage) -> (Option<String>, PlanIssueDetail) {
    match message {
        DaemonMessage::PlanIssueDetail { request_id, detail } => (request_id, *detail),
        other => panic!("unexpected reply: {other:?}"),
    }
}

async fn with_fresh_copy(rig: &mut Rig, connection: u64) -> Asker {
    let mut asker = Rig::asker(connection);
    rig.ask_backlog(&asker, "RT", Some("warm"));
    rig.next_call(Asked::Backlog)
        .await
        .answer(backlog_issues(&["RT-1"]));
    let (_, _, issues, _, stale) = expect_backlog(asker.reply().await);
    assert_eq!(names(&issues), ["RT-1"]);
    assert!(!stale);
    asker
}

#[tokio::test(start_paused = true)]
async fn a_backlog_ask_with_no_copy_reads_and_answers() {
    let mut rig = Rig::new("plan-ask-backlog", ONE).await;
    let mut asker = Rig::asker(1);
    let expected_fetched_at = rig.clock.now();

    rig.ask_backlog(&asker, "RT", Some("b1"));
    let call = rig.next_call(Asked::Backlog).await;
    assert_eq!(call.teams, ["RT"]);
    assert!(call.identifier.is_none());
    call.answer(backlog_issues(&["RT-1", "RT-2"]));

    let (request_id, team, issues, fetched_at, stale) = expect_backlog(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b1"));
    assert_eq!(team, "RT");
    assert_eq!(names(&issues), ["RT-1", "RT-2"]);
    assert_eq!(fetched_at, Some(expected_fetched_at));
    assert!(!stale);
    rig.pass(1).await;
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn an_ask_with_a_closed_receiver_makes_no_request() {
    let mut rig = Rig::new("plan-ask-closed-receiver", ONE).await;
    let gone = Rig::asker(1);
    rig.ask_issue(&gone, "RT-1", Some("gone"));
    drop(gone);
    rig.pass(1).await;

    let mut live = Rig::asker(2);
    rig.ask_issue(&live, "RT-2", Some("live"));
    let call = rig.next_call(Asked::Detail).await;
    assert_eq!(
        call.identifier.as_deref(),
        Some("RT-2"),
        "the ask with a dropped receiver was skipped"
    );
    call.answer(detail("RT-2"));
    let (request_id, detail) = expect_detail(live.reply().await);
    assert_eq!(request_id.as_deref(), Some("live"));
    assert_eq!(detail.issue.identifier, "RT-2");
}

#[tokio::test(start_paused = true)]
async fn a_second_asker_while_the_read_is_parked_shares_one_request() {
    let mut rig = Rig::new("plan-ask-second", ONE).await;
    let mut first = Rig::asker(1);
    let mut second = Rig::asker(2);

    rig.ask_backlog(&first, "RT", Some("b1"));
    let call = rig.next_call(Asked::Backlog).await;
    rig.ask_backlog(&second, "RT", Some("b2"));
    rig.hub.plan.settled().await;
    rig.no_call();

    call.answer(backlog_issues(&["RT-1"]));
    let (first_id, _, first_issues, _, _) = expect_backlog(first.reply().await);
    let (second_id, _, second_issues, _, _) = expect_backlog(second.reply().await);
    assert_eq!(first_id.as_deref(), Some("b1"));
    assert_eq!(second_id.as_deref(), Some("b2"));
    assert_eq!(names(&first_issues), ["RT-1"]);
    assert_eq!(names(&second_issues), ["RT-1"]);
}

#[tokio::test(start_paused = true)]
async fn a_backlog_copy_is_fresh_until_five_minutes() {
    let mut rig = Rig::new("plan-ask-fresh", ONE).await;
    let mut asker = with_fresh_copy(&mut rig, 1).await;
    rig.hub.plan.settled().await;

    rig.pass(299).await;
    rig.ask_backlog(&asker, "RT", Some("b2"));
    let (_, _, issues, _, stale) = expect_backlog(asker.reply().await);
    assert_eq!(names(&issues), ["RT-1"]);
    assert!(!stale, "four minutes fifty-nine seconds is fresh");
    rig.no_call();

    rig.pass(2).await;
    rig.ask_backlog(&asker, "RT", Some("b3"));
    let call = rig.next_call(Asked::Backlog).await;
    assert_eq!(call.at.as_secs(), 301);
}

#[tokio::test(start_paused = true)]
async fn a_failed_refresh_answers_the_old_copy_or_the_error() {
    let mut rig = Rig::new("plan-ask-refresh-old", ONE).await;
    let mut asker = Rig::asker(1);
    rig.ask_backlog(&asker, "RT", Some("warm"));
    rig.next_call(Asked::Backlog)
        .await
        .answer(backlog_issues(&["RT-1"]));
    let (_, _, _, first_at, _) = expect_backlog(asker.reply().await);
    rig.pass(301).await;

    rig.ask_backlog(&asker, "RT", Some("b2"));
    rig.next_call(Asked::Backlog)
        .await
        .answer(status(500, Value::Null));
    let (request_id, team, issues, fetched_at, stale) = expect_backlog(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b2"));
    assert_eq!(team, "RT");
    assert_eq!(names(&issues), ["RT-1"]);
    assert_eq!(fetched_at, first_at, "the old copy keeps its fetch time");
    assert!(stale);

    let mut rig = Rig::new("plan-ask-refresh-none", ONE).await;
    let mut asker = Rig::asker(1);
    rig.ask_backlog(&asker, "RT", Some("b1"));
    rig.next_call(Asked::Backlog)
        .await
        .answer(status(500, Value::Null));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b1"));
    assert_eq!(code, "internal");
    assert_eq!(message, "Linear answered HTTP 500");
}

#[tokio::test(start_paused = true)]
async fn a_rate_limit_answers_the_old_copy_or_busy_until_it_passes() {
    let mut rig = Rig::new("plan-ask-limited", TWO).await;
    let mut asker = with_fresh_copy(&mut rig, 1).await;
    rig.pass(301).await;

    rig.ask_issue(&asker, "RT-1", Some("d1"));
    rig.next_call(Asked::Detail)
        .await
        .answer(spent(detail("RT-1"), rig.clock, 90));
    let (_, detail_reply) = expect_detail(asker.reply().await);
    assert_eq!(detail_reply.issue.identifier, "RT-1");
    rig.hub.plan.settled().await;

    rig.ask_backlog(&asker, "RT", Some("b2"));
    let (_, _, issues, _, stale) = expect_backlog(asker.reply().await);
    assert_eq!(names(&issues), ["RT-1"]);
    assert!(stale);
    rig.no_call();

    rig.ask_backlog(&asker, "CITY", Some("b3"));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b3"));
    assert_eq!(code, "busy");
    assert_eq!(message, "Linear's rate limit is used up; try again later");
    rig.no_call();

    rig.pass(91).await;
    rig.ask_backlog(&asker, "RT", Some("b4"));
    let call = rig.next_call(Asked::Backlog).await;
    assert_eq!(call.at.as_secs(), 392);
}

#[tokio::test(start_paused = true)]
async fn reads_waiting_for_the_key_when_the_limit_is_met_post_nothing() {
    let mut rig = Rig::new("plan-ask-queued", TWO).await;
    let mut asker = with_fresh_copy(&mut rig, 1).await;
    rig.pass(301).await;

    // A hub request holds the key while a board read and two asks wait for it.
    let linear = Arc::clone(&rig.hub.linear);
    let events = rig.hub.state_events.clone();
    let holder = tokio::spawn(async move { linear.request(&["RT-9".to_owned()], &events).await });
    let held = rig.next_call(Asked::Other).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    rig.ask_backlog(&asker, "RT", Some("old"));
    rig.ask_backlog(&asker, "CITY", Some("none"));
    rig.ask_issue(&asker, "RT-1", Some("detail"));
    rig.hub.plan.settled().await;
    held.answer(spent(status(500, Value::Null), rig.clock, 300));
    assert!(holder.await.is_ok(), "the hub's request ends");

    let mut answered = Vec::new();
    for _ in 0..3 {
        match asker.reply().await {
            DaemonMessage::PlanBacklog {
                request_id, stale, ..
            } => answered.push((request_id, "stale", stale)),
            other => {
                let (request_id, code, _) = expect_error(other);
                answered.push((request_id, "busy", code == "busy"));
            }
        }
    }
    answered.sort();
    let id = |id: &str| Some(id.to_owned());
    assert_eq!(
        answered,
        [
            (id("detail"), "busy", true),
            (id("none"), "busy", true),
            (id("old"), "stale", true),
        ]
    );
    rig.hub.plan.settled().await;
    rig.no_call();

    let limited = viewer.board().await;
    assert_eq!(
        limited.error.as_deref(),
        Some("Linear's rate limit is used up")
    );
    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 601, "the read runs after the reset");
    call.answer(issues(&["RT-1"]));
    rig.next_call(Asked::Done).await.answer(finished(&[]));
    let board = viewer.board().await;
    assert_eq!(board.error, None);
    assert_eq!(identifiers(&board), ["RT-1"]);
    rig.hub.plan.settled().await;
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_backlog_replys_rate_limit_holds_the_board_reads() {
    let mut rig = Rig::new("plan-ask-holds-board", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let board_open = rig.next_call(Asked::Open).await;
    let mut asker = Rig::asker(2);

    rig.ask_backlog(&asker, "RT", Some("b1"));
    rig.next_call(Asked::Backlog)
        .await
        .answer(spent(backlog_issues(&["RT-1"]), rig.clock, 90));
    let (_, _, backlog, _, stale) = expect_backlog(asker.reply().await);
    assert_eq!(names(&backlog), ["RT-1"]);
    assert!(!stale, "the limited reply was still a good read");
    rig.hub.plan.settled().await;

    board_open.answer(issues(&["RT-1"]));
    rig.next_call(Asked::Done).await.answer(finished(&[]));
    assert_eq!(identifiers(&viewer.board().await), ["RT-1"]);
    rig.pass_without_a_request(60).await;

    let call = rig.next_call(Asked::Open).await;
    assert_eq!(call.at.as_secs(), 90, "the wait held the board's read");
}

#[tokio::test(start_paused = true)]
async fn each_feed_problem_refuses_an_ask_with_a_fresh_copy_held() {
    let mut offline = Rig::offline("plan-ask-offline", ONE).await;
    let mut asker = Rig::asker(1);
    offline.ask_backlog(&asker, "RT", Some("b"));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b"));
    assert_eq!(code, "linear_refused");
    assert_eq!(message, "this host runs offline");
    offline.no_call();

    let mut rig = Rig::new("plan-ask-off", ONE).await;
    let mut asker = with_fresh_copy(&mut rig, 1).await;
    rig.switch(false).await;
    rig.ask_backlog(&asker, "RT", Some("b"));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b"));
    assert_eq!(code, "linear_refused");
    assert_eq!(message, "Linear is off on this host");
    rig.no_call();

    let mut rig = Rig::new("plan-ask-no-key", ONE).await;
    let mut asker = with_fresh_copy(&mut rig, 1).await;
    rig.use_key(None).await;
    rig.ask_backlog(&asker, "RT", Some("b"));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b"));
    assert_eq!(code, "linear_refused");
    assert_eq!(message, "this host has no Linear API key");
    rig.no_call();

    let mut rig = Rig::new("plan-ask-rejected", ONE).await;
    let mut asker = with_fresh_copy(&mut rig, 1).await;
    let viewer = rig.watch(2);
    rig.next_call(Asked::Open)
        .await
        .answer(status(401, Value::Null));
    rig.hub.plan.settled().await;
    assert_eq!(rig.hub.linear.feed().borrow().key, LinearKeyState::Rejected);
    rig.unwatch(&viewer).await;
    rig.ask_backlog(&asker, "RT", Some("b"));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b"));
    assert_eq!(code, "linear_refused");
    assert_eq!(message, "Linear refused this host's API key");
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_backlog_team_is_trimmed_and_must_be_used_by_a_repo() {
    let mut rig = Rig::new("plan-ask-team", ONE).await;
    let mut asker = Rig::asker(1);

    rig.ask_backlog(&asker, " rt ", Some("b1"));
    let call = rig.next_call(Asked::Backlog).await;
    assert_eq!(call.teams, ["RT"]);
    call.answer(backlog_issues(&["RT-1"]));
    let (request_id, team, issues, _, stale) = expect_backlog(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b1"));
    assert_eq!(team, "RT");
    assert_eq!(names(&issues), ["RT-1"]);
    assert!(!stale);

    rig.ask_backlog(&asker, "CITY", Some("b2"));
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b2"));
    assert_eq!(code, "invalid_request");
    assert_eq!(
        message, "no repo on this host uses Linear team CITY",
        "the workspace team is not any repo's"
    );
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_key_change_refuses_parked_asks_and_old_replies_change_nothing() {
    let mut rig = Rig::new("plan-ask-key", ONE).await;
    let mut backlog = Rig::asker(1);
    let mut detail_asker = Rig::asker(2);

    rig.ask_backlog(&backlog, "RT", Some("b1"));
    let backlog_call = rig.next_call(Asked::Backlog).await;
    assert_eq!(backlog_call.key, KEY);
    rig.ask_issue(&detail_asker, "RT-1", Some("d1"));
    let detail_call = rig.next_call(Asked::Detail).await;
    assert_eq!(detail_call.key, KEY);
    assert_eq!(detail_call.identifier.as_deref(), Some("RT-1"));

    rig.use_key(Some("key-b")).await;
    for (asker, expected_id) in [(&mut backlog, "b1"), (&mut detail_asker, "d1")] {
        let (request_id, code, message) = expect_error(asker.reply().await);
        assert_eq!(request_id.as_deref(), Some(expected_id));
        assert_eq!(code, "linear_refused");
        assert_eq!(message, "the host's Linear key changed; try again");
    }

    backlog_call.answer(backlog_issues(&["RT-1"]));
    detail_call.answer(detail("RT-1"));
    rig.hub.plan.settled().await;
    rig.pass(1).await;
    assert!(
        backlog.try_reply().is_none(),
        "the old reply changed nothing"
    );
    assert!(
        detail_asker.try_reply().is_none(),
        "the old reply changed nothing"
    );

    rig.ask_backlog(&backlog, "RT", Some("b2"));
    let call = rig.next_call(Asked::Backlog).await;
    assert_eq!(call.key, "key-b", "the next ask reads with the new key");
    assert_eq!(call.at.as_secs(), 1);
}

#[tokio::test(start_paused = true)]
async fn switching_off_aborts_a_parked_backlog_read_with_no_second_page() {
    let mut rig = Rig::new("plan-ask-off-parked", ONE).await;
    let mut asker = Rig::asker(1);

    rig.ask_backlog(&asker, "RT", Some("b1"));
    let first_page = rig.next_call(Asked::Backlog).await;
    rig.switch(false).await;
    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("b1"));
    assert_eq!(code, "linear_refused");
    assert_eq!(message, "Linear is off on this host");

    first_page.answer(page(&["RT-1"], "backlog", Some("cursor-1")));
    rig.hub.plan.settled().await;
    rig.pass(1).await;
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn a_detail_ask_for_an_unknown_issue_is_not_found_and_keeps_the_key() {
    let mut rig = Rig::new("plan-ask-not-found", ONE).await;
    let mut asker = Rig::asker(1);

    rig.ask_issue(&asker, "rt-404", Some("d1"));
    let call = rig.next_call(Asked::Detail).await;
    assert_eq!(call.identifier.as_deref(), Some("RT-404"));
    call.answer(not_found());

    let (request_id, code, message) = expect_error(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("d1"));
    assert_eq!(code, "not_found");
    assert_eq!(message, "Linear has no issue RT-404");
    assert_eq!(
        rig.hub.linear.feed().borrow().key,
        LinearKeyState::Stored,
        "the missing issue is no failure of the key"
    );
    let (status_tx, mut status_rx) = tokio::sync::mpsc::unbounded_channel();
    rig.hub.linear.send_current(&status_tx);
    let mut last_error = None;
    while let Ok(message) = status_rx.try_recv() {
        if let DaemonMessage::LinearStatus {
            last_error: error, ..
        } = message
        {
            last_error = error;
        }
    }
    assert_eq!(last_error, None, "the missing issue sets no last error");
}

#[tokio::test(start_paused = true)]
async fn malformed_identifiers_are_refused_with_no_request() {
    let mut rig = Rig::new("plan-ask-bad-id", ONE).await;
    let mut asker = Rig::asker(1);

    for (index, raw) in ["RT-", "RT-x", ""].into_iter().enumerate() {
        let request_id = format!("d{index}");
        rig.ask_issue(&asker, raw, Some(&request_id));
        let (got_id, code, message) = expect_error(asker.reply().await);
        assert_eq!(got_id.as_deref(), Some(request_id.as_str()));
        assert_eq!(code, "invalid_request");
        assert_eq!(
            message,
            format!(
                "not a Linear issue identifier: {}",
                raw.trim().to_ascii_uppercase()
            )
        );
    }
    rig.no_call();
}

#[tokio::test(start_paused = true)]
async fn two_identifiers_are_read_side_by_side() {
    let mut rig = Rig::new("plan-ask-two-details", ONE).await;
    let mut asker = Rig::asker(1);

    rig.ask_issue(&asker, "RT-1", Some("d1"));
    let first = rig.next_call(Asked::Detail).await;
    rig.ask_issue(&asker, "RT-2", Some("d2"));
    let second = rig.next_call(Asked::Detail).await;
    assert_eq!(first.identifier.as_deref(), Some("RT-1"));
    assert_eq!(second.identifier.as_deref(), Some("RT-2"));

    second.answer(detail("RT-2"));
    first.answer(detail("RT-1"));
    let mut answers = [
        expect_detail(asker.reply().await),
        expect_detail(asker.reply().await),
    ];
    answers.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(answers[0].0.as_deref(), Some("d1"));
    assert_eq!(answers[0].1.issue.identifier, "RT-1");
    assert_eq!(answers[1].0.as_deref(), Some("d2"));
    assert_eq!(answers[1].1.issue.identifier, "RT-2");
}

#[tokio::test(start_paused = true)]
async fn an_ask_with_nobody_watching_names_the_live_session() {
    let mut rig = Rig::new("plan-ask-sessions", ONE).await;
    rig.hub.sessions.insert(idle_record("s1"));
    rig.hub.sessions.update("s1", |record| {
        record.user_label = Some("RT-1 the fix".to_owned());
    });
    let mut asker = Rig::asker(1);

    rig.ask_issue(&asker, "RT-1", Some("d1"));
    rig.next_call(Asked::Detail).await.answer(detail("RT-1"));
    let (request_id, detail) = expect_detail(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("d1"));
    assert_eq!(detail.issue.session_ids, ["s1"]);

    rig.ask_backlog(&asker, "RT", Some("b1"));
    rig.next_call(Asked::Backlog)
        .await
        .answer(backlog_issues(&["RT-1"]));
    match asker.reply().await {
        DaemonMessage::PlanBacklog { issues, .. } => {
            assert_eq!(issues[0].session_ids, ["s1"]);
        }
        other => panic!("unexpected reply: {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn an_ask_is_answered_while_a_board_pass_is_parked() {
    let mut rig = Rig::new("plan-ask-board-parked", ONE).await;
    let mut viewer = rig.watch(1);
    viewer.board().await;
    let board_open = rig.next_call(Asked::Open).await;
    let mut asker = Rig::asker(2);

    rig.ask_issue(&asker, "RT-1", Some("d1"));
    let detail_call = rig.next_call(Asked::Detail).await;
    detail_call.answer(detail("RT-1"));
    let (request_id, detail) = expect_detail(asker.reply().await);
    assert_eq!(request_id.as_deref(), Some("d1"));
    assert_eq!(detail.issue.identifier, "RT-1");

    board_open.answer(issues(&["RT-1"]));
    rig.next_call(Asked::Done).await.answer(finished(&[]));
    assert_eq!(identifiers(&viewer.board().await), ["RT-1"]);
}
