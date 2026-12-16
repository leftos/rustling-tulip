//! The Plan shots: the board, backlog and issue detail and their replies.

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Utc};
use gpui::{App, Window};
use protocol::{ClientMessage, DaemonMessage};
use rustling_tulip_native::RootView;
use serde_json::{Value, json};

use crate::consts::{DECK_CLIENT, DECK_SERVER, TULIP, YAAT};
use crate::fixture::parse_message;
use crate::phone_data::phone_linear_context;
use crate::view::View;

/// The issue the Plan detail shots open.
const PLAN_DETAIL_ISSUE: &str = "RT-135";

/// The issue `plan-detail-start` opens with its Start form open.
pub(super) const PLAN_START_ISSUE: &str = "RT-143";

/// The issue `plan-detail-answer` opens with its Answer in a session form open.
pub(super) const PLAN_ANSWER_ISSUE: &str = "RT-128";

/// The Plan shots' Plan tab.
const PLAN_TAB: &str = "tab-plan";

/// Opens the Plan tab, as the rail's Plan button does.
pub(super) fn open_plan(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.open_or_focus_plan(window, cx));
    Ok(())
}

/// Opens the Plan tab with its Backlog column, as presses on the rail's Plan
/// button and the header's Backlog chip do.
pub(super) fn open_plan_backlog(window: &mut Window, cx: &mut App) -> Result<()> {
    open_plan(window, cx)?;
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, RootView::toggle_plan_backlog);
    Ok(())
}

/// Opens the Plan tab with [`PLAN_DETAIL_ISSUE`]'s detail, as a press on the
/// rail's Plan button and on the issue's card do.
pub(super) fn open_plan_detail(window: &mut Window, cx: &mut App) -> Result<()> {
    open_plan_detail_of(PLAN_DETAIL_ISSUE, window, cx)
}

/// Opens the Plan tab with `identifier`'s detail, as a press on the issue's
/// card does.
pub(super) fn open_plan_detail_of(
    identifier: &str,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    open_plan(window, cx)?;
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.toggle_plan_detail(identifier, window, cx);
    });
    Ok(())
}

/// The Plan detail shots' answer to the `GetPlanIssue` `msg`: the Linear
/// context that links the description's identifiers, then the issue's detail.
/// RT-135 is the blocked issue with a description, three comments and three
/// sub-issues; any other issue of the board has a one-line description with no
/// comments or sub-issues.
pub(super) fn shot_plan_detail(
    msg: &ClientMessage,
    now: DateTime<Utc>,
) -> Result<Vec<DaemonMessage>> {
    const DESCRIPTION: &str = "The Plan tab draws the board the daemon already serves, so \
        nobody leaves the app to see what is next.\n\n\
        ## What it shows\n\n\
        - [x] The repo pills and **Active only**\n\
        - [x] Four columns, To do in project groups\n\
        - [ ] The live session on each card, as RT-139 marks it\n\n\
        ```rust\nlet columns = store.columns(filter, &live, &expanded);\n```\n\n\
        Cards open this pane; see RT-141 for its layout.\n";
    const OTHER_DESCRIPTION: &str =
        "Starts a session on the issue from its detail, in a new worktree.";
    let ClientMessage::GetPlanIssue {
        identifier,
        request_id,
    } = msg
    else {
        bail!("not an issue request");
    };
    let mut issue = shot_plan_issues(now)
        .into_iter()
        .find(|issue| issue["identifier"] == identifier.as_str())
        .context("the detail's issue")?;
    if identifier != PLAN_DETAIL_ISSUE {
        let detail = parse_message(json!({
            "type": "plan_issue_detail",
            "request_id": request_id,
            "detail": {
                "issue": issue,
                "description": OTHER_DESCRIPTION,
                "comments": [],
                "children": [],
                "fetched_at": now,
            },
        }))
        .context("the Plan issue detail")?;
        return Ok(vec![phone_linear_context(), detail]);
    }
    issue["project_id"] = json!("plan");
    issue["parent"] = json!("RT-56");
    issue["labels"] = json!(["native", "plan"]);
    issue["releases"] = json!(["vNext"]);
    issue["assignee"] = json!("Sam");
    issue["waits_on"]["note"] = json!("the read and the backlog land first");
    issue["waits_on"]["noted_at"] = json!(now - chrono::Duration::hours(5));
    let comment = |author: Option<&str>, hours: i64, body: &str| {
        json!({
            "author": author,
            "body": body,
            "created_at": now - chrono::Duration::hours(hours),
        })
    };
    let child = |id: &str, title: &str, column: &str| json!({ "identifier": id, "title": title, "column": column });
    let detail = parse_message(json!({
        "type": "plan_issue_detail",
        "request_id": request_id,
        "detail": {
            "issue": issue,
            "description": DESCRIPTION,
            "comments": [
                comment(None, 75, "Mapped the board's wire types onto the columns."),
                comment(Some("Robin"), 30, "Keep the cards to two lines, with `…` past that."),
                comment(Some("Sam"), 5, "Waiting: the read and the backlog land first, see RT-134."),
            ],
            "children": [
                child("RT-136", "Wire types for the board's columns and cards", "done"),
                child("RT-137", "Parse the waiting note into a card's reason", "doing"),
                child("RT-138", "Link Doing cards to their live session", "todo"),
            ],
            "fetched_at": now,
        },
    }))
    .context("the Plan issue detail")?;
    Ok(vec![phone_linear_context(), detail])
}

