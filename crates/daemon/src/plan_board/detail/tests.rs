#![expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]

use chrono::{DateTime, Utc};
use protocol::{LinearStateKind, PlanColumn, PlanIssueRef};
use serde_json::{Value, json};

use super::{DetailError, read_issue_detail};
use crate::linear::test_support::{Fake, KEY};
use crate::linear::{LinearError, LinearReply, RateHeaders};
use crate::user_env::Secret;

fn key() -> Secret {
    Secret::new(KEY.to_owned())
}

fn time(text: &str) -> DateTime<Utc> {
    text.parse::<DateTime<Utc>>().expect("a valid time")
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
    })
}

fn child(identifier: &str, sort: f64, state: &Value) -> Value {
    json!({
        "identifier": identifier,
        "title": format!("Child {identifier}"),
        "url": format!("https://linear.app/acme/issue/{identifier}"),
        "state": state,
        "subIssueSortOrder": sort,
    })
}

fn reply_with_issue(issue: &Value) -> Fake {
    let fake = Fake::default();
    fake.push_reply(LinearReply {
        status: 200,
        body: json!({ "data": { "issue": issue } }),
        rate: RateHeaders::default(),
    });
    fake
}

fn blocked_issue() -> Value {
    let mut issue = node("RT-14");
    issue["description"] = json!("A detailed description.");
    issue["priority"] = json!(2);
    issue["priorityLabel"] = json!("High");
    issue["updatedAt"] = json!("2026-12-14T10:00:00.000Z");
    issue["completedAt"] = json!("2026-12-14T09:00:00.000Z");
    issue["state"] = json!({ "name": "Blocked", "type": "started", "color": "#f2c94c" });
    issue["project"] = json!({
        "id": "proj-1",
        "name": "Plan",
        "url": "https://linear.app/acme/project/proj-1",
        "sortOrder": 1.0
    });
    issue["parent"] = json!({
        "id": "id-RT-0",
        "identifier": "RT-0",
        "state": { "type": "completed" }
    });
    issue["assignee"] = json!({ "name": "Sam" });
    issue["labels"] = json!({ "nodes": [ { "name": "plan" }, { "name": "backend" } ] });
    issue["releases"] = json!({ "nodes": [ { "name": "v1.0" } ] });
    issue["inverseRelations"] = json!({ "nodes": [ {
        "type": "blocks",
        "issue": {
            "identifier": "RT-2",
            "title": "Blocker",
            "url": "https://linear.app/acme/issue/RT-2",
            "state": { "name": "In Progress", "type": "started", "color": "#0f0" }
        }
    } ] });
    issue["comments"] = json!({ "nodes": [
        {
            "body": "Waiting: blocked on RT-2",
            "createdAt": "2026-12-14T12:00:00.000Z",
            "user": null,
            "botActor": { "name": "Linear Bot" }
        },
        {
            "body": "Working on it",
            "createdAt": "2026-12-14T11:00:00.000Z",
            "user": { "name": "Sam" },
            "botActor": null
        },
        {
            "body": "Earlier",
            "createdAt": "2026-12-14T10:00:00.000Z",
            "user": null,
            "botActor": null
        }
    ] });
    issue["children"] = json!({ "nodes": [
        child(
            "RT-10",
            1.0,
            &json!({ "name": "Todo", "type": "unstarted", "color": "#1" })
        ),
        child(
            "RT-4",
            0.5,
            &json!({ "name": "Canceled", "type": "canceled", "color": "#2" })
        ),
        child(
            "RT-3",
            2.0,
            &json!({ "name": "Done", "type": "completed", "color": "#3" })
        ),
        child(
            "RT-2",
            1.0,
            &json!({ "name": "In Progress", "type": "started", "color": "#4" })
        ),
    ] });
    issue
}

