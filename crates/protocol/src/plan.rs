//! The Plan tab's wire types: the Linear board a watching client is sent, the
//! repos, projects and issues on it, and the backlog and issue detail answers.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::LinearState;

/// The Plan board a watching client is sent.
///
/// `fetched_at` and `issues` describe the last good read; `stale` and `error`
/// say that the last read failed and why, keeping the last good read;
/// `problem` says why there is no board at all.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct PlanBoard {
    /// When the daemon last read the board from Linear; `None` before the
    /// first good read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<DateTime<Utc>>,
    /// The last read failed, so the board is the cached copy.
    #[serde(default)]
    pub stale: bool,
    /// Why the last read failed, when `stale` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why there is no board at all, when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<PlanProblem>,
    /// Every repo on the host and the Linear team it reads.
    #[serde(default)]
    pub repos: Vec<PlanRepo>,
    /// The host's Linear projects, in Linear's order.
    #[serde(default)]
    pub projects: Vec<PlanProject>,
    /// The issues on the board: To do, Doing, Blocked and the last seven days'
    /// Done, in board order.
    #[serde(default)]
    pub issues: Vec<PlanIssue>,
}

/// Why there is no Plan board at all.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanProblem {
    /// The host has no Linear API key.
    NoKey,
    /// Linear refused the host's key.
    KeyRejected,
    /// The host's Linear switch is off.
    Off,
    /// The daemon runs offline.
    Offline,
    /// No repo on the host has a team.
    NoTeams,
    /// A reason this build does not know.
    #[serde(other)]
    Unknown,
}

/// One repo on the host and the Linear team its issues are read from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanRepo {
    /// The repo's id in the host's registry.
    pub repo_id: String,
    /// The repo's Linear team key; `None` when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_key: Option<String>,
    /// Where the team key came from.
    pub source: PlanTeamSource,
}

/// Where a repo's Linear team key came from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanTeamSource {
    /// The team key saved on the repo.
    Saved,
    /// The team key inferred from the repo's commits and branches.
    Inferred,
    /// The repo has no team.
    None,
    /// A source this build does not know.
    #[serde(other)]
    Unknown,
}

/// One Linear project on the host's board, listed in Linear's order.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanProject {
    /// The project's Linear id.
    pub id: String,
    /// The project's name.
    pub name: String,
    /// The project's Linear URL.
    pub url: String,
    /// The team keys the project belongs to.
    #[serde(default)]
    pub team_keys: Vec<String>,
}

/// Which column of the Plan board an issue sits in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanColumn {
    /// An issue in the backlog.
    Backlog,
    /// An issue to do.
    Todo,
    /// An issue being worked on.
    Doing,
    /// An issue waiting on blockers.
    Blocked,
    /// An issue finished in the last seven days.
    Done,
    /// A column this build does not know.
    #[serde(other)]
    Unknown,
}

/// One issue on the Plan board.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanIssue {
    /// The issue's identifier, such as `RT-134`.
    pub identifier: String,
    /// The issue's title.
    pub title: String,
    /// The issue's Linear URL.
    pub url: String,
    /// The team key the identifier carries.
    pub team_key: String,
    /// The column the issue sits in.
    pub column: PlanColumn,
    /// The issue's workflow state, when Linear reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<LinearState>,
    /// Linear's priority for the issue: 0 (none) to 4 (low).
    #[serde(default)]
    pub priority: u8,
    /// Linear's name for that priority, such as `Urgent`.
    #[serde(default)]
    pub priority_label: String,
    /// The Linear id of the issue's project, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// The parent issue's identifier while the parent is on the board too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The names of the labels on the issue.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The names of the releases the issue belongs to.
    #[serde(default)]
    pub releases: Vec<String>,
    /// The display name of the issue's assignee, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    /// When the issue last changed in Linear.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
    /// When Linear reports the issue completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// What blocks the issue, when it is blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_on: Option<PlanWait>,
    /// The ids of this daemon's live sessions working on the issue.
    #[serde(default)]
    pub session_ids: Vec<String>,
}

/// What a blocked issue waits on.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanWait {
    /// The open issues that block it.
    #[serde(default)]
    pub blockers: Vec<PlanIssueRef>,
    /// Its newest `Waiting:` comment, without that prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// When the note was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noted_at: Option<DateTime<Utc>>,
}