/// The `plan-backlog` shot's answer to the `GetPlanBacklog` `msg`: four
/// fresh issues of RT, two of YA from a copy 25 minutes old, none else.
pub(super) fn shot_backlog(msg: &ClientMessage, now: DateTime<Utc>) -> Result<DaemonMessage> {
    let ClientMessage::GetPlanBacklog {
        team_key,
        request_id,
    } = msg
    else {
        bail!("not a backlog request");
    };
    let team = team_key.as_str();
    let issue = |id, priority, title| shot_plan_issue(id, "backlog", priority, title, json!({}));
    let issues = match team {
        "RT" => vec![
            issue("RT-150", 3, "Group the Done column by day"),
            issue("RT-151", 4, "Drag a card between the columns of the board"),
            issue("RT-152", 0, "Colour the cards by label"),
            issue("RT-153", 4, "Show an issue's estimate"),
        ],
        "YA" => vec![
            issue("YA-70", 2, "Read the winds aloft forecast"),
            issue("YA-71", 0, "Replay a recorded approach"),
        ],
        _ => Vec::new(),
    };
    let stale = team == "YA";
    let minutes = if stale { 25 } else { 1 };
    parse_message(json!({
        "type": "plan_backlog",
        "request_id": request_id,
        "team_key": team,
        "issues": issues,
        "fetched_at": now - chrono::Duration::minutes(minutes),
        "stale": stale,
    }))
    .context("the Plan backlog")
}

