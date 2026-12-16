//! The session and issue rows the shot's fixtures show in lists and grids.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use protocol::{DaemonMessage, GridNode, SessionSnapshot, SplitDirection};
use serde_json::{Value, json};

use crate::consts::{
    DECK_CLIENT, DECK_CLIENT_PATH, DECK_SERVER, DECK_SERVER_PATH, PETAL_BRANCH, PETAL_TREE,
    SHOT_ABANDONED, SHOT_EXITED, SHOT_ISSUE, SHOT_PETAL_CONVERSATION, TULIP, TULIP_PATH, WORKSPACE,
    YAAT, YAAT_PATH,
};
use crate::fixture::pane;
use crate::view::View;

const RECOVER_TREE: &str = r"D:\worktrees\wt.feat-recover-keys\rustling-tulip";

/// The METAR session beside the asking flight plan session.
pub(super) fn yaat_grid() -> GridNode {
    GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p3", "s-metar")),
        second: Box::new(pane("p4", "s-ask")),
    }
}

pub(super) fn grid_tab(id: &str, name: &str, grid: &GridNode) -> Value {
    json!({
        "id": id,
        "name": name,
        "content": { "kind": "grid", "grid": grid },
        "created_at": "2026-01-01T00:00:00Z",
    })
}

pub(super) fn member(repo: &str, branch: &str, tree: &str) -> Value {
    json!({ "repo_id": repo, "repo_name": repo, "branch": branch, "worktree_path": tree })
}

/// One session of the fixture: its status changed `minutes` ago, and
/// `extra` holds the snapshot fields past the common ones.
pub(super) struct Row {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    pub(super) status: &'static str,
    pub(super) members: Value,
    pub(super) minutes: i64,
    pub(super) extra: Value,
}

impl Row {
    pub(super) fn snapshot(self, now: DateTime<Utc>) -> Result<SessionSnapshot> {
        let since = now - chrono::Duration::minutes(self.minutes);
        let mut value = json!({
            "id": self.id,
            "label": self.label,
            "kind": "single",
            "members": self.members,
            "status": self.status,
            "status_since": since,
            "mode": "interactive",
            "started_at": since - chrono::Duration::minutes(40),
            "exit_code": null,
            "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": since },
            "recent_actions": [],
            "agent": "claude",
        });
        if let (Some(fields), Value::Object(extra)) = (value.as_object_mut(), self.extra) {
            fields.extend(extra);
        }
        serde_json::from_value(value).with_context(|| format!("the session fixture {}", self.id))
    }
}

pub(super) fn session_rows() -> Vec<Row> {
    vec![
        Row {
            id: "s-petal",
            label: "Petal footer polish",
            status: "working",
            members: json!([member(TULIP, PETAL_BRANCH, PETAL_TREE)]),
            minutes: 2,
            extra: json!({
                "has_per_session_worktree": true,
                "worktree_paths": [PETAL_TREE],
                "terminal_title": "Petal footer polish",
                "conversation_id": SHOT_PETAL_CONVERSATION,
                "appearance": { "accent_color": "#a3be8c", "terminal_frame_color": "#a3be8c" },
            }),
        },
        Row {
            id: "s-shell",
            label: "pwsh",
            status: "idle",
            members: json!([member(TULIP, "main", TULIP_PATH)]),
            minutes: 4,
            extra: json!({ "mode": "plain_shell", "current_cwd": TULIP_PATH, "program_name": "pwsh" }),
        },
        Row {
            id: "s-recover",
            label: "Recover dialog keys",
            status: "awaiting_input",
            members: json!([member(TULIP, "feat/recover-keys", RECOVER_TREE)]),
            minutes: 6,
            extra: json!({ "has_per_session_worktree": true, "worktree_paths": [RECOVER_TREE] }),
        },
        Row {
            id: "s-review",
            label: "Review diff model",
            status: "idle",
            members: json!([member(TULIP, "main", TULIP_PATH)]),
            minutes: 1,
            extra: json!({}),
        },
        Row {
            id: "s-strip",
            label: "Flight strip layout",
            status: "spawning",
            members: json!([member(YAAT, "feat/strip-layout", YAAT_PATH)]),
            minutes: 0,
            extra: json!({}),
        },
        Row {
            id: "s-metar",
            label: "METAR parser fix",
            status: "idle",
            members: json!([member(YAAT, "main", YAAT_PATH)]),
            minutes: 25,
            extra: json!({ "background": true }),
        },
        Row {
            id: "s-ask",
            label: "Flight plan parser",
            status: "awaiting_input",
            members: json!([member(YAAT, "main", YAAT_PATH)]),
            minutes: 3,
            extra: json!({}),
        },
        Row {
            id: "s-proto",
            label: "Protocol v24 bump",
            status: "idle",
            members: json!([
                member(DECK_SERVER, "feat/proto-v24", DECK_SERVER_PATH),
                member(DECK_CLIENT, "feat/proto-v24", DECK_CLIENT_PATH),
            ]),
            minutes: 48,
            extra: json!({ "kind": "workspace", "workspace_id": WORKSPACE }),
        },
    ]
}

