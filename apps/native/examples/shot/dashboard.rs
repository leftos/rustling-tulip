//! The Dashboard shots: rows, tracks, facts and their compact variants.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use protocol::DaemonMessage;
use serde_json::{Value, json};

use crate::consts::{
    DECK_CLIENT, DECK_CLIENT_PATH, DECK_SERVER, DECK_SERVER_PATH, PHONE_SHEET_SESSION, SHOT_ISSUE,
    TULIP, TULIP_PATH, YAAT, YAAT_PATH,
};
use crate::fixture::parse_message;
use crate::rows::{Row, member};
use crate::view::View;

/// The `dashboard` shot's sessions: the asking one holds a question, and
/// an exited run joins the unseen review in Done.
pub(super) fn dashboard_rows(rows: &mut Vec<Row>) {
    for row in rows.iter_mut().filter(|row| row.id == "s-recover") {
        row.extra["pending_input"] = json!({
            "kind": "question",
            "questions": [{
                "question": "Bind Ctrl+R to Recover, or keep it free for the terminal?",
                "header": "Keys",
                "options": ["Bind Ctrl+R to Recover", "Keep it free"],
                "multi_select": false,
            }],
        });
    }
    for row in rows.iter_mut().filter(|row| row.id == "s-ask") {
        // Its title names an issue of This PC's team, drawn as a chip.
        row.label = "RT-139 Flight plan parser";
        row.extra["pending_input"] = json!({
            "kind": "permission",
            "tool_name": "Bash",
            "summary": "gh pr merge 118 --squash --delete-branch",
        });
    }
    rows.push(Row {
        id: "s-costs",
        label: "Costs per repository",
        status: "stopped",
        members: json!([member(YAAT, "feat/costs-per-repo", YAAT_PATH)]),
        minutes: 25,
        extra: json!({ "exit_code": 0 }),
    });
}

/// The `dashboard-compact` shot's other agents, about twenty in all across
/// the repos and the workspace; `dashboard_facts` gives three of them chips.
pub(super) fn compact_rows(rows: &mut Vec<Row>) {
    let more = [
        (
            "s-c1",
            "Fold the Done group",
            "working",
            DECK_SERVER,
            DECK_SERVER_PATH,
        ),
        (
            "s-c2",
            "Measure the height probe",
            "idle",
            DECK_SERVER,
            DECK_SERVER_PATH,
        ),
        ("s-c3", "Port the replay parser", "working", YAAT, YAAT_PATH),
        (
            "s-c4",
            "Trim the arrival loader",
            "working",
            YAAT,
            YAAT_PATH,
        ),
        (
            "s-c5",
            "Rewrite the scenario docs",
            "working",
            DECK_CLIENT,
            DECK_CLIENT_PATH,
        ),
        (
            "s-c6",
            "Card text pass",
            "idle",
            DECK_CLIENT,
            DECK_CLIENT_PATH,
        ),
        ("s-c7", "Spike the hold pattern UI", "idle", YAAT, YAAT_PATH),
        ("s-c8", "Sort the strip bay", "idle", YAAT, YAAT_PATH),
        (
            "s-c9",
            "Add runway crossing checks",
            "idle",
            YAAT,
            YAAT_PATH,
        ),
        ("s-c10", "Daemon spawn verbs", "working", TULIP, TULIP_PATH),
    ];
    let mut minutes = 3;
    for (id, label, status, repo, path) in more {
        rows.push(Row {
            id,
            label,
            status,
            members: json!([member(repo, "feat/compact-fleet", path)]),
            minutes,
            extra: json!({}),
        });
        minutes += 4;
    }
}