#[tokio::test]
async fn the_whole_mapping_comes_from_one_reply() {
    let now = time("2026-12-15T12:00:00Z");
    let fake = reply_with_issue(&blocked_issue());

    let (result, usage) = read_issue_detail(&fake, &key(), "RT-14", now).await;
    let detail = result.expect("the detail parses");
    let issue = &detail.issue;

    assert_eq!(usage.requests, 1);
    assert_eq!(detail.fetched_at, now);
    assert_eq!(detail.description, "A detailed description.");
    assert_eq!(issue.identifier, "RT-14");
    assert_eq!(issue.title, "Title of RT-14");
    assert_eq!(issue.url, "https://linear.app/acme/issue/RT-14/title");
    assert_eq!(issue.team_key, "RT");
    assert_eq!(issue.column, PlanColumn::Blocked);
    let state = issue.state.as_ref().expect("the state is kept");
    assert_eq!(state.name, "Blocked");
    assert_eq!(state.kind, LinearStateKind::Started);
    assert_eq!(state.color, "#f2c94c");
    assert_eq!(issue.priority, 2);
    assert_eq!(issue.priority_label, "High");
    assert_eq!(issue.project_id.as_deref(), Some("proj-1"));
    assert_eq!(detail.project_name.as_deref(), Some("Plan"));
    assert_eq!(issue.parent.as_deref(), Some("RT-0"), "whatever its state");
    assert_eq!(issue.labels, ["plan", "backend"]);
    assert_eq!(issue.releases, ["v1.0"]);
    assert_eq!(issue.assignee.as_deref(), Some("Sam"));
    assert_eq!(issue.updated_at, Some(time("2026-12-14T10:00:00Z")));
    assert_eq!(issue.completed_at, Some(time("2026-12-14T09:00:00Z")));
    assert_eq!(issue.session_ids, Vec::<String>::new());
    let waits = issue.waits_on.as_ref().expect("the blocked issue waits");
    assert_eq!(waits.blockers.len(), 1);
    assert_eq!(waits.blockers[0].identifier, "RT-2");
    assert_eq!(waits.blockers[0].title, "Blocker");
    assert_eq!(waits.blockers[0].column, Some(PlanColumn::Doing));
    assert_eq!(waits.note.as_deref(), Some("blocked on RT-2"));
    assert_eq!(waits.noted_at, Some(time("2026-12-14T12:00:00Z")));
    let comments: Vec<(&str, Option<&str>)> = detail
        .comments
        .iter()
        .map(|comment| (comment.body.as_str(), comment.author.as_deref()))
        .collect();
    assert_eq!(
        comments,
        [
            ("Earlier", None),
            ("Working on it", Some("Sam")),
            ("Waiting: blocked on RT-2", Some("Linear Bot")),
        ],
        "oldest first, with the bot's name when the user is absent"
    );
    let children: Vec<&str> = detail
        .children
        .iter()
        .map(|child| child.identifier.as_str())
        .collect();
    assert_eq!(
        children,
        ["RT-4", "RT-2", "RT-10", "RT-3"],
        "by subIssueSortOrder then identifier number"
    );
    assert_eq!(
        detail.children[0].column, None,
        "a canceled child has no column"
    );
    assert_eq!(detail.children[1].column, Some(PlanColumn::Doing));
    assert_eq!(detail.children[2].column, Some(PlanColumn::Todo));
    assert_eq!(detail.children[3].column, Some(PlanColumn::Done));
    assert_eq!(
        detail.children[0],
        PlanIssueRef {
            identifier: "RT-4".to_owned(),
            title: "Child RT-4".to_owned(),
            url: Some("https://linear.app/acme/issue/RT-4".to_owned()),
            column: None,
        }
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["variables"]["id"], json!("RT-14"));
    let query = requests[0]["query"].as_str().expect("a query");
    assert!(
        query.starts_with("query PlanIssue($id: String!)"),
        "{query}"
    );
}

#[tokio::test]
async fn a_missing_description_is_empty() {
    let now = time("2026-12-15T12:00:00Z");
    let fake = reply_with_issue(&node("RT-15"));

    let (result, _) = read_issue_detail(&fake, &key(), "RT-15", now).await;
    let detail = result.expect("the detail parses");

    assert_eq!(detail.description, "");
    assert_eq!(detail.issue.completed_at, None);
}

#[tokio::test]
async fn a_canceled_issue_has_the_unknown_column_and_keeps_its_state() {
    let now = time("2026-12-15T12:00:00Z");
    let mut issue = node("RT-9");
    issue["state"] = json!({ "name": "Canceled", "type": "canceled", "color": "#999" });
    issue["children"] = json!({ "nodes": [] });
    issue["comments"] = json!({ "nodes": [] });
    let fake = reply_with_issue(&issue);

    let (result, _) = read_issue_detail(&fake, &key(), "RT-9", now).await;
    let detail = result.expect("the detail parses");

    assert_eq!(detail.issue.column, PlanColumn::Unknown);
    let state = detail.issue.state.as_ref().expect("the state is kept");
    assert_eq!(state.name, "Canceled");
    assert_eq!(state.kind, LinearStateKind::Canceled);
    assert_eq!(detail.issue.waits_on, None);
}

#[tokio::test]
async fn an_entity_not_found_error_is_not_found_and_no_failure() {
    let now = time("2026-12-15T12:00:00Z");
    let fake = Fake::default();
    fake.push_reply(LinearReply {
        status: 200,
        body: json!({
            "data": null,
            "errors": [ {
                "message": "Entity not found: Issue",
                "extensions": { "code": "INPUT_ERROR" }
            } ]
        }),
        rate: RateHeaders::default(),
    });

    let (result, _) = read_issue_detail(&fake, &key(), "RT-404", now).await;
    let err = result.expect_err("the issue does not exist");

    assert!(matches!(err, DetailError::NotFound), "{err:?}");
    assert!(err.failure().is_none(), "not found is no failure");
}

#[tokio::test]
async fn other_errors_are_linear_failures() {
    let now = time("2026-12-15T12:00:00Z");
    let fake = Fake::default();
    fake.push_reply(LinearReply {
        status: 200,
        body: json!({
            "data": null,
            "errors": [ { "message": "Internal error", "extensions": { "code": "INTERNAL" } } ]
        }),
        rate: RateHeaders::default(),
    });
    let (result, _) = read_issue_detail(&fake, &key(), "RT-1", now).await;
    let err = result.expect_err("a graphql error fails the read");
    assert!(
        matches!(err, DetailError::Linear(LinearError::GraphQl(_))),
        "{err:?}"
    );
    let failure = err.failure().expect("a failure settles the loan");
    assert!(!failure.rejected);

    let fake = Fake::default();
    fake.push_reply(LinearReply {
        status: 401,
        body: Value::Null,
        rate: RateHeaders::default(),
    });
    let (result, _) = read_issue_detail(&fake, &key(), "RT-1", now).await;
    let err = result.expect_err("a refused key fails the read");
    assert!(
        matches!(err, DetailError::Linear(LinearError::Rejected)),
        "{err:?}"
    );
    assert!(err.failure().expect("a failure").rejected);
}