/// The `main` shot's session whose label names a Linear issue of This PC's
/// team, which the sidebar draws as a state chip.
pub(super) fn issue_row() -> Row {
    Row {
        id: "s-issue",
        label: "RT-139 hover card",
        status: "idle",
        members: json!([member(TULIP, "main", TULIP_PATH)]),
        minutes: 12,
        extra: json!({}),
    }
}

/// Whether `view` draws a title naming [`SHOT_ISSUE`], so This PC sends
/// [`shot_linear`]: a session, a subagent or a dispatch run's title.
pub(super) fn shows_linear(view: View) -> bool {
    matches!(
        view,
        View::Main
            | View::MainTabs
            | View::Dashboard
            | View::DashboardCompact
            | View::DashboardRepo
            | View::DashboardRepoNarrow
            | View::Subagents
            | View::Dispatch
            | View::DispatchLog
    )
}

/// This PC's Linear context, with a key and the team `RT`, and its copy of
/// [`SHOT_ISSUE`], In Progress, which colour the chip's dot.
pub(super) fn shot_linear(now: DateTime<Utc>) -> [DaemonMessage; 2] {
    let issue = protocol::LinearIssue {
        identifier: SHOT_ISSUE.to_owned(),
        title: "Hover card over terminal identifiers".to_owned(),
        url: format!("https://linear.app/acme/issue/{SHOT_ISSUE}"),
        state: Some(protocol::LinearState {
            name: "In Progress".to_owned(),
            kind: protocol::LinearStateKind::Started,
            color: "#f2c94c".to_owned(),
        }),
        priority: 2,
        priority_label: "High".to_owned(),
        project: Some("Linear links".to_owned()),
        releases: vec!["vNext".to_owned()],
        assignee: None,
        updated_at: Some(now),
        completed_at: None,
        fetched_at: now,
        stale: false,
    };
    [
        DaemonMessage::LinearContext {
            team_keys: vec!["RT".to_owned()],
            workspace: Some("acme".to_owned()),
            key_configured: true,
        },
        DaemonMessage::LinearIssues {
            issues: vec![issue],
        },
    ]
}

/// The session the `exited` and `abandoned` shots put in the tulip tab's
/// bottom pane in place of its shell: stopped with its child's exit code,
/// or left behind by a daemon restart with the prompt it was running.
pub(super) fn stopped_rows(view: View) -> Vec<Row> {
    let row = |id: &'static str, label: &'static str, minutes: i64, extra: Value| Row {
        id,
        label,
        status: "stopped",
        members: json!([member(TULIP, "main", TULIP_PATH)]),
        minutes,
        extra,
    };
    match view {
        View::Exited => vec![row(
            SHOT_EXITED,
            "Footer pill spacing",
            9,
            json!({ "exit_code": 3 }),
        )],
        View::Abandoned => vec![row(
            SHOT_ABANDONED,
            "Flaky update test",
            7,
            json!({ "is_abandoned": true, "last_prompt": "fix the flaky update test" }),
        )],
        _ => Vec::new(),
    }
}

/// The three chosen accents the `panes-accent` and `panes-accent-chosen`
/// shots draw beside the Theme shell, each with the frame band the accent
/// picker stores with it.
pub(super) fn accent_rows() -> Vec<Row> {
    let shell = |id: &'static str, label: &'static str, accent: &str| Row {
        id,
        label,
        status: "idle",
        members: json!([member(TULIP, "main", TULIP_PATH)]),
        minutes: 4,
        extra: json!({
            "mode": "plain_shell",
            "current_cwd": TULIP_PATH,
            "program_name": "pwsh",
            "user_label": label,
            "appearance": { "accent_color": accent, "terminal_frame_color": accent },
        }),
    };
    vec![
        shell("s-rose", "Rose", "#e7849b"),
        shell("s-periwinkle", "Periwinkle", "#8fb3f0"),
        shell("s-lilac", "Lilac", "#c9b8ff"),
    ]
}