/// The tracks the `dashboard` shot's watch is sent, as of `now`: a working
/// session in a gate after a restart gap, one that asks, and one idle; the
/// `dashboard-repo` shot's also holds the working session's dispatch run.
pub(super) fn dashboard_tracks(now: DateTime<Utc>, view: View) -> Result<DaemonMessage> {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    let stretch = |session: &str, activity: &str, from: i64, to: Option<i64>| {
        json!({
            "repo": "tulip", "key": format!("session-{session}"), "kind": "session",
            "label": session, "activity": activity, "from": ago(from), "to": to.map(ago),
        })
    };
    let mark = |session: &str, kind: &str, from: i64, to: Option<i64>| {
        json!({
            "repo": "tulip", "key": format!("session-{session}"), "kind": kind,
            "label": session, "from": ago(from), "to": to.map(ago),
        })
    };
    let mut message = parse_message(json!({
        "type": "activity_tracks",
        "now": now,
        "hours": 2,
        "segments": [
            mark("s-petal", "gap", 120, Some(85)),
            stretch("s-petal", "idle", 85, Some(70)),
            stretch("s-petal", "working", 70, Some(40)),
            stretch("s-petal", "asking", 40, Some(30)),
            stretch("s-petal", "working", 30, None),
            mark("s-petal", "hold", 52, Some(47)),
            mark("s-petal", "hold", 4, None),
            stretch("s-ask", "working", 100, Some(12)),
            stretch("s-ask", "asking", 12, None),
            stretch("s-recover", "idle", 120, None),
            stretch("s-metar", "idle", 120, Some(60)),
            stretch("s-metar", "working", 60, Some(15)),
            stretch("s-metar", "idle", 15, None),
        ],
    }))?;
    if matches!(view, View::DashboardRepo | View::DashboardRepoNarrow)
        && let DaemonMessage::ActivityTracks { segments, .. } = &mut message
    {
        segments.push(parse_segment(json!({
            "repo": "tulip", "key": "dispatch-d1", "kind": "dispatch", "label": "d1",
            "activity": "working", "from": ago(9), "to": null,
        }))?);
    }
    Ok(message)
}

/// One wire segment of an activity track.
fn parse_segment(value: serde_json::Value) -> Result<protocol::ActivitySegment> {
    serde_json::from_value(value).context("the shot's activity segment")
}

