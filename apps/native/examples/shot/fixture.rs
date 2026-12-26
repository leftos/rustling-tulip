//! Builds the fixture for each view and parses the messages its daemon sends.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use protocol::{DaemonMessage, GridNode, PaneFollow, SessionSnapshot, SplitDirection};
use serde_json::{Value, json};

use crate::chat::waiting_rows;
use crate::consts::{
    BOX_SESSION, DECK_CLIENT, DECK_CLIENT_PATH, DECK_SERVER, DECK_SERVER_PATH, DIFF_PATH, DIFF_TAB,
    DIFF_WRAP_PATH, PETAL_TREE, SHOT_ABANDONED, SHOT_EXITED, SHOT_RUN, SHOT_RUN_PANE,
    SHOT_STOPPED_PANE, SHOT_SUBAGENT, SHOT_SUBAGENT_PANE, SHOT_TAILNET_HOST, TULIP, TULIP_PATH,
    WORKSPACE, YAAT, YAAT_PATH,
};
use crate::dashboard::{compact_rows, dashboard_facts, dashboard_rows, dashboard_tracks};
use crate::dispatch::subagent_rows;
use crate::repo_data::{branches, commits, repo_status, stashes};
use crate::rows::{accent_rows, grid_tab, issue_row, session_rows, stopped_rows, yaat_grid};
use crate::view::View;

/// The stored spawn config the Plan form shots' `tulip` repo carries: an
/// interactive session of the first agent the daemon lists, its model set away
/// from the default, with no bypass.
fn shot_last_spawn_config() -> Result<Value> {
    let agent = agent_registry::descriptors()
        .into_iter()
        .next()
        .context("the shot daemon lists no agent")?;
    Ok(json!({
        "target": {
            "kind": "single",
            "repo_id": TULIP,
            "branch_name": "feat/previous-change",
            "base_branch": null,
            "use_worktree": true,
        },
        "mode": "interactive",
        "dangerously_skip_permissions": false,
        "agent": { "agent": agent.id.0, "options": { "model": "sonnet" } },
        "extra_env": [],
        "extra_args": [],
    }))
}

/// What the fake daemon holds at connect.
pub(super) struct Fixture {
    pub(super) repos: DaemonMessage,
    pub(super) workspaces: DaemonMessage,
    pub(super) sessions: Vec<SessionSnapshot>,
    pub(super) tabs: DaemonMessage,
    pub(super) keep_awake: DaemonMessage,
    pub(super) attention: DaemonMessage,
}

impl Fixture {
    /// Two repos, a workspace of two more (a workspace member's own
    /// sessions would file under Detached), seven sessions, and two tabs
    /// (the first a split); the diff views add a diff tab third. Every
    /// fixed message is parsed here, so a change to the wire shape fails
    /// before the window opens rather than mid-shot.
    pub(super) fn build(view: View, now: DateTime<Utc>) -> Result<Self> {
        let mut repos = json!({
            "type": "repos",
            "repos": [
                { "id": TULIP, "name": TULIP, "path": TULIP_PATH, "default_branch": "main" },
                { "id": YAAT, "name": YAAT, "path": YAAT_PATH, "default_branch": "main" },
                { "id": DECK_SERVER, "name": DECK_SERVER, "path": DECK_SERVER_PATH, "default_branch": "main" },
                { "id": DECK_CLIENT, "name": DECK_CLIENT, "path": DECK_CLIENT_PATH, "default_branch": "main" },
            ],
        });
        if matches!(view, View::PlanDetailStart | View::PlanDetailAnswer) {
            repos["repos"][0]["last_spawn_config"] = shot_last_spawn_config()?;
        }
        if view.shows_plan() {
            for (at, colour) in ["#88c0d0", "#d0a0e0", "#ebcb8b"].into_iter().enumerate() {
                repos["repos"][at]["appearance"] = json!({ "accent_color": colour });
            }
        }
        let repos = parse_message(repos).context("the fixture's repos")?;
        let workspaces = parse_message(json!({
            "type": "workspaces",
            "workspaces": [
                { "id": WORKSPACE, "name": WORKSPACE, "member_repo_ids": [DECK_SERVER, DECK_CLIENT] },
            ],
        }))
        .context("the fixture's workspaces")?;
        let mut rows = session_rows();
        if matches!(view, View::PanesAccent | View::PanesAccentChosen) {
            rows.extend(accent_rows());
        }
        if matches!(
            view,
            View::Dashboard
                | View::DashboardCompact
                | View::DashboardRepo
                | View::DashboardRepoNarrow
        ) {
            dashboard_rows(&mut rows);
        }
        if view == View::DashboardCompact {
            compact_rows(&mut rows);
        }
        if view == View::ChatWaiting {
            waiting_rows(&mut rows);
        }
        if matches!(view, View::Subagents | View::MainTabs) {
            subagent_rows(&mut rows, now);
        }
        rows.extend(stopped_rows(view));
        if matches!(view, View::Main | View::MainTabs) {
            rows.push(issue_row());
        }
        let sessions = rows
            .into_iter()
            .map(|row| row.snapshot(now))
            .collect::<Result<Vec<_>>>()?;
        let mut tabs = vec![grid_tab("t-tulip", "tulip", &tulip_grid(view))];
        // The accent shots' four panes take p1 to p4, so their one tab is
        // the only one, and a second tab's panes cannot clash with them.
        if !matches!(view, View::PanesAccent | View::PanesAccentChosen) {
            tabs.push(grid_tab("t-yaat", "yaat", &yaat_grid()));
        }
        if matches!(view, View::Diff | View::DiffWrap) {
            tabs.push(diff_tab(if view == View::DiffWrap {
                DIFF_WRAP_PATH
            } else {
                DIFF_PATH
            }));
        }
        // The empty-main and first-connect shots open no tab: the first draws
        // the main area's empty state, and the second the chooser over it.
        if matches!(view, View::EmptyMain | View::FirstConnect) {
            tabs.clear();
        }
        check_reply_shapes(now)?;
        if matches!(
            view,
            View::Dashboard
                | View::DashboardCompact
                | View::DashboardRepo
                | View::DashboardRepoNarrow
        ) {
            dashboard_facts(now)?;
            dashboard_tracks(now, view)?;
        }
        Ok(Self {
            repos,
            workspaces,
            sessions,
            tabs: parse_message(json!({ "type": "tabs", "tabs": tabs }))
                .context("the fixture's tabs")?,
            keep_awake: parse_message(json!({
                "type": "keep_awake_status", "enabled": true, "mode": "when_busy", "active": true,
            }))
            .context("the fixture's keep-awake status")?,
            attention: parse_message(json!({
                "type": "attention", "session_id": "s-recover", "reason": "awaiting_input",
            }))
            .context("the fixture's attention notice")?,
        })
    }
}

