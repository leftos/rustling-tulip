//! The repo, session and shell fixture data the Dashboard and viewer shots use.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Utc};
use protocol::{ClientMessage, DaemonMessage};
use serde_json::{Value, json};

use crate::consts::{DASHBOARD_TAB, DIFF_WRAP_PATH, PETAL_BRANCH, VIEWER_TAB, YAAT_PATH};
use crate::fixture::parse_message;
use crate::texts::{FOOTER_OLD, footer_hints, footer_new};

/// The fake daemon's default-shell choices, as a Windows host with
/// PowerShell 7 and Git Bash but no WSL lists them.
pub(super) fn shot_shell_choices() -> DaemonMessage {
    let choice = |id: &str, label: &str, available: bool| protocol::ShellChoice {
        id: id.to_owned(),
        label: label.to_owned(),
        available,
        path: None,
        hosts_agents: true,
    };
    DaemonMessage::ShellChoices {
        choices: vec![
            choice("auto", "Automatic", true),
            choice("pwsh", "PowerShell 7", true),
            choice("powershell", "Windows PowerShell", true),
            choice("cmd", "Command Prompt", true),
            choice("git-bash", "Git Bash", true),
            choice("wsl", "WSL", false),
            choice("custom", "Custom", true),
        ],
    }
}

/// The stashes a repo reports, as of `now`.
pub(super) fn stashes(now: DateTime<Utc>, repo_id: &str, worktree_path: Option<&str>) -> Value {
    let at = |hours: i64| (now - chrono::Duration::hours(hours)).to_rfc3339();
    json!({
        "type": "stashes",
        "repo_id": repo_id,
        "worktree_path": worktree_path,
        "stashes": [
            { "id": "stash@{0}", "subject": "On feat/petal-footer: try a darker pill border", "created_at": at(3) },
            { "id": "stash@{1}", "subject": "WIP on main: 73ee3ee feat: recover dialog keeps the chosen conversation", "created_at": at(50) },
        ],
    })
}

