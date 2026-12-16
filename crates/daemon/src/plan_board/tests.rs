#![expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; panic messages aid debugging"
)]

use std::time::Duration;

use chrono::{DateTime, Utc};
use protocol::{LinearStateKind, PlanColumn, PlanIssue, PlanIssueRef, PlanProject};
use serde_json::{Value, json};

use crate::linear::test_support::{Fake, KEY};
use crate::linear::{LinearError, LinearReply, RateHeaders};
use crate::user_env::Secret;

use super::{BoardRead, Usage, join_board, next_delay, read_backlog, read_done, read_open};

const NOW_MS: u64 = 1_700_000_000_000;

fn key() -> Secret {
    Secret::new(KEY.to_owned())
}

fn teams(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

fn node(identifier: &str) -> Value {
    let team = identifier.split_once('-').map_or("RT", |(team, _)| team);
    json!({
        "id": format!("id-{identifier}"),
        "identifier": identifier,
        "url": format!("https://linear.app/acme/issue/{identifier}/title"),
        "title": format!("Title of {identifier}"),
        "team": { "key": team },
        "state": { "name": "Todo", "type": "unstarted", "color": "#8b9cb3" },
        "priority": 0,
        "priorityLabel": "No priority"
    })
}

fn with_state(mut issue: Value, name: &str, kind: &str) -> Value {
    issue["state"] = json!({ "name": name, "type": kind, "color": "#8b9cb3" });
    issue
}

fn with_project(mut issue: Value, id: &str, name: &str, sort_order: f64) -> Value {
    issue["project"] = json!({
        "id": id,
        "name": name,
        "url": format!("https://linear.app/acme/project/{id}"),
        "sortOrder": sort_order
    });
    issue
}

fn with_parent(mut issue: Value, parent: &str) -> Value {
    issue["parent"] = json!({ "id": format!("id-{parent}"), "identifier": parent });
    issue
}

fn with_updated_at(mut issue: Value, updated_at: &str) -> Value {
    issue["updatedAt"] = json!(updated_at);
    issue
}

fn page(nodes: Vec<Value>, next: Option<&str>) -> LinearReply {
    let mut body = json!({
        "data": { "issues": {
            "nodes": [],
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }
        } }
    });
    body["data"]["issues"]["nodes"] = Value::Array(nodes);
    LinearReply {
        status: 200,
        body,
        rate: RateHeaders::default(),
    }
}

fn reply(status: u16, body: Value) -> LinearReply {
    LinearReply {
        status,
        body,
        rate: RateHeaders::default(),
    }
}

fn fake_of(replies: Vec<LinearReply>) -> Fake {
    let fake = Fake::default();
    for reply in replies {
        fake.push_reply(reply);
    }
    fake
}

async fn open(fake: &Fake, team_keys: &[&str]) -> (Result<BoardRead, LinearError>, Usage) {
    let key = key();
    let team_keys = teams(team_keys);
    read_open(fake, &key, &team_keys).await
}

async fn done(fake: &Fake, team_keys: &[&str]) -> (Result<BoardRead, LinearError>, Usage) {
    let key = key();
    let team_keys = teams(team_keys);
    read_done(fake, &key, &team_keys).await
}

fn identifiers(issues: &[PlanIssue]) -> Vec<&str> {
    issues
        .iter()
        .map(|issue| issue.identifier.as_str())
        .collect()
}

fn parents(issues: &[PlanIssue]) -> Vec<Option<&str>> {
    issues.iter().map(|issue| issue.parent.as_deref()).collect()
}