/// Parses `value` into the daemon message it names.
pub(super) fn parse_message(value: Value) -> Result<DaemonMessage> {
    serde_json::from_value(value).context("a fake daemon message")
}

/// Builds and parses one sample of every reply the daemon builds per
/// request, so a shape change fails when the fixture is built rather than
/// mid-shot.
fn check_reply_shapes(now: DateTime<Utc>) -> Result<()> {
    for sample in [
        repo_status(TULIP, None),
        stashes(now, TULIP, None),
        commits(now, TULIP, 0, None),
        branches(TULIP),
    ] {
        parse_message(sample)?;
    }
    Ok(())
}

/// A diff tab over the Petal session's edits to `path`.
fn diff_tab(path: &str) -> Value {
    json!({
        "id": DIFF_TAB,
        "name": path,
        "content": {
            "kind": "diff", "repo_id": TULIP, "path": path,
            "against": null, "worktree_path": PETAL_TREE,
        },
        "created_at": "2026-01-01T00:00:00Z",
    })
}

pub(super) fn pane(id: &str, session: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: Some(session.to_owned()),
        host: None,
        follow: None,
    }
}

/// The Petal session above its shell; the `multi-host` shot shows "box"'s
/// session in the shell's place, the `exited` and `abandoned` shots their
/// stopped session's, and the `main-narrow` shot sets the Petal session,
/// its shell and an empty pane side by side, each too narrow for its
/// header's buttons.
fn tulip_grid(view: View) -> GridNode {
    if matches!(view, View::PanesAccent | View::PanesAccentChosen) {
        return GridNode::Split {
            direction: SplitDirection::Vertical,
            ratio: 0.5,
            first: Box::new(GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(pane("p1", "s-shell")),
                second: Box::new(pane("p2", "s-rose")),
            }),
            second: Box::new(GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(pane("p3", "s-periwinkle")),
                second: Box::new(pane("p4", "s-lilac")),
            }),
        };
    }
    if matches!(view, View::Dispatch | View::DispatchLog) {
        return GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(pane("p1", "s-petal")),
            second: Box::new(GridNode::Pane {
                pane_id: SHOT_RUN_PANE.to_owned(),
                session_id: None,
                host: None,
                follow: Some(PaneFollow::DispatchRun {
                    run_id: SHOT_RUN.to_owned(),
                }),
            }),
        };
    }
    if view == View::Subagents {
        return GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.5,
            first: Box::new(pane("p1", "s-petal")),
            second: Box::new(GridNode::Pane {
                pane_id: SHOT_SUBAGENT_PANE.to_owned(),
                session_id: None,
                host: None,
                follow: Some(PaneFollow::Subagent {
                    session_id: "s-petal".into(),
                    agent_id: SHOT_SUBAGENT.into(),
                }),
            }),
        };
    }
    if view == View::MainNarrow {
        return GridNode::Split {
            direction: SplitDirection::Horizontal,
            ratio: 0.34,
            first: Box::new(pane("p1", "s-petal")),
            second: Box::new(GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(pane("p2", "s-shell")),
                second: Box::new(GridNode::Pane {
                    pane_id: "p5".to_owned(),
                    session_id: None,
                    host: None,
                    follow: None,
                }),
            }),
        };
    }
    let second = match view {
        View::Exited => pane(SHOT_STOPPED_PANE, SHOT_EXITED),
        View::Abandoned => pane(SHOT_STOPPED_PANE, SHOT_ABANDONED),
        _ if view.on_hosts() => GridNode::Pane {
            pane_id: "p2".to_owned(),
            session_id: Some(BOX_SESSION.to_owned()),
            host: Some(SHOT_TAILNET_HOST.to_owned()),
            follow: None,
        },
        _ => pane("p2", "s-shell"),
    };
    GridNode::Split {
        direction: SplitDirection::Vertical,
        ratio: 0.58,
        first: Box::new(pane("p1", "s-petal")),
        second: Box::new(second),
    }
}
