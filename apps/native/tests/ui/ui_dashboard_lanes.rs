//! Dashboard By repo specs: a lane per repo with a listed session and the
//! No live agent table for one without, `Show all lanes` adding it as a
//! faded lane, a lane's rows nesting the agent tree, its chart's bars and
//! caption, and a waiting row pointing at the Need you column above. The
//! lanes draw while the spec has switched the lanes probe on.

use crate::support;

use chrono::{DateTime, Duration, Utc};
use gpui::{TestAppContext, px, size};
use protocol::{ActivitySegment, SegmentActivity, SegmentKind, SessionSnapshot, TabEntry};
use rustling_tulip_native::{ANSWER_IN_NEED_YOU, Lane, Lanes, enable_lanes_probe};
use serde_json::json;
use support::{
    Fixture, Harness, TestDir, activity_tracks_message, facts, facts_message, pane, repo, session,
    tab,
};

fn dashboard_tab(id: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": "Dashboard",
        "content": { "kind": "dashboard" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("dashboard tab fixture")
}

/// Repos `r1` and `r2`, `sessions` in them, a terminal tab `t1` showing
/// the first in pane `p1`, and a Dashboard tab `d1`.
fn on_lanes(sessions: Vec<SessionSnapshot>) -> Fixture {
    let first = sessions.first().map(|session| session.id.clone());
    Fixture {
        repos: vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")],
        sessions,
        tabs: vec![
            tab("t1", &pane("p1", first.as_deref())),
            dashboard_tab("d1"),
        ],
        ..Fixture::default()
    }
}

/// Switches the lanes on, widens the window and opens the Dashboard tab.
fn open_lanes(h: &mut Harness<'_>) {
    enable_lanes_probe();
    h.cx.simulate_resize(size(px(1920.0), px(1200.0)));
    h.click_on("tab-d1");
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("d1".to_owned())
    );
}

fn lanes(h: &mut Harness<'_>) -> Lanes {
    h.root(|root, _| root.dashboard_lanes())
}

fn lane(h: &mut Harness<'_>, key: &str) -> Lane {
    lanes(h)
        .lanes
        .into_iter()
        .find(|lane| lane.key == key)
        .expect("the container has a lane")
}

/// Whether the element `selector` tags was ever painted.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= px(0.0)
}

fn minutes_ago(minutes: i64) -> DateTime<Utc> {
    Utc::now() - Duration::minutes(minutes)
}

fn working(id: &str) -> SessionSnapshot {
    session(id).in_repo("r1").status("working").build()
}

#[gpui::test]
fn a_repo_with_a_listed_session_gets_a_lane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &on_lanes(vec![working("w1")]));
    open_lanes(&mut h);

    let drawn_lanes = lanes(&mut h);
    let keys: Vec<&str> = drawn_lanes
        .lanes
        .iter()
        .map(|lane| lane.key.as_str())
        .collect();
    assert_eq!(keys, ["repo:r1"]);
    assert_eq!(drawn_lanes.heading(), "Lanes · 1 with a live agent");
    let r1 = &drawn_lanes.lanes[0];
    assert_eq!(r1.counts(), "1 live · 1 session");
    let rows: Vec<&str> = r1.rows.iter().map(|row| row.session_id.as_str()).collect();
    assert_eq!(rows, ["w1"]);
    assert_eq!(r1.caption, None, "no record yet, so no caption");
    for selector in [
        "dashboard-lanes-heading",
        "dashboard-lane=repo:r1",
        "dashboard-lane-swatch=repo:r1",
        "dashboard-lane-counts=repo:r1",
        "dashboard-lane-row-w1",
    ] {
        assert!(drawn(&mut h, selector), "{selector}");
    }
    assert!(
        !drawn(&mut h, "dashboard-columns"),
        "By status is not drawn"
    );
}

#[gpui::test]
fn a_repo_without_one_lands_in_the_no_live_agent_table(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &on_lanes(vec![working("w1")]));
    open_lanes(&mut h);

    let no_live: Vec<String> = lanes(&mut h)
        .no_live
        .into_iter()
        .map(|row| row.key)
        .collect();
    assert_eq!(no_live, ["repo:r2"]);
    assert!(drawn(&mut h, "dashboard-nolive"));
    assert!(drawn(&mut h, "dashboard-nolive-row=repo:r2"));
    assert!(
        !drawn(&mut h, "dashboard-lane=repo:r2"),
        "no lane without Show all lanes"
    );
    assert!(!drawn(&mut h, "dashboard-nolive-row=repo:r1"));
}