#[tokio::test]
async fn two_pages_continue_from_the_first_end_cursor() {
    let mut first = page(vec![node("RT-1")], Some("cursor-1"));
    first.rate.complexity = Some(58);
    let mut second = page(vec![node("RT-2")], None);
    second.rate.complexity = Some(58);
    let fake = fake_of(vec![first, second]);

    let (result, usage) = open(&fake, &["RT"]).await;
    let read = result.expect("two pages read");

    assert_eq!(identifiers(&read.issues), vec!["RT-1", "RT-2"]);
    assert_eq!(usage.requests, 2);
    assert_eq!(usage.complexity, 116);
    assert_eq!(
        usage.last_rate,
        RateHeaders {
            complexity: Some(58),
            ..RateHeaders::default()
        }
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["variables"]["after"], Value::Null);
    assert_eq!(requests[1]["variables"]["after"], json!("cursor-1"));
    assert_eq!(requests[0]["variables"]["first"], json!(100));
}

#[tokio::test]
async fn a_failed_page_fails_the_whole_read() {
    let mut no_cursor = page(vec![node("RT-1")], None);
    no_cursor.body["data"]["issues"]["pageInfo"] =
        json!({ "hasNextPage": true, "endCursor": null });
    let fake = fake_of(vec![no_cursor]);
    let (result, usage) = open(&fake, &["RT"]).await;
    assert!(result.is_err(), "a missing cursor fails the read");
    assert_eq!(usage.requests, 1);

    let pages: Vec<LinearReply> = (0..21)
        .map(|_| page(vec![node("RT-1")], Some("next")))
        .collect();
    let fake = fake_of(pages);
    let (result, usage) = open(&fake, &["RT"]).await;
    assert!(result.is_err(), "a 21st page fails the read");
    assert_eq!(usage.requests, 20);
    assert_eq!(fake.requests().len(), 20);

    let fake = fake_of(vec![
        page(vec![node("RT-1")], Some("cursor-1")),
        reply(500, Value::Null),
    ]);
    let (result, usage) = open(&fake, &["RT"]).await;
    let err = result.expect_err("page two fails the read");
    assert!(matches!(err, LinearError::Status(500)), "{err:?}");
    assert_eq!(usage.requests, 2);
}

#[tokio::test]
async fn no_team_keys_answers_empty_and_posts_nothing() {
    let fake = Fake::default();
    let key = key();
    let empty: Vec<String> = Vec::new();
    for (result, usage) in [
        read_open(&fake, &key, &empty).await,
        read_done(&fake, &key, &empty).await,
        read_backlog(&fake, &key, &empty).await,
    ] {
        let read = result.expect("an empty read");
        assert_eq!(read.issues, Vec::<PlanIssue>::new());
        assert_eq!(read.projects, Vec::<PlanProject>::new());
        assert_eq!(usage.requests, 0);
    }
    assert_eq!(fake.requests(), Vec::<Value>::new());
}

