//! The dispatch and subagent shots: their fake runs and transcripts.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use protocol::{ChatEntry, DaemonMessage, ToolKind};
use rustling_tulip_native::RootView;
use rustling_tulip_native::TranscriptView;
use serde_json::{Value, json};

use crate::chat::chat_tool;
use crate::consts::{
    SHOT_PETAL_CONVERSATION, SHOT_RUN, SHOT_RUN_PANE, SHOT_SUBAGENT, SHOT_SUBAGENT_PANE, TULIP_PATH,
};
use crate::fixture::parse_message;
use crate::rows::Row;

/// The `dispatch` shot's runs, both in worktrees of the tulip repo: the
/// followed one `s-petal` dispatched, working, metered, with a tier and a
/// dozen recent actions, which nests under it, and one no session
/// dispatched, which sits after the repo's sessions.
pub(super) fn shot_dispatch_runs() -> Result<DaemonMessage> {
    parse_message(json!({
        "type": "dispatch_runs",
        "runs": [{
            "run_id": SHOT_RUN,
            "session_id": SHOT_PETAL_CONVERSATION,
            "title": "RT-139 Wire dispatch runs into the sidebar",
            "backend": "backend-flash",
            "tier": 2,
            "worktree": format!("{TULIP_PATH}.wt\\df9"),
            "main_checkout": TULIP_PATH,
            "run_dir": r"C:\runs\r-shot",
            "started_at": "2026-01-01T00:00:00Z",
            "status": "working",
            "metrics": { "input_tokens": 842_000, "output_tokens": 31_000, "cost_usd": 0.46 },
            "recent_actions": [
                "Read apps/native/src/sidebar.rs",
                "Read apps/native/src/drag.rs",
                "Grep \"DragPayload::\"",
                "Edit apps/native/src/drag.rs",
                "Edit apps/native/src/grid_view.rs",
                "Edit apps/native/src/tab_bar.rs",
                "Bash cargo fmt --all --check",
                "Bash cargo clippy -p rustling-tulip-native",
                "Edit apps/native/tests/ui/ui_sidebar_drag.rs",
                "Bash cargo nextest run -E 'test(/^drag::tests::/)'",
                "Bash cargo nextest run --test ui -E 'test(/^ui_sidebar_drag::/)'",
                "Bash prek run --files apps/native/src/drag.rs",
            ],
        }, {
            "run_id": "r-shot-solo",
            "title": "Trim the dispatch log",
            "backend": "backend-flash",
            "worktree": format!("{TULIP_PATH}.wt\\df12"),
            "main_checkout": TULIP_PATH,
            "run_dir": r"C:\runs\r-shot-solo",
            "started_at": "2026-01-01T00:05:00Z",
            "status": "working",
        }],
    }))
    .context("the fixture's dispatch runs")
}

/// The followed run's transcript in the `dispatch` shots: an answer, a read,
/// an edit, then four commands in a row (a format check run from a worktree,
/// a test run whose eight output lines collapse to five and a count, a lint
/// that failed and a status), and a final answer with a list and inline code.
pub(super) fn shot_run_transcript() -> Vec<ChatEntry> {
    let tests = [
        "    Starting 184 tests across 1 binary",
        "        PASS [   0.412s] ui_sidebar::rows_grow_with_the_ui_text_size_and_clicks_still_hit_them",
        "        PASS [   0.412s] ui_sidebar::a_repo_row_with_a_summary_grows_by_two_offsets",
        "        PASS [   0.412s] ui_sidebar::sidebar_chips_grow_with_the_ui_text_size",
        "        PASS [   0.412s] ui_sidebar::the_view_switcher_fits_at_text_size_plus_four",
        "        PASS [   0.412s] ui_sidebar::containers_render_workspace_repo_shell_dir_detached_in_order",
        "        PASS [   0.412s] ui_sidebar::excluded_leaf_shows_the_marker_and_no_badge",
        "     Summary [  21.3s] 184 tests run: 184 passed",
    ]
    .join("\n");
    vec![
        ChatEntry::Answer {
            id: "t1".to_owned(),
            text: "I'll wire the runs into the sidebar, starting with the drag payload.".to_owned(),
            live: false,
        },
        chat_tool(
            "t2",
            "Read",
            ToolKind::Read,
            "apps/native/src/drag.rs",
            Some("pub enum DragPayload {\n    Session(SessionDrag),\n    Run(RunDrag),\n}"),
        ),
        chat_tool(
            "t3",
            "Edit",
            ToolKind::Other,
            "apps/native/src/sidebar.rs",
            Some("Updated sidebar.rs with 14 additions and 3 removals"),
        ),
        chat_tool(
            "t4",
            "Bash",
            ToolKind::Run,
            "cd X:/dev/tulip.wt/rt-139/tulip && cargo fmt --all --check",
            Some(""),
        ),
        chat_tool(
            "t5",
            "Bash",
            ToolKind::Run,
            "cargo nextest run -p rustling-tulip-native --test ui ui_sidebar",
            Some(&tests),
        ),
        chat_failed_tool(
            "t6",
            "Bash",
            "cargo clippy -p rustling-tulip-native -- -D warnings",
            "error: this expression creates a reference which is immediately dereferenced\n  --> apps/native/src/sidebar.rs:412:31",
        ),
        chat_tool(
            "t7",
            "Bash",
            ToolKind::Run,
            "git status --short",
            Some(" M apps/native/src/drag.rs\n M apps/native/src/sidebar.rs"),
        ),
        ChatEntry::Answer {
            id: "t8".to_owned(),
            text: "Runs now show under their repo:\n\n- `DragPayload::Run` carries the run id\n- `sidebar.rs` nests each run under its repo\n\nClippy still flags one `needless_borrow`, which I'll fix next.".to_owned(),
            live: false,
        },
    ]
}