#[gpui::test]
fn show_all_lanes_adds_the_repo_as_a_faded_lane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &on_lanes(vec![working("w1")]));
    open_lanes(&mut h);

    h.click_on("dashboard-lanes-show-all");
    let r2 = lane(&mut h, "repo:r2");
    assert!(r2.faded);
    assert_eq!(r2.caption.as_deref(), Some("idle for 2h"));
    assert!(r2.rows.is_empty() && r2.bars.is_empty());
    assert!(!lane(&mut h, "repo:r1").faded);
    assert!(drawn(&mut h, "dashboard-lane-faded=repo:r2"));
    let faded = h.bounds("dashboard-lane=repo:r2");
    let table = h.bounds("dashboard-nolive");
    assert!(
        faded.bottom() <= table.top(),
        "the faded lane sits above the table"
    );
    assert!(
        drawn(&mut h, "dashboard-nolive-row=repo:r2"),
        "the table keeps it"
    );
    assert_eq!(lanes(&mut h).heading(), "Lanes · 1 with a live agent");

    h.click_on("dashboard-lanes-show-all");
    let keys: Vec<String> = lanes(&mut h)
        .lanes
        .into_iter()
        .map(|lane| lane.key)
        .collect();
    assert_eq!(keys, ["repo:r1"], "a second press hides it again");
}

/// A subagent with a finished child, then a finished shell.
fn agent_tree() -> serde_json::Value {
    json!([
        {
            "key": "subagent:1", "kind": "subagent", "name": "look at the parser", "state": "running",
            "started_at": minutes_ago(3), "model": "Opus 5.5", "effort": "high",
            "children": [
                { "key": "subagent:2", "kind": "subagent", "name": "read it", "state": "finished", "started_at": minutes_ago(2) },
            ],
        },
        { "key": "bg:1", "kind": "shell", "name": "bg shell 1", "state": "finished", "started_at": minutes_ago(1) },
    ])
}

#[gpui::test]
fn lane_rows_nest_the_agent_tree(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![working("w1"), session("i1").in_repo("r1").build()]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);
    h.send(facts_message(vec![
        facts("w1").agents(agent_tree()).build(),
        facts("i1").agents(agent_tree()).build(),
    ]));

    let r1 = lane(&mut h, "repo:r1");
    let w1 = r1
        .rows
        .iter()
        .find(|row| row.session_id == "w1")
        .expect("w1 has a row");
    let nested: Vec<&str> = w1.nested.iter().map(|row| row.key.as_str()).collect();
    assert_eq!(nested, ["subagent:1", "subagent:2", "bg:1"]);
    let row = h.bounds("dashboard-lane-row-w1");
    for key in nested {
        let selector = format!("dashboard-sub-w1-{key}");
        assert!(drawn(&mut h, &selector), "{key} under w1");
        assert!(
            h.bounds(&selector).top() >= row.bottom(),
            "{key} sits below its row"
        );
        assert!(
            !drawn(&mut h, &format!("dashboard-sub-i1-{key}")),
            "nothing under the idle row"
        );
    }
}

/// A wire segment of `key`'s track.
fn segment(
    key: &str,
    kind: SegmentKind,
    activity: SegmentActivity,
    from: i64,
    to: i64,
) -> ActivitySegment {
    ActivitySegment {
        repo: "r1".to_owned(),
        key: key.to_owned(),
        kind,
        label: key.to_owned(),
        activity: Some(activity),
        from: minutes_ago(from),
        to: Some(minutes_ago(to)),
    }
}

#[gpui::test]
fn a_lane_chart_draws_a_bar_per_session_and_dispatch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &on_lanes(vec![working("w1")]));
    open_lanes(&mut h);
    h.send(facts_message(vec![
        facts("w1")
            .agents(json!([
                {
                    "key": "dispatch:r1", "kind": "dispatch", "name": "RT-1 fix the parser",
                    "state": "running", "started_at": minutes_ago(30),
                },
            ]))
            .build(),
    ]));
    h.send(activity_tracks_message(
        Utc::now(),
        2,
        vec![
            segment(
                "session-w1",
                SegmentKind::Session,
                SegmentActivity::Working,
                40,
                20,
            ),
            segment(
                "dispatch-r1",
                SegmentKind::Dispatch,
                SegmentActivity::Working,
                30,
                10,
            ),
        ],
    ));

    let r1 = lane(&mut h, "repo:r1");
    let bars: Vec<(&str, bool)> = r1
        .bars
        .iter()
        .map(|bar| (bar.key.as_str(), bar.dispatch))
        .collect();
    assert_eq!(bars, [("session-w1", false), ("dispatch:r1", true)]);
    assert_eq!(
        r1.bars[0].label, r1.rows[0].label,
        "a session with no issue reads its label"
    );
    assert_eq!(r1.bars[1].label, "RT-1 fix the parser");
    assert!(
        r1.bars.iter().all(|bar| bar.track.is_some()),
        "both carry their runs"
    );
    assert_eq!(
        r1.caption.as_deref(),
        Some("busy 30m of 2h"),
        "the union of both working stretches"
    );
    for selector in [
        "dashboard-lane-bar=session-w1",
        "dashboard-lane-bar=dispatch:r1",
        "dashboard-lane-caption=repo:r1",
    ] {
        assert!(drawn(&mut h, selector), "{selector}");
    }
}