#[tokio::test]
async fn states_map_to_their_columns() {
    let nodes = vec![
        with_state(node("RT-1"), "Todo", "unstarted"),
        with_state(node("RT-2"), "In Progress", "started"),
        with_state(node("RT-3"), "In Review", "started"),
        with_state(node("RT-4"), "Blocked", "started"),
        with_state(node("RT-5"), "blocked", "started"),
        with_state(node("RT-6"), "Triage", "triage"),
        with_state(node("RT-7"), "Backlog", "backlog"),
        with_state(node("RT-8"), "Done", "completed"),
    ];
    let fake = fake_of(vec![page(nodes, None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    let columns: Vec<PlanColumn> = read
        .issues
        .iter()
        .map(|issue| issue.column.clone())
        .collect();
    assert_eq!(
        columns,
        vec![
            PlanColumn::Todo,
            PlanColumn::Doing,
            PlanColumn::Doing,
            PlanColumn::Blocked,
            PlanColumn::Blocked,
            PlanColumn::Backlog,
            PlanColumn::Backlog,
            PlanColumn::Done,
        ]
    );
    assert_eq!(
        identifiers(&read.issues),
        vec![
            "RT-1", "RT-2", "RT-3", "RT-4", "RT-5", "RT-6", "RT-7", "RT-8"
        ]
    );
    assert_eq!(
        read.issues[0].state.as_ref().map(|state| &state.kind),
        Some(&LinearStateKind::Unstarted)
    );
}

#[tokio::test]
async fn an_unstarted_state_named_blocked_is_todo() {
    let blocked = with_state(node("RT-1"), "Blocked", "unstarted");
    let fake = fake_of(vec![page(vec![blocked], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    assert_eq!(read.issues[0].column, PlanColumn::Todo);
}

#[tokio::test]
async fn projects_with_equal_sort_order_go_by_name() {
    let fake = fake_of(vec![page(
        vec![
            with_project(node("RT-1"), "p-beta", "Beta", 1.0),
            with_project(node("RT-2"), "p-zed", "Zed", 0.0),
            with_project(node("RT-3"), "p-alpha", "Alpha", 1.0),
        ],
        None,
    )]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    let names: Vec<&str> = read
        .projects
        .iter()
        .map(|project| project.name.as_str())
        .collect();
    assert_eq!(names, vec!["Zed", "Alpha", "Beta"]);
    assert_eq!(identifiers(&read.issues), vec!["RT-2", "RT-3", "RT-1"]);
}

#[tokio::test]
async fn equal_issue_sort_order_breaks_ties_by_number() {
    let mut ten = node("RT-10");
    ten["sortOrder"] = json!(1.0);
    let mut nine = node("RT-9");
    nine["sortOrder"] = json!(1.0);
    let fake = fake_of(vec![page(vec![ten, nine], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    assert_eq!(identifiers(&read.issues), vec!["RT-9", "RT-10"]);
}

#[tokio::test]
async fn sub_issues_follow_their_parents() {
    let mut child = with_parent(node("RT-2"), "RT-1");
    child["sortOrder"] = json!(-100.0);
    let mut late_child = with_project(with_parent(node("RT-5"), "RT-4"), "p-b", "B", 1.0);
    late_child["subIssueSortOrder"] = json!(2.0);
    let mut early_child = with_project(with_parent(node("RT-7"), "RT-4"), "p-a", "A", 0.0);
    early_child["subIssueSortOrder"] = json!(1.0);
    let grandchild = with_project(with_parent(node("RT-6"), "RT-5"), "p-a", "A", 0.0);
    let mut orphan = with_parent(node("RT-3"), "RT-99");
    orphan["sortOrder"] = json!(0.0);
    let mut parent = with_project(node("RT-4"), "p-a", "A", 0.0);
    parent["sortOrder"] = json!(0.0);
    let mut other_parent = node("RT-1");
    other_parent["sortOrder"] = json!(1.0);

    let fake = fake_of(vec![page(
        vec![
            child,
            late_child,
            early_child,
            grandchild,
            orphan,
            parent,
            other_parent,
        ],
        None,
    )]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");

    assert_eq!(
        identifiers(&read.issues),
        vec!["RT-4", "RT-7", "RT-5", "RT-6", "RT-3", "RT-1", "RT-2"]
    );
    assert_eq!(
        parents(&read.issues),
        vec![
            None,
            Some("RT-4"),
            Some("RT-4"),
            Some("RT-5"),
            None,
            None,
            Some("RT-1"),
        ]
    );
    let project_ids: Vec<&str> = read
        .projects
        .iter()
        .map(|project| project.id.as_str())
        .collect();
    assert_eq!(project_ids, vec!["p-a", "p-b"]);
}

#[tokio::test]
async fn a_parent_cycle_keeps_each_issue_once() {
    let first = with_parent(node("RT-1"), "RT-2");
    let second = with_parent(node("RT-2"), "RT-1");
    let fake = fake_of(vec![page(vec![first, second], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    assert_eq!(identifiers(&read.issues), vec!["RT-1", "RT-2"]);
    assert_eq!(parents(&read.issues), vec![None, Some("RT-1")]);

    let self_parent = with_parent(node("RT-7"), "RT-7");
    let fake = fake_of(vec![page(vec![self_parent], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    assert_eq!(identifiers(&read.issues), vec!["RT-7"]);
    assert_eq!(parents(&read.issues), vec![None]);
}

#[tokio::test]
async fn a_blocker_closed_as_a_duplicate_is_not_listed() {
    let mut blocked = with_state(node("RT-1"), "Blocked", "started");
    blocked["inverseRelations"] = json!({ "nodes": [
        { "type": "blocks", "issue": {
            "identifier": "RT-2",
            "title": "Duplicate",
            "url": "https://linear.app/acme/issue/RT-2/duplicate",
            "state": { "name": "Duplicate", "type": "duplicate" }
        } },
        { "type": "blocks", "issue": {
            "identifier": "RT-3",
            "title": "Open",
            "url": "https://linear.app/acme/issue/RT-3/open",
            "state": { "name": "Todo", "type": "unstarted" }
        } },
        { "type": "blocks", "issue": {
            "identifier": "RT-4",
            "title": "Unknown type",
            "url": "https://linear.app/acme/issue/RT-4/odd",
            "state": { "name": "Odd", "type": "something_new" }
        } },
        { "type": "blocks", "issue": {
            "identifier": "RT-5",
            "title": "No state",
            "url": "https://linear.app/acme/issue/RT-5/none"
        } }
    ] });
    let fake = fake_of(vec![page(vec![blocked], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    let waits = read.issues[0].waits_on.as_ref().expect("the issue waits");
    let blockers: Vec<&str> = waits
        .blockers
        .iter()
        .map(|blocker| blocker.identifier.as_str())
        .collect();
    assert_eq!(blockers, vec!["RT-3", "RT-4", "RT-5"]);
    assert_eq!(waits.blockers[1].column, None);
    assert_eq!(waits.blockers[2].column, None);
}

#[tokio::test]
async fn a_blocked_issue_waits_on_its_open_blocker_and_note() {
    let mut blocked = with_state(node("RT-1"), "Blocked", "started");
    blocked["inverseRelations"] = json!({ "nodes": [
        { "type": "blocks", "issue": {
            "identifier": "RT-2",
            "title": "Open blocker",
            "url": "https://linear.app/acme/issue/RT-2/open-blocker",
            "state": { "name": "In Progress", "type": "started" }
        } },
        { "type": "blocks", "issue": {
            "identifier": "RT-3",
            "title": "Done blocker",
            "url": "https://linear.app/acme/issue/RT-3/done-blocker",
            "state": { "name": "Done", "type": "completed" }
        } }
    ] });
    blocked["comments"] = json!({ "nodes": [
        { "body": "Waiting: on RT-2 to merge", "createdAt": "2026-12-01T10:00:00.000Z" }
    ] });
    let fake = fake_of(vec![page(vec![blocked], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    let waits = read.issues[0].waits_on.as_ref().expect("the issue waits");
    assert_eq!(
        waits.blockers,
        vec![PlanIssueRef {
            identifier: "RT-2".to_owned(),
            title: "Open blocker".to_owned(),
            url: Some("https://linear.app/acme/issue/RT-2/open-blocker".to_owned()),
            column: Some(PlanColumn::Doing),
        }]
    );
    assert_eq!(waits.note.as_deref(), Some("on RT-2 to merge"));
    let noted: DateTime<Utc> = "2026-12-01T10:00:00Z".parse().expect("a valid time");
    assert_eq!(waits.noted_at, Some(noted));
}

#[tokio::test]
async fn waiting_prefix_with_nothing_after_it_waits_on_nothing() {
    let mut blocked = with_state(node("RT-1"), "Blocked", "started");
    blocked["comments"] = json!({ "nodes": [
        { "body": "Waiting:   ", "createdAt": "2026-12-01T10:00:00.000Z" }
    ] });
    let fake = fake_of(vec![page(vec![blocked], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    assert_eq!(read.issues[0].waits_on, None);
}

#[tokio::test]
async fn a_doing_issue_with_an_open_blocker_waits_on_nothing() {
    let mut doing = with_state(node("RT-1"), "In Progress", "started");
    doing["inverseRelations"] = json!({ "nodes": [
        { "type": "blocks", "issue": {
            "identifier": "RT-2",
            "title": "Open blocker",
            "state": { "name": "Todo", "type": "unstarted" }
        } }
    ] });
    let fake = fake_of(vec![page(vec![doing], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    assert_eq!(read.issues[0].waits_on, None);
}

#[tokio::test]
async fn a_related_relation_is_not_a_blocker() {
    let mut blocked = with_state(node("RT-1"), "Blocked", "started");
    blocked["inverseRelations"] = json!({ "nodes": [
        { "type": "related", "issue": {
            "identifier": "RT-2",
            "title": "Related issue",
            "url": "https://linear.app/acme/issue/RT-2/related",
            "state": { "name": "Todo", "type": "unstarted" }
        } }
    ] });
    blocked["comments"] = json!({ "nodes": [
        { "body": "Waiting: on review", "createdAt": "2026-12-01T10:00:00.000Z" }
    ] });
    let fake = fake_of(vec![page(vec![blocked], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");
    let waits = read.issues[0]
        .waits_on
        .as_ref()
        .expect("the note keeps the wait");
    assert_eq!(waits.blockers, Vec::<PlanIssueRef>::new());
    assert_eq!(waits.note.as_deref(), Some("on review"));
}

#[tokio::test]
async fn null_optional_fields_are_tolerated() {
    let mut bare = node("RT-1");
    bare["project"] = Value::Null;
    bare["assignee"] = Value::Null;
    bare["labels"] = Value::Null;
    bare["releases"] = Value::Null;
    bare["inverseRelations"] = Value::Null;
    bare["comments"] = Value::Null;
    let mut filled = node("RT-2");
    filled["assignee"] = json!({ "name": "Owner" });
    filled["labels"] = json!({ "nodes": [ { "name": "bug" }, { "name": "plan" } ] });
    filled["releases"] = json!({ "nodes": [ { "name": "v1" } ] });
    let fake = fake_of(vec![page(vec![bare, filled], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let read = result.expect("the read succeeds");

    assert_eq!(read.issues[0].project_id, None);
    assert_eq!(read.issues[0].assignee, None);
    assert_eq!(read.issues[0].labels, Vec::<String>::new());
    assert_eq!(read.issues[0].releases, Vec::<String>::new());
    assert_eq!(read.issues[1].assignee.as_deref(), Some("Owner"));
    assert_eq!(read.issues[1].labels, vec!["bug", "plan"]);
    assert_eq!(read.issues[1].releases, vec!["v1"]);
}

#[tokio::test]
async fn done_issues_go_newest_first() {
    let mut first = with_state(node("RT-1"), "Done", "completed");
    first["completedAt"] = json!("2026-12-10T10:00:00.000Z");
    let mut second = with_state(node("RT-2"), "Done", "completed");
    second["completedAt"] = json!("2026-12-12T09:00:00.000Z");
    let mut third = with_state(node("RT-3"), "Done", "completed");
    third["completedAt"] = json!("2026-12-10T11:00:00.000Z");
    let mut fourth = with_state(node("RT-4"), "Done", "completed");
    fourth["completedAt"] = json!("2026-12-10T11:00:00.000Z");
    let fake = fake_of(vec![page(vec![first, second, third, fourth], None)]);

    let (result, _) = done(&fake, &["RT"]).await;
    let read = result.expect("the done read succeeds");

    assert_eq!(
        identifiers(&read.issues),
        vec!["RT-2", "RT-4", "RT-3", "RT-1"]
    );
    assert_eq!(read.issues[0].column, PlanColumn::Done);
    assert_eq!(
        fake.requests()[0]["variables"]["filter"],
        json!({
            "team": { "key": { "in": ["RT"] } },
            "state": { "type": { "eq": "completed" } },
            "completedAt": { "gt": "-P7D" }
        })
    );
}

#[tokio::test]
async fn errors_map_to_the_transport_error() {
    let (err, usage) = error_of(reply(401, Value::Null)).await;
    assert!(matches!(err, LinearError::Rejected), "{err:?}");
    assert!(!usage.rate_limited);

    let auth = reply(
        200,
        json!({
            "data": null,
            "errors": [ {
                "message": "Authentication required",
                "extensions": { "code": "AUTHENTICATION_ERROR" }
            } ]
        }),
    );
    let (err, _) = error_of(auth).await;
    assert!(matches!(err, LinearError::Rejected), "{err:?}");

    let (err, usage) = error_of(reply(429, Value::Null)).await;
    assert!(matches!(err, LinearError::RateLimited), "{err:?}");
    assert!(usage.rate_limited);

    let limited = reply(
        400,
        json!({
            "errors": [ {
                "message": "Rate limit exceeded",
                "extensions": { "code": "RATELIMITED" }
            } ]
        }),
    );
    let (err, usage) = error_of(limited).await;
    assert!(matches!(err, LinearError::RateLimited), "{err:?}");
    assert!(usage.rate_limited);
    assert_eq!(err.to_string(), "Linear's rate limit is used up");

    let (err, usage) = error_of(reply(500, Value::Null)).await;
    assert!(matches!(err, LinearError::Status(500)), "{err:?}");
    assert!(!usage.rate_limited);
}

async fn error_of(reply: LinearReply) -> (LinearError, Usage) {
    let fake = fake_of(vec![reply]);
    let (result, usage) = open(&fake, &["RT"]).await;
    (result.expect_err("the read fails"), usage)
}

#[tokio::test]
async fn a_malformed_node_fails_the_read_with_shape() {
    let mut broken = node("RT-1");
    broken["identifier"] = Value::Null;
    let fake = fake_of(vec![page(vec![broken], None)]);
    let (result, _) = open(&fake, &["RT"]).await;
    let err = result.expect_err("a malformed node fails the read");
    assert!(matches!(err, LinearError::Shape(_)), "{err:?}");
}

#[tokio::test]
async fn next_delay_waits_for_the_reset_after_a_rate_limit() {
    assert_eq!(next_delay(&Usage::default(), NOW_MS), None);

    let requests_spent = Usage {
        last_rate: RateHeaders {
            requests_remaining: Some(0),
            requests_reset_ms: Some(NOW_MS + 90_000),
            ..RateHeaders::default()
        },
        ..Usage::default()
    };
    assert_eq!(
        next_delay(&requests_spent, NOW_MS),
        Some(Duration::from_secs(90))
    );

    let complexity_spent = Usage {
        last_rate: RateHeaders {
            complexity_remaining: Some(0),
            complexity_reset_ms: Some(NOW_MS + 90_000),
            ..RateHeaders::default()
        },
        ..Usage::default()
    };
    assert_eq!(
        next_delay(&complexity_spent, NOW_MS),
        Some(Duration::from_secs(90))
    );

    let limited = Usage {
        last_rate: RateHeaders {
            requests_remaining: Some(5),
            requests_reset_ms: Some(NOW_MS + 90_000),
            ..RateHeaders::default()
        },
        rate_limited: true,
        ..Usage::default()
    };
    assert_eq!(next_delay(&limited, NOW_MS), Some(Duration::from_secs(90)));

    let limited_no_reset = Usage {
        rate_limited: true,
        ..Usage::default()
    };
    assert_eq!(
        next_delay(&limited_no_reset, NOW_MS),
        Some(Duration::from_secs(60))
    );

    let past = Usage {
        last_rate: RateHeaders {
            requests_remaining: Some(0),
            requests_reset_ms: Some(NOW_MS - 120_000),
            ..RateHeaders::default()
        },
        ..Usage::default()
    };
    assert_eq!(next_delay(&past, NOW_MS), Some(Duration::from_secs(60)));

    let far = Usage {
        last_rate: RateHeaders {
            complexity_remaining: Some(0),
            complexity_reset_ms: Some(NOW_MS + 3 * 60 * 60 * 1000),
            ..RateHeaders::default()
        },
        ..Usage::default()
    };
    assert_eq!(next_delay(&far, NOW_MS), Some(Duration::from_secs(3600)));
}

async fn joined(open_nodes: Vec<Value>, done_nodes: Vec<Value>) -> Vec<PlanIssue> {
    let open_fake = fake_of(vec![page(open_nodes, None)]);
    let done_fake = fake_of(vec![page(done_nodes, None)]);
    let key = key();
    let team_keys = teams(&["RT"]);
    let (open_read, _) = read_open(&open_fake, &key, &team_keys).await;
    let (done_read, _) = read_done(&done_fake, &key, &team_keys).await;
    let (issues, _) = join_board(
        &open_read.expect("the open read succeeds"),
        &done_read.expect("the done read succeeds"),
    );
    issues
}

#[tokio::test]
async fn an_issue_in_both_reads_is_listed_once() {
    let open = with_updated_at(
        with_state(node("RT-1"), "In Progress", "started"),
        "2026-12-10T10:00:00.000Z",
    );
    let done_older = with_updated_at(
        with_state(node("RT-1"), "Done", "completed"),
        "2026-12-08T10:00:00.000Z",
    );
    let issues = joined(vec![open.clone()], vec![done_older]).await;
    assert_eq!(identifiers(&issues), vec!["RT-1"]);
    assert_eq!(issues[0].column, PlanColumn::Doing);

    let open_old = with_updated_at(
        with_state(node("RT-1"), "In Progress", "started"),
        "2026-12-08T10:00:00.000Z",
    );
    let open_other = with_updated_at(node("RT-2"), "2026-12-12T10:00:00.000Z");
    let done_new = with_updated_at(
        with_state(node("RT-1"), "Done", "completed"),
        "2026-12-10T10:00:00.000Z",
    );
    let done_other = with_updated_at(
        with_state(node("RT-3"), "Done", "completed"),
        "2026-12-01T10:00:00.000Z",
    );
    let issues = joined(vec![open_old, open_other], vec![done_new, done_other]).await;
    assert_eq!(identifiers(&issues), vec!["RT-2", "RT-3", "RT-1"]);
    let kept = issues
        .iter()
        .find(|issue| issue.identifier == "RT-1")
        .expect("one RT-1");
    assert_eq!(kept.column, PlanColumn::Done);

    let open = with_updated_at(
        with_state(node("RT-1"), "In Progress", "started"),
        "2026-12-10T10:00:00.000Z",
    );
    let done = with_updated_at(
        with_state(node("RT-1"), "Done", "completed"),
        "2026-12-10T10:00:00.000Z",
    );
    let issues = joined(vec![open], vec![done]).await;
    assert_eq!(identifiers(&issues), vec!["RT-1"]);
    assert_eq!(issues[0].column, PlanColumn::Doing);

    let open = with_updated_at(
        with_state(node("RT-1"), "In Progress", "started"),
        "2026-12-09T10:00:00.000Z",
    );
    let done = with_state(node("RT-1"), "Done", "completed");
    let issues = joined(vec![open], vec![done]).await;
    assert_eq!(identifiers(&issues), vec!["RT-1"]);
    assert_eq!(issues[0].column, PlanColumn::Doing);

    let open = with_state(node("RT-1"), "In Progress", "started");
    let done = with_updated_at(
        with_state(node("RT-1"), "Done", "completed"),
        "2026-12-09T10:00:00.000Z",
    );
    let issues = joined(vec![open], vec![done]).await;
    assert_eq!(identifiers(&issues), vec!["RT-1"]);
    assert_eq!(issues[0].column, PlanColumn::Doing);
}

#[tokio::test]
async fn one_project_in_open_and_done_is_listed_once() {
    let open_fake = fake_of(vec![page(
        vec![
            with_project(node("RT-2"), "p-plan", "Plan", 0.0),
            with_project(node("RT-1"), "p-b", "B", 1.0),
        ],
        None,
    )]);
    let done_fake = fake_of(vec![page(
        vec![
            with_project(
                with_state(node("RT-3"), "Done", "completed"),
                "p-plan",
                "Plan",
                0.0,
            ),
            with_project(
                with_state(node("RT-4"), "Done", "completed"),
                "p-a",
                "A",
                0.5,
            ),
        ],
        None,
    )]);
    let key = key();
    let team_keys = teams(&["RT"]);
    let (open_read, _) = read_open(&open_fake, &key, &team_keys).await;
    let (done_read, _) = read_done(&done_fake, &key, &team_keys).await;
    let open_read = open_read.expect("the open read succeeds");
    let done_read = done_read.expect("the done read succeeds");

    let (issues, projects) = join_board(&open_read, &done_read);

    assert_eq!(identifiers(&issues), vec!["RT-2", "RT-1", "RT-4", "RT-3"]);
    let project_ids: Vec<&str> = projects.iter().map(|project| project.id.as_str()).collect();
    assert_eq!(project_ids, vec!["p-plan", "p-a", "p-b"]);
    assert_eq!(projects[0].team_keys, vec!["RT".to_owned()]);
}

#[tokio::test]
async fn each_scope_posts_the_plan_board_query_and_its_filter() {
    let key = key();
    let team_keys = teams(&["RT", "OPS"]);

    let open_fake = fake_of(vec![page(Vec::new(), None)]);
    open_fake_check(&open_fake, &key, &team_keys).await;
    let request = open_fake.requests()[0].clone();
    let query = request["query"].as_str().expect("a query string");
    assert!(
        query.starts_with("query PlanBoard($filter: IssueFilter, $first: Int, $after: String)")
    );
    assert!(query.contains(
        "comments(filter: {body: {startsWith: \"Waiting:\"}}, orderBy: createdAt, first: 1)"
    ));
    assert!(query.contains("inverseRelations(first: 10)"));
    assert_eq!(request["variables"]["first"], json!(100));
    assert_eq!(
        request["variables"]["filter"],
        json!({
            "team": { "key": { "in": ["RT", "OPS"] } },
            "state": { "type": { "in": ["unstarted", "started"] } }
        })
    );

    let done_fake = fake_of(vec![page(Vec::new(), None)]);
    let (result, _) = read_done(&done_fake, &key, &team_keys).await;
    result.expect("the done read succeeds");
    assert_eq!(
        done_fake.requests()[0]["variables"]["filter"],
        json!({
            "team": { "key": { "in": ["RT", "OPS"] } },
            "state": { "type": { "eq": "completed" } },
            "completedAt": { "gt": "-P7D" }
        })
    );

    let backlog_fake = fake_of(vec![page(Vec::new(), None)]);
    let (result, _) = read_backlog(&backlog_fake, &key, &team_keys).await;
    result.expect("the backlog read succeeds");
    assert_eq!(
        backlog_fake.requests()[0]["variables"]["filter"],
        json!({
            "team": { "key": { "in": ["RT", "OPS"] } },
            "state": { "type": { "in": ["backlog", "triage"] } }
        })
    );
}

async fn open_fake_check(fake: &Fake, key: &Secret, team_keys: &[String]) {
    let (result, _) = read_open(fake, key, team_keys).await;
    result.expect("the open read succeeds");
}