/// The commits a repo reports, as of `now`: one page, then nothing.
pub(super) fn commits(
    now: DateTime<Utc>,
    repo_id: &str,
    offset: u32,
    worktree_path: Option<&str>,
) -> Value {
    let subjects = [
        (
            "3de017a",
            "docs: plan agent CLI self-update and client screenshots for agents",
        ),
        (
            "87a6270",
            "docs: record Petal build-time rulings for PT.5-PT.9",
        ),
        (
            "3ee329a",
            "docs: plan built-in claude-swap accounts and CLI self-update",
        ),
        (
            "e35c200",
            "docs: land marked features through a feature branch PR",
        ),
        (
            "73ee3ee",
            "feat: recover dialog keeps the chosen conversation",
        ),
    ];
    let commits: Vec<Value> = if offset == 0 {
        (1_i64..)
            .zip(subjects)
            .map(|(hours, (short, subject))| {
                json!({
                    "sha": format!("{short}{}", "0".repeat(33)),
                    "short_sha": short,
                    "author_name": "Leftos Aslanoglou",
                    "author_email": "dev@example.com",
                    "authored_at": (now - chrono::Duration::hours(hours * 5)).to_rfc3339(),
                    "subject": subject,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "type": "commits",
        "repo_id": repo_id,
        "commits": commits,
        "offset": offset,
        "worktree_path": worktree_path,
    })
}

fn change(path: &str, status: &str) -> Value {
    json!({ "path": path, "status": status, "from_path": null })
}

/// Two staged and three unstaged files, for any repo and tree.
pub(super) fn repo_status(repo_id: &str, worktree_path: Option<&str>) -> Value {
    json!({
        "type": "repo_status",
        "repo_id": repo_id,
        "worktree_path": worktree_path,
        "index_changes": [
            change("apps/native/src/footer.rs", "M"),
            change("apps/native/assets/icons/petal.svg", "A"),
        ],
        "worktree_changes": [
            change("apps/native/src/palette.rs", "M"),
            change("apps/native/src/sidebar_view.rs", "M"),
            change("docs/native-client.md", "M"),
        ],
    })
}

pub(super) fn branches(repo_id: &str) -> Value {
    json!({
        "type": "branches",
        "repo_id": repo_id,
        "branches": ["main", PETAL_BRANCH, "feat/recover-keys", "feat/proto-v24"],
        "current": "main",
        "remote_branches": ["origin/main", "origin/feat/petal-footer"],
    })
}

/// The snapshot a `GetFileSnapshot` asks for: the footer before and after
/// the Petal session's edits, with two long lines for [`DIFF_WRAP_PATH`],
/// whatever other path it names.
pub(super) fn file_snapshot(msg: &ClientMessage) -> Result<DaemonMessage> {
    let ClientMessage::GetFileSnapshot {
        id,
        repo_id,
        path,
        against,
        worktree_path,
    } = msg
    else {
        bail!("not a file snapshot request");
    };
    let (old, new) = if path == DIFF_WRAP_PATH {
        footer_hints()?
    } else {
        (FOOTER_OLD.to_owned(), footer_new()?)
    };
    Ok(DaemonMessage::FileSnapshot {
        id: id.clone(),
        repo_id: repo_id.clone(),
        path: path.clone(),
        against: against.clone(),
        old,
        new,
        language: "rust".to_owned(),
        unavailable: None,
        worktree_path: worktree_path.clone(),
    })
}

/// The daemon's answer to a viewer shot's `OpenViewerTab` `id` of `path`:
/// the new tab, then the open's reply naming it.
pub(super) fn viewer_opened(id: &str, path: &str) -> Result<Vec<DaemonMessage>> {
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .with_context(|| format!("the viewer path {path} has no file name"))?;
    let tab = serde_json::from_value(json!({
        "id": VIEWER_TAB,
        "name": name,
        "content": { "kind": "viewer", "path": path },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the viewer tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::ViewerTabOpened {
            id: id.to_owned(),
            tab_id: VIEWER_TAB.to_owned(),
        },
    ])
}

/// The daemon's answer to the `dashboard` shot's `OpenDashboardTab` `id`:
/// the new tab, then the open's reply naming it.
pub(super) fn dashboard_opened(id: &str) -> Result<Vec<DaemonMessage>> {
    let tab = serde_json::from_value(json!({
        "id": DASHBOARD_TAB,
        "name": "Dashboard",
        "content": { "kind": "dashboard" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the Dashboard tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::DashboardTabOpened {
            id: id.to_owned(),
            tab_id: DASHBOARD_TAB.to_owned(),
        },
    ])
}

/// The `dashboard` shot's drawer detail for `session_id`, answering
/// `request_id` as of `now`: two summary lines, the prompt, a commit, a
/// changed file and an open pull request, and the session's start and
/// worktree.
pub(super) fn shot_session_detail(
    session_id: &str,
    request_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<DaemonMessage> {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    parse_message(json!({
        "type": "session_detail",
        "session_id": session_id,
        "lines": [
            { "text": "Asked whether to merge the parser PR", "at": ago(3), "source": "model" },
            { "text": "Parsed the route and altitude blocks", "at": ago(12), "source": "model" },
        ],
        "prompt": "/nextup RT-139",
        "work": {
            "commits": [{
                "sha": "4f9c2e1a7b3d", "short_sha": "4f9c2e1",
                "subject": "feat: parse the flight plan's route block", "at": ago(14),
            }],
            "issues_done": [],
            "files": [{ "path": "src/FlightPlan/Parser.cs", "status": "M", "added": 42, "deleted": 7 }],
            "files_total": 1,
            "pull_request": { "number": 118, "state": "open", "checks": "passed" },
        },
        "started_at": ago(38),
        "worktrees": [YAAT_PATH],
        "request_id": request_id,
    }))
    .context("the drawer's detail")
}