#[gpui::test]
fn a_waiting_lane_row_points_at_need_you(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![
        session("ask")
            .in_repo("r1")
            .status("awaiting_input")
            .build(),
        working("w1"),
    ]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);

    let r1 = lane(&mut h, "repo:r1");
    let now = |id: &str| {
        r1.rows
            .iter()
            .find(|row| row.session_id == id)
            .map(|row| row.now.clone())
            .expect("the session has a row")
    };
    assert_eq!(now("ask"), ANSWER_IN_NEED_YOU);
    assert_ne!(
        now("w1"),
        ANSWER_IN_NEED_YOU,
        "a working row keeps its now line"
    );
    assert!(drawn(&mut h, "dashboard-band-wait=ask"));
    assert!(drawn(&mut h, "dashboard-lane-row-ask-now"));
    let band = h.bounds("dashboard-band");
    let first_lane = h.bounds("dashboard-lane=repo:r1");
    assert!(
        band.bottom() <= first_lane.top(),
        "Need you sits above the lanes"
    );
}

#[gpui::test]
fn lanes_follow_the_sidebars_needs_you_sort(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![
        working("w1"),
        session("ask")
            .in_repo("r2")
            .status("awaiting_input")
            .build(),
    ]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);

    let keys: Vec<String> = lanes(&mut h)
        .lanes
        .into_iter()
        .map(|lane| lane.key)
        .collect();
    assert_eq!(keys, ["repo:r2", "repo:r1"], "the waiting repo first");
    let sidebar: Vec<String> = h
        .root(|root, _| root.sidebar_containers())
        .into_iter()
        .map(|container| container.key)
        .filter(|key| key.starts_with("repo:"))
        .collect();
    assert_eq!(keys, sidebar, "as the sidebar draws them");
    let r2 = h.bounds("dashboard-lane=repo:r2");
    let r1 = h.bounds("dashboard-lane=repo:r1");
    assert!(r2.bottom() <= r1.top(), "drawn in that order");
}

/// A dispatch run node in state `state`.
fn dispatch_tree(state: &str) -> serde_json::Value {
    json!([
        {
            "key": "dispatch:r1", "kind": "dispatch", "name": "RT-1 fix the parser",
            "state": state, "started_at": minutes_ago(30),
        },
    ])
}

/// Session `id`'s facts with a dispatch run in `state`, and that run's
/// working stretch.
fn send_dispatch(h: &mut Harness<'_>, id: &str, state: &str) {
    h.send(facts_message(vec![
        facts(id).agents(dispatch_tree(state)).build(),
    ]));
    h.send(activity_tracks_message(
        Utc::now(),
        2,
        vec![segment(
            "dispatch-r1",
            SegmentKind::Dispatch,
            SegmentActivity::Working,
            30,
            10,
        )],
    ));
}

/// The keys of the bars of `key`'s lane and whether each holds a record.
fn bars_of(h: &mut Harness<'_>, key: &str) -> Vec<(String, bool)> {
    lane(h, key)
        .bars
        .into_iter()
        .map(|bar| (bar.key, bar.track.is_some()))
        .collect()
}

#[gpui::test]
fn an_asking_sessions_dispatch_run_keeps_its_bar(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![
        session("ask")
            .in_repo("r1")
            .status("awaiting_input")
            .build(),
    ]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);
    send_dispatch(&mut h, "ask", "running");

    assert_eq!(
        bars_of(&mut h, "repo:r1"),
        [
            ("session-ask".to_owned(), false),
            ("dispatch:r1".to_owned(), true)
        ]
    );
    assert!(drawn(&mut h, "dashboard-lane-bar=dispatch:r1"));
    assert_eq!(
        lane(&mut h, "repo:r1").caption.as_deref(),
        Some("busy 20m of 2h"),
        "the dispatch run's stretch counts in the caption"
    );
}

#[gpui::test]
fn an_idle_sessions_finished_dispatch_run_keeps_its_bar(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![session("i1").in_repo("r1").build()]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);
    send_dispatch(&mut h, "i1", "finished");

    assert_eq!(
        bars_of(&mut h, "repo:r1"),
        [
            ("session-i1".to_owned(), false),
            ("dispatch:r1".to_owned(), true)
        ]
    );
    assert!(drawn(&mut h, "dashboard-lane-bar=dispatch:r1"));
    assert!(
        !drawn(&mut h, "dashboard-sub-i1-dispatch:r1"),
        "an idle row draws no nested rows"
    );
}

#[gpui::test]
fn an_open_by_status_drawer_leaves_the_lane_bars_unchanged(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![session("i1").in_repo("r1").build()]);
    let mut h = Harness::with(cx, &dir, &fixture);
    h.cx.simulate_resize(size(px(1920.0), px(1200.0)));
    h.click_on("tab-d1");
    h.click_on("dashboard-view-by-status");
    send_dispatch(&mut h, "i1", "finished");
    let closed = bars_of(&mut h, "repo:r1");

    h.click_on("dashboard-row-i1");
    assert!(drawn(&mut h, "dashboard-drawer-i1"), "the drawer is open");
    assert_eq!(
        bars_of(&mut h, "repo:r1"),
        closed,
        "the same bars either way"
    );
    assert_eq!(closed.len(), 2);
}