/// The daemon's answer to a Plan shot's `OpenPlanTab` `id`: the new tab,
/// then the open's reply naming it.
pub(super) fn plan_opened(id: &str) -> Result<Vec<DaemonMessage>> {
    let tab = serde_json::from_value(json!({
        "id": PLAN_TAB,
        "name": "Plan",
        "content": { "kind": "plan" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the Plan tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::PlanTabOpened {
            id: id.to_owned(),
            tab_id: PLAN_TAB.to_owned(),
        },
    ])
}

/// The board `view` draws at `now`: no key on the host, the last good copy
/// after a failed read, or a fresh one.
pub(super) fn shot_plan(view: View, now: DateTime<Utc>) -> Result<DaemonMessage> {
    let mut board = if view == View::PlanEmpty {
        json!({ "problem": "no_key" })
    } else if matches!(view, View::DashboardRepo | View::DashboardRepoNarrow) {
        shot_lanes_board(now)
    } else {
        json!({
            "fetched_at": now - chrono::Duration::seconds(70),
            "repos": [
                { "repo_id": TULIP, "team_key": "RT", "source": "saved" },
                { "repo_id": YAAT, "team_key": "YA", "source": "inferred" },
                { "repo_id": DECK_SERVER, "team_key": "FD", "source": "inferred" },
            ],
            "projects": [{ "id": "plan", "name": "Plan tab", "url": "" }],
            "issues": shot_plan_issues(now),
        })
    };
    if view == View::PlanBacklog
        && let Some(repos) = board["repos"].as_array_mut()
    {
        repos.push(json!({ "repo_id": DECK_CLIENT, "source": "none" }));
    }
    if matches!(view, View::PlanDetail | View::PlanDetailNarrow)
        && let Some(issues) = board["issues"].as_array_mut()
    {
        for issue in issues {
            if issue["identifier"] == PLAN_DETAIL_ISSUE {
                issue["session_ids"] = json!(["s-petal"]);
                issue["state"] =
                    json!({ "name": "Blocked", "kind": "started", "color": "#eb5757" });
            }
        }
    }
    if view == View::PlanError {
        board["fetched_at"] = json!(now - chrono::Duration::minutes(14));
        board["stale"] = json!(true);
        board["error"] = json!(
            "Linear answered HTTP 503: the service is temporarily unavailable, try again later"
        );
    }
    parse_message(json!({ "type": "plan_board", "board": board })).context("the Plan board")
}

/// The By repo shots' board: five To do issues for `tulip`, none for `yaat`
/// and no team for the deck server.
fn shot_lanes_board(now: DateTime<Utc>) -> Value {
    let mut issues = shot_plan_todo();
    issues.truncate(5);
    json!({
        "fetched_at": now - chrono::Duration::seconds(70),
        "repos": [
            { "repo_id": TULIP, "team_key": "RT", "source": "saved" },
            { "repo_id": YAAT, "team_key": "YA", "source": "inferred" },
            { "repo_id": DECK_SERVER, "source": "none" },
        ],
        "issues": issues,
    })
}

/// One issue of the Plan shots: `id` in `column`, its team the identifier's,
/// with `extra`'s fields over the common ones.
fn shot_plan_issue(id: &str, column: &str, priority: usize, title: &str, extra: Value) -> Value {
    let label = ["No priority", "Urgent", "High", "Medium", "Low"][priority];
    let mut issue = json!({
        "identifier": id,
        "title": title,
        "url": format!("https://linear.app/acme/issue/{id}"),
        "team_key": id.split('-').next(),
        "column": column,
        "priority": priority,
        "priority_label": label,
    });
    if let (Some(fields), Value::Object(extra)) = (issue.as_object_mut(), extra) {
        fields.extend(extra);
    }
    issue
}

/// The Plan shots' To do issues: two groups, the first over seven cards with
/// a sub-issue.
fn shot_plan_todo() -> Vec<Value> {
    let in_plan = || json!({ "project_id": "plan" });
    let sub_issue = json!({ "project_id": "plan", "parent": "RT-141" });
    let none = || json!({});
    let todo = |id, priority, title, extra| shot_plan_issue(id, "todo", priority, title, extra);
    vec![
        todo("RT-140", 1, "Keep the board when a read fails", in_plan()),
        todo("RT-141", 2, "Dock the issue detail on the right", in_plan()),
        todo(
            "RT-142",
            3,
            "Render the description's checklists and links in the detail pane",
            sub_issue,
        ),
        todo("RT-143", 2, "Start a session from a card", in_plan()),
        todo("RT-144", 3, "Pick a repo's team from the header", in_plan()),
        todo("RT-145", 4, "Backlog column", in_plan()),
        todo("RT-146", 0, "Filter by label", in_plan()),
        todo("RT-147", 4, "Remember expanded groups", in_plan()),
        todo("RT-148", 4, "Keyboard walk over the cards", in_plan()),
        todo("FD-21", 3, "Negotiate protocol v24", none()),
        todo("FD-22", 0, "Drop the v22 shims", none()),
    ]
}

/// The Plan shots' issues: To do's, then two in Doing (one with a working
/// and an asking session), three Blocked (by issues, with a note, with
/// neither) and four Done.
fn shot_plan_issues(now: DateTime<Utc>) -> Vec<Value> {
    let done = |id, priority, title, hours: i64| {
        let at = now - chrono::Duration::hours(hours);
        shot_plan_issue(id, "done", priority, title, json!({ "completed_at": at }))
    };
    let doing = |id, title, state, sessions: &[&str]| {
        let state = json!({ "name": state, "kind": "started", "color": "#f2c94c" });
        let extra = json!({ "state": state, "session_ids": sessions });
        shot_plan_issue(id, "doing", 2, title, extra)
    };
    let blockers = json!({ "waits_on": { "blockers": [
        { "identifier": "RT-131", "title": "Board read" },
        { "identifier": "RT-134", "title": "Backlog and detail" },
    ] } });
    let note = json!({ "waits_on": {
        "note": "the owner picks between the two drawer layouts before this can be drawn",
    } });
    let mut issues = shot_plan_todo();
    issues.extend([
        doing(
            "RT-139",
            "Polish the petal footer and bring the recover dialog's keys in line with it",
            "In Progress",
            &["s-petal", "s-recover"],
        ),
        doing("YA-57", "Parse METAR remarks", "In Review", &[]),
        shot_plan_issue("RT-135", "blocked", 2, "Draw the Plan board", blockers),
        shot_plan_issue("RT-128", "blocked", 3, "Dashboard drawer layout", note),
        shot_plan_issue("YA-60", "blocked", 0, "Import the sector file", json!({})),
        done("RT-131", 2, "Read the board from Linear", 2),
        done("RT-127", 3, "Infer a repo's team from its commits", 9),
        done("YA-55", 4, "Tidy the approach gate", 30),
        done("FD-19", 0, "Log the negotiated version", 80),
    ]);
    issues
}