/// A reference to another issue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanIssueRef {
    /// The issue's identifier, such as `RT-134`.
    pub identifier: String,
    /// The issue's title.
    pub title: String,
    /// The issue's Linear URL, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The column the issue sits in, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<PlanColumn>,
}

/// One issue's whole detail for the Plan tab's docked pane.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanIssueDetail {
    /// The issue itself.
    pub issue: PlanIssue,
    /// The issue's description.
    pub description: String,
    /// The issue's comments, newest last.
    #[serde(default)]
    pub comments: Vec<PlanComment>,
    /// The issue's sub-issues.
    #[serde(default)]
    pub children: Vec<PlanIssueRef>,
    /// When the daemon fetched the detail.
    pub fetched_at: DateTime<Utc>,
    /// The issue's project's name, for a project the board does not list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
}

/// One comment on an issue.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanComment {
    /// The display name of the comment's author, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The comment's body.
    pub body: String,
    /// When the comment was written.
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::{ClientMessage, DaemonMessage, InboundClientMessage, LinearStateKind};

    fn time(text: &str) -> DateTime<Utc> {
        text.parse::<DateTime<Utc>>().expect("a valid time")
    }

    fn full_issue() -> PlanIssue {
        PlanIssue {
            identifier: "RT-134".to_string(),
            title: "Linear protocol messages".to_string(),
            url: "https://linear.app/leftos/issue/RT-134".to_string(),
            team_key: "RT".to_string(),
            column: PlanColumn::Blocked,
            state: Some(LinearState {
                name: "In Progress".to_string(),
                kind: LinearStateKind::Started,
                color: "#f2c94c".to_string(),
            }),
            priority: 2,
            priority_label: "High".to_string(),
            project_id: Some("proj-1".to_string()),
            parent: Some("RT-100".to_string()),
            labels: vec!["plan".to_string()],
            releases: vec!["v0.9.0-alpha".to_string()],
            assignee: Some("Sam".to_string()),
            updated_at: Some(time("2026-11-17T12:00:00Z")),
            completed_at: Some(time("2026-11-18T10:00:00Z")),
            waits_on: Some(PlanWait {
                blockers: vec![PlanIssueRef {
                    identifier: "RT-100".to_string(),
                    title: "Parent issue".to_string(),
                    url: Some("https://linear.app/leftos/issue/RT-100".to_string()),
                    column: Some(PlanColumn::Todo),
                }],
                note: Some("waiting on the design".to_string()),
                noted_at: Some(time("2026-11-17T13:00:00Z")),
            }),
            session_ids: vec!["s1".to_string()],
        }
    }

    fn full_board() -> PlanBoard {
        PlanBoard {
            fetched_at: Some(time("2026-11-18T09:30:00Z")),
            stale: true,
            error: Some("Linear answered HTTP 500".to_string()),
            problem: Some(PlanProblem::Off),
            repos: vec![PlanRepo {
                repo_id: "repo-1".to_string(),
                team_key: Some("RT".to_string()),
                source: PlanTeamSource::Saved,
            }],
            projects: vec![PlanProject {
                id: "proj-1".to_string(),
                name: "Plan tab".to_string(),
                url: "https://linear.app/leftos/project/plan-tab".to_string(),
                team_keys: vec!["RT".to_string()],
            }],
            issues: vec![full_issue()],
        }
    }

    fn full_detail() -> PlanIssueDetail {
        PlanIssueDetail {
            issue: full_issue(),
            description: "The board's wire types.".to_string(),
            comments: vec![PlanComment {
                author: Some("Sam".to_string()),
                body: "Waiting: the design".to_string(),
                created_at: time("2026-11-17T13:00:00Z"),
            }],
            children: vec![PlanIssueRef {
                identifier: "RT-135".to_string(),
                title: "Child issue".to_string(),
                url: None,
                column: None,
            }],
            fetched_at: time("2026-11-18T09:30:00Z"),
            project_name: Some("Plan tab".to_string()),
        }
    }

    #[test]
    fn board_round_trips_with_every_field() {
        let board = full_board();
        let json = serde_json::to_string(&board).expect("serialize");
        let back: PlanBoard = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, board);
        let empty = serde_json::to_string(&PlanBoard::default()).expect("serialize");
        assert_eq!(
            empty,
            r#"{"stale":false,"repos":[],"projects":[],"issues":[]}"#
        );
    }

    #[test]
    fn issue_detail_round_trips_with_every_field() {
        let detail = full_detail();
        let json = serde_json::to_string(&detail).expect("serialize");
        let back: PlanIssueDetail = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, detail);
        assert!(json.contains(r#""column":"blocked""#), "{json}");
        assert!(
            json.contains(r#""created_at":"2026-11-17T13:00:00Z""#),
            "{json}"
        );
        assert!(json.contains(r#""project_name":"Plan tab""#), "{json}");
    }

    #[test]
    fn an_issue_detail_without_a_project_name_decodes() {
        let mut old = serde_json::to_value(full_detail()).expect("serialize");
        old.as_object_mut()
            .expect("an object")
            .remove("project_name");
        let back: PlanIssueDetail = serde_json::from_value(old).expect("deserialize");
        assert_eq!(back.project_name, None);
        assert_eq!(back.issue, full_issue());
    }

    fn assert_round_trips<T>(json: &str)
    where
        T: Serialize + for<'de> Deserialize<'de>,
    {
        let back: T = serde_json::from_str(json).expect("deserialize");
        assert_eq!(serde_json::to_string(&back).expect("serialize"), json);
    }

    #[test]
    fn new_client_messages_round_trip() {
        let watch = ClientMessage::WatchPlan { on: true };
        let json = serde_json::to_string(&watch).expect("serialize");
        assert_eq!(json, r#"{"type":"watch_plan","on":true}"#);
        assert_round_trips::<ClientMessage>(&json);

        let backlog = ClientMessage::GetPlanBacklog {
            team_key: "RT".to_string(),
            request_id: Some("req-pb".to_string()),
        };
        let json = serde_json::to_string(&backlog).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"get_plan_backlog","team_key":"RT","request_id":"req-pb"}"#
        );
        assert_round_trips::<ClientMessage>(&json);

        let issue = ClientMessage::GetPlanIssue {
            identifier: "RT-134".to_string(),
            request_id: Some("req-pi".to_string()),
        };
        let json = serde_json::to_string(&issue).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"get_plan_issue","identifier":"RT-134","request_id":"req-pi"}"#
        );
        assert_round_trips::<ClientMessage>(&json);

        let team = ClientMessage::SetRepoLinearTeam {
            repo_id: "repo-1".to_string(),
            team_key: Some("RT".to_string()),
            request_id: Some("req-st".to_string()),
        };
        let json = serde_json::to_string(&team).expect("serialize");
        assert_eq!(
            json,
            r#"{"type":"set_repo_linear_team","repo_id":"repo-1","team_key":"RT","request_id":"req-st"}"#
        );
        assert_round_trips::<ClientMessage>(&json);
        let forget = r#"{"type":"set_repo_linear_team","repo_id":"repo-1"}"#;
        assert_round_trips::<ClientMessage>(forget);
    }

    #[test]
    fn new_daemon_messages_round_trip() {
        let board = DaemonMessage::PlanBoard {
            board: full_board(),
        };
        let json = serde_json::to_string(&board).expect("serialize");
        assert_round_trips::<DaemonMessage>(&json);

        let backlog = DaemonMessage::PlanBacklog {
            request_id: Some("req-pb".to_string()),
            team_key: "RT".to_string(),
            issues: vec![full_issue()],
            fetched_at: Some(time("2026-11-18T09:30:00Z")),
            stale: true,
        };
        let json = serde_json::to_string(&backlog).expect("serialize");
        assert_round_trips::<DaemonMessage>(&json);

        let detail = DaemonMessage::PlanIssueDetail {
            request_id: Some("req-pi".to_string()),
            detail: Box::new(full_detail()),
        };
        let json = serde_json::to_string(&detail).expect("serialize");
        assert_round_trips::<DaemonMessage>(&json);
    }

    #[test]
    fn the_seven_messages_have_snake_case_tags() {
        let client = [
            (ClientMessage::WatchPlan { on: false }, "watch_plan"),
            (
                ClientMessage::GetPlanBacklog {
                    team_key: "RT".to_string(),
                    request_id: None,
                },
                "get_plan_backlog",
            ),
            (
                ClientMessage::GetPlanIssue {
                    identifier: "RT-1".to_string(),
                    request_id: None,
                },
                "get_plan_issue",
            ),
            (
                ClientMessage::SetRepoLinearTeam {
                    repo_id: "repo-1".to_string(),
                    team_key: None,
                    request_id: None,
                },
                "set_repo_linear_team",
            ),
        ];
        for (msg, tag) in client {
            let value = serde_json::to_value(&msg).expect("serialize");
            assert_eq!(value["type"], tag, "{msg:?}");
        }
        let daemon = [
            (
                DaemonMessage::PlanBoard {
                    board: PlanBoard::default(),
                },
                "plan_board",
            ),
            (
                DaemonMessage::PlanBacklog {
                    request_id: None,
                    team_key: "RT".to_string(),
                    issues: Vec::new(),
                    fetched_at: None,
                    stale: false,
                },
                "plan_backlog",
            ),
            (
                DaemonMessage::PlanIssueDetail {
                    request_id: None,
                    detail: Box::new(full_detail()),
                },
                "plan_issue_detail",
            ),
        ];
        for (msg, tag) in daemon {
            let value = serde_json::to_value(&msg).expect("serialize");
            assert_eq!(value["type"], tag, "{msg:?}");
        }
    }

    #[test]
    fn new_client_messages_decode_as_known() {
        for json in [
            r#"{"type":"watch_plan","on":true}"#,
            r#"{"type":"get_plan_backlog","team_key":"RT"}"#,
            r#"{"type":"get_plan_issue","identifier":"RT-1"}"#,
            r#"{"type":"set_repo_linear_team","repo_id":"repo-1"}"#,
        ] {
            let decoded = InboundClientMessage::from_json_str(json).expect("valid JSON");
            assert!(
                matches!(decoded, InboundClientMessage::Known(_)),
                "{json}: {decoded:?}"
            );
        }
    }

    #[test]
    fn a_board_from_a_newer_daemon_still_decodes() {
        let json = r#"{
            "fetched_at": "2026-11-18T09:30:00Z",
            "problem": "rate_limited",
            "repos": [{"repo_id": "repo-1", "team_key": "RT", "source": "guessed"}],
            "issues": [{
                "identifier": "RT-1",
                "title": "Future issue",
                "url": "https://linear.app/leftos/issue/RT-1",
                "team_key": "RT",
                "column": "review",
                "future_field": 7
            }],
            "future_board_field": true
        }"#;
        let board: PlanBoard = serde_json::from_str(json).expect("a newer board decodes");
        assert_eq!(board.problem, Some(PlanProblem::Unknown));
        assert_eq!(board.repos.len(), 1);
        assert_eq!(board.repos[0].source, PlanTeamSource::Unknown);
        assert_eq!(board.issues.len(), 1);
        assert_eq!(board.issues[0].column, PlanColumn::Unknown);
        assert_eq!(board.issues[0].identifier, "RT-1");
    }

    #[test]
    fn a_bare_issue_decodes() {
        let json = r#"{
            "identifier": "RT-1",
            "title": "Bare issue",
            "url": "https://linear.app/leftos/issue/RT-1",
            "team_key": "RT",
            "column": "todo"
        }"#;
        let issue: PlanIssue = serde_json::from_str(json).expect("a bare issue decodes");
        assert_eq!(issue.identifier, "RT-1");
        assert_eq!(issue.column, PlanColumn::Todo);
        assert_eq!(issue.state, None);
        assert_eq!(issue.priority, 0);
        assert_eq!(issue.priority_label, "");
        assert_eq!(issue.project_id, None);
        assert_eq!(issue.parent, None);
        assert_eq!(issue.labels, Vec::<String>::new());
        assert_eq!(issue.releases, Vec::<String>::new());
        assert_eq!(issue.assignee, None);
        assert_eq!(issue.updated_at, None);
        assert_eq!(issue.completed_at, None);
        assert_eq!(issue.waits_on, None);
        assert_eq!(issue.session_ids, Vec::<String>::new());
    }
}