/// The facts the `dashboard` shot's watch is sent, as of `now`: the
/// working session runs a subagent with a finished child, a shell and a
/// dispatch run, and its context reads hot.
pub(super) fn dashboard_facts(now: DateTime<Utc>) -> Result<DaemonMessage> {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    let message = json!({
        "type": "dashboard_facts",
        "facts": [
            {
                "session_id": "s-petal",
                "now": { "kind": "running_tool", "text": "Running Bash · 1m: cargo nextest run -p native" },
                "agents": [
                    {
                        "key": "subagent:a1", "kind": "subagent", "name": "RT-139 Check the footer pill spacing",
                        "task": "Running Grep · footer.rs", "state": "running", "started_at": ago(4),
                        "model": "Opus 5.5", "effort": "high",
                        "children": [{
                            "key": "subagent:a2", "kind": "subagent", "name": "Read the palette",
                            "task": "finished · 3 tokens to reuse", "state": "finished", "started_at": ago(3),
                        }],
                    },
                    {
                        "key": "bg:b1", "kind": "shell", "name": "bg shell b1",
                        "task": "Running cargo watch -x check", "state": "running", "started_at": ago(12),
                    },
                    {
                        "key": "dispatch:d1", "kind": "dispatch", "name": "dispatch · RT-455 part B",
                        "task": "Writing the UI specs", "state": "running", "started_at": ago(9),
                        "stuck": { "kind": "tool_failures", "count": 3 },
                    },
                ],
                "context_percent": 86,
                "tokens_in": 3_100_000,
                "cost_usd": 2.46,
                "activity": [2, 4, 6, 3, 8, 12, 9, 5, 7, 10],
                "stuck": [{ "kind": "context_high" }],
                "last_activity_at": ago(0),
                "issue": "RT-455",
            },
            {
                "session_id": "s-recover",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 41,
                "tokens_in": 842_000,
                "cost_usd": 0.46,
                "activity": [3, 2, 1, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(6),
                "issue": "RT-444",
            },
            {
                "session_id": "s-ask",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 32,
                "tokens_in": 410_000,
                "cost_usd": 0.21,
                "activity": [2, 3, 1, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(3), "issue": SHOT_ISSUE,
            },
            {
                "session_id": "s-metar",
                "now": { "kind": "waiting_on_background", "text": "Waiting on a background task" },
                "agents": [{
                    "key": "bg:m1", "kind": "monitor", "name": "bg monitor m1",
                    "task": "Watching the METAR feed", "state": "running", "started_at": ago(25),
                }],
                "context_percent": 23,
                "tokens_in": 210_000,
                "cost_usd": 0.12,
                "activity": [0, 0, 1, 0, 0, 0, 0, 1, 0, 0],
                "last_activity_at": ago(25),
            },
            {
                "session_id": "s-review",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 64,
                "tokens_in": 1_400_000,
                "cost_usd": 1.08,
                "activity": [5, 6, 2, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(1),
            },
            {
                "session_id": "s-proto",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 18,
                "tokens_in": 96_000,
                "cost_usd": 0.004,
                "activity": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(48),
            },
            {
                "session_id": "s-costs",
                "now": { "kind": "unknown", "text": "" },
                "context_percent": 51,
                "tokens_in": 960_000,
                "cost_usd": 4.1,
                "activity": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                "last_activity_at": ago(25),
                "issue": "OPS-340",
            },
        ],
        "totals": {},
        "linear_synced_at": null,
    });
    parse_message(with_compact_facts(message, now)).context("the Dashboard facts")
}

/// The facts the phone shots' watch is sent besides the Dashboard's: the
/// page's session reads 91% of its context, hot.
pub(super) fn phone_session_facts() -> Result<DaemonMessage> {
    parse_message(json!({
        "type": "dashboard_facts",
        "facts": [{
            "session_id": PHONE_SHEET_SESSION,
            "now": { "kind": "unknown", "text": "" },
            "context_percent": 91,
        }],
        "totals": {},
        "linear_synced_at": null,
    }))
    .context("the phone session's facts")
}

/// `message` with `compact_facts` added to its facts.
fn with_compact_facts(mut message: Value, now: DateTime<Utc>) -> Value {
    if let Some(facts) = message["facts"].as_array_mut() {
        facts.extend(compact_facts(now));
    }
    message
}

/// The facts of the `dashboard-compact` shot's own agents: one runs five
/// nodes (a finished and a failed one among them), one three, and an idle
/// one keeps a dev server running.
fn compact_facts(now: DateTime<Utc>) -> [Value; 3] {
    let ago = |minutes: i64| now - chrono::Duration::minutes(minutes);
    [
        json!({
            "session_id": "s-c1",
            "now": { "kind": "running_tool", "text": "Running Bash · ssh mac-1" },
            "agents": [
                { "key": "subagent:c1", "kind": "subagent", "name": "Explore", "task": "reading the routes", "state": "running", "started_at": ago(6) },
                { "key": "subagent:c2", "kind": "subagent", "name": "code-review", "task": "3 findings", "state": "finished", "started_at": ago(5) },
                { "key": "bg:c3", "kind": "shell", "name": "gate: clippy", "task": "2 warnings", "state": "failed", "started_at": ago(4) },
                { "key": "gate:c4", "kind": "gate", "name": "gate: probe", "task": "40s", "state": "running", "started_at": ago(2) },
                { "key": "dispatch:c5", "kind": "dispatch", "name": "deepseek: gate-88", "task": "fix round 2", "state": "running", "started_at": ago(1) },
            ],
            "issue": "DLV-52",
        }),
        json!({
            "session_id": "s-c3",
            "now": { "kind": "running_tool", "text": "Running Bash · dotnet build" },
            "agents": [
                { "key": "subagent:c6", "kind": "subagent", "name": "implementer", "task": "porting the frame reader", "state": "running", "started_at": ago(8) },
                { "key": "subagent:c7", "kind": "subagent", "name": "Explore", "task": "read the old parser", "state": "finished", "started_at": ago(7) },
                { "key": "bg:c8", "kind": "shell", "name": "gate: dotnet build", "task": "1m", "state": "running", "started_at": ago(1) },
            ],
            "issue": "YAAT-590",
        }),
        json!({
            "session_id": "s-c7",
            "now": { "kind": "unknown", "text": "" },
            "agents": [
                { "key": "bg:c9", "kind": "shell", "name": "npm dev", "task": ":5174", "state": "running", "started_at": ago(39) },
            ],
        }),
    ]
}