/// [`chat_tool`] run as a command whose `result` is an error.
fn chat_failed_tool(id: &str, name: &str, summary: &str, result: &str) -> ChatEntry {
    let mut entry = chat_tool(id, name, ToolKind::Run, summary, Some(result));
    if let ChatEntry::Tool {
        result: Some(outcome),
        ..
    } = &mut entry
    {
        outcome.is_error = true;
    }
    entry
}

/// Gives `s-petal` the `subagents` shot's subagents, in tree order with the
/// first layer oldest first: a reviewer that was killed, then the followed
/// one running with a finished child under it.
pub(super) fn subagent_rows(rows: &mut [Row], now: DateTime<Utc>) {
    let ago = |minutes| now - chrono::Duration::minutes(minutes);
    let subagents = json!([
        {
            "agent_id": "a3d00d02", "depth": 1, "agent_type": "code-reviewer",
            "description": "Review the diff", "model": "Sonnet 5.5", "state": "failed",
            "end_status": "killed", "started_at": ago(9), "finished_at": ago(8),
        },
        {
            "agent_id": SHOT_SUBAGENT, "depth": 1, "agent_type": "Explore",
            "description": "RT-139 Map the sidebar nesting", "model": "Opus 5.5", "effort": "high",
            "state": "running", "started_at": ago(3),
        },
        {
            "agent_id": "a2beef01", "parent_agent_id": SHOT_SUBAGENT, "depth": 2,
            "agent_type": "general-purpose", "description": "Read drag.rs", "model": "Opus 5.5",
            "state": "finished", "started_at": ago(2), "finished_at": ago(1),
        },
    ]);
    if let Some(Value::Object(extra)) = rows
        .iter_mut()
        .find(|row| row.id == "s-petal")
        .map(|row| &mut row.extra)
    {
        extra.insert("subagents".to_owned(), subagents);
    }
}

/// The followed subagent's transcript in the `subagents` shot: an answer, a
/// read, a search, then three commands in a row (a search run from a
/// worktree, a test run, and a doc test that failed), and a final answer
/// with a list and inline code.
pub(super) fn shot_subagent_transcript() -> Vec<ChatEntry> {
    vec![
        ChatEntry::Answer {
            id: "t1".to_owned(),
            text: "I'll map how the sidebar nests rows, starting with sidebar.rs.".to_owned(),
            live: false,
        },
        chat_tool(
            "t2",
            "Read",
            ToolKind::Read,
            "apps/native/src/sidebar.rs",
            Some("pub struct Leaf {\n    pub depth: u8,\n    pub host_session: Option<String>,"),
        ),
        chat_tool(
            "t3",
            "Grep",
            ToolKind::Search,
            "nest_after",
            Some("apps/native/src/sidebar.rs\napps/native/src/subagents.rs"),
        ),
        chat_tool(
            "t4",
            "Bash",
            ToolKind::Run,
            "cd X:/dev/tulip.wt/rt-139/tulip && rg -n \"fn nest_after\" apps/native/src",
            Some("apps/native/src/sidebar.rs:2210:fn nest_after(leaves: &mut Vec<Leaf>, parent: &str) {"),
        ),
        chat_tool(
            "t5",
            "Bash",
            ToolKind::Run,
            "cargo nextest run -p rustling-tulip-native --lib sidebar::",
            Some("     Summary [   3.1s] 212 tests run: 212 passed"),
        ),
        chat_failed_tool(
            "t6",
            "Bash",
            "cargo test --doc -p rustling-tulip-native sidebar",
            "error[E0425]: cannot find value `leaves` in this scope\n --> apps/native/src/sidebar.rs:2204:5",
        ),
        ChatEntry::Answer {
            id: "t7".to_owned(),
            text: "The sidebar nests rows in two passes:\n\n- `nest_after` puts each subagent under its parent\n- `Leaf::depth` sets its indent\n\nThe failing doc test predates this work.".to_owned(),
            live: false,
        },
    ]
}

/// Whether the `dispatch` shots are drawn: the pane following the run
/// shows its header and transcript as `view`, and the sidebar lists the run.
pub(super) fn dispatch_reached(root: &RootView, view: TranscriptView) -> bool {
    root.dispatch_view_header(SHOT_RUN_PANE).is_some()
        && root.pane_transcript_view(SHOT_RUN_PANE) == view
        && root
            .dispatch_view_lines(SHOT_RUN_PANE)
            .iter()
            .any(|line| line.starts_with("I'll "))
        && root
            .sidebar_containers()
            .iter()
            .flat_map(|container| &container.leaves)
            .any(|leaf| leaf.id == SHOT_RUN)
}

/// Whether the `subagents` shot is drawn: the pane following the running
/// subagent shows its header and a tool call, and the sidebar lists both the
/// subagent and the dispatch run nested under `s-petal`.
pub(super) fn subagents_reached(root: &RootView) -> bool {
    let leaves: Vec<String> = root
        .sidebar_containers()
        .iter()
        .flat_map(|container| &container.leaves)
        .map(|leaf| leaf.id.clone())
        .collect();
    root.subagent_view_header(SHOT_SUBAGENT_PANE).is_some()
        && root
            .subagent_view_lines(SHOT_SUBAGENT_PANE)
            .iter()
            .any(|line| line.starts_with("I'll "))
        && leaves.iter().any(|id| id == SHOT_SUBAGENT)
        && leaves.iter().any(|id| id == SHOT_RUN)
}
