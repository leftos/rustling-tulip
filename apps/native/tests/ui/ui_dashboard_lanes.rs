//! Dashboard By repo specs: a lane per repo with a listed session and the
//! No live agent table for one without, `Show all lanes` adding it as a
//! faded lane, a lane's rows nesting the agent tree, its chart's bars and
//! caption, a waiting row pointing at the Need you column above, a lane
//! row click opening By status with that row's drawer, and a repo lane's plan
//! strip with its Open plan. Each spec reaches the lanes by picking By repo on
//! the view toggle.

use crate::support;

use chrono::{DateTime, Duration, Utc};
use gpui::{Font, FontWeight, TestAppContext, TextRun, black, font, px, size};
use protocol::{
    ActivitySegment, ClientMessage, DaemonMessage, SegmentActivity, SegmentKind, SessionSnapshot,
    TabEntry,
};
use rustling_tulip_native::fonts;
use rustling_tulip_native::{ANSWER_IN_NEED_YOU, Lane, Lanes};
use serde_json::json;
use support::{
    Fixture, Harness, TestDir, activity_tracks_message, facts, facts_message, pane, plain_repo,
    repo, saved_ui, seed_ui, session, tab, workspace,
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

/// Widens the window, opens the Dashboard tab and picks By repo.
fn open_lanes(h: &mut Harness<'_>) {
    h.cx.simulate_resize(size(px(1920.0), px(1200.0)));
    h.click_on("tab-d1");
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("d1".to_owned())
    );
    h.click_on("dashboard-view-by-repo");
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
fn a_lane_swatch_takes_a_repos_accent_and_a_plain_folders_session_accent(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut r1 = repo("r1", "D:/src/r1");
    r1.appearance.accent_color = Some("#38bdf8".to_owned());
    let mut f1 = plain_repo("f1", "D:/src/f1");
    f1.appearance.accent_color = Some("#f59e0b".to_owned());
    let fixture = Fixture {
        repos: vec![r1, f1],
        sessions: vec![
            session("w1").in_repo("r1").status("working").build(),
            session("w2").in_repo("f1").status("working").build(),
        ],
        tabs: vec![tab("t1", &pane("p1", Some("w1"))), dashboard_tab("d1")],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);

    assert_eq!(
        lane(&mut h, "repo:r1").swatch,
        Some(0x0038_bdf8),
        "a git repo lane takes its container accent"
    );
    assert_eq!(
        lane(&mut h, "repo:f1").swatch,
        Some(0x00f5_9e0b),
        "a plain folder lane keeps its first session's accent"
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

#[gpui::test]
fn a_narrow_lane_row_drops_context_and_cost(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![working("w1")]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);
    assert!(
        drawn(&mut h, "dashboard-ctx-w1"),
        "a wide lane row draws its context"
    );
    h.cx.simulate_resize(size(px(1000.0), px(1200.0)));
    // The view measures itself as it draws, then lays out to that width.
    h.cx.run_until_parked_with_frame();
    assert!(
        !h.root(|root, _| root.dashboard_columns()).cost,
        "the view is narrower than the Cost column needs"
    );
    assert!(
        !drawn(&mut h, "dashboard-ctx-w1"),
        "a narrow lane row drops its context"
    );
    let now = h.bounds("dashboard-lane-row-w1-now").size.width / px(1.0);
    assert!(now >= 200.0, "the now cell is {now} px wide");
}

#[gpui::test]
fn a_nested_rows_stuck_flag_is_drawn_whole(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = on_lanes(vec![working("w1")]);
    let mut h = Harness::with(cx, &dir, &fixture);
    open_lanes(&mut h);
    let mut tree = dispatch_tree("running");
    tree[0]["stuck"] = json!({ "kind": "tool_failures", "count": 3 });
    h.send(facts_message(vec![facts("w1").agents(tree).build()]));

    let name = "dashboard-sub-w1-dispatch:r1";
    let flag = h.bounds(&format!("{name}-flag"));
    let age = h.bounds(&format!("{name}-age"));
    assert!(drawn(&mut h, &format!("{name}-flag")), "the flag is drawn");
    assert!(drawn(&mut h, &format!("{name}-age")), "the age is drawn");
    assert!(
        flag.right() <= age.left(),
        "the flag ends at {} left of the age at {}",
        flag.right(),
        age.left()
    );
    let whole = lane(&mut h, "repo:r1")
        .rows
        .into_iter()
        .find(|row| row.session_id == "w1")
        .and_then(|row| {
            row.nested
                .into_iter()
                .find(|nested| nested.key == "dispatch:r1")
        })
        .and_then(|nested| nested.stuck);
    let whole = whole.expect("the nested row carries a stuck flag");
    let measured = h.root_update(|_, window, cx| {
        let run = TextRun {
            len: whole.len(),
            font: Font {
                weight: fonts::ui_weight(cx, FontWeight::SEMIBOLD),
                ..font(fonts::ui_family(cx))
            },
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(whole.clone().into(), fonts::ui_px(cx, 11.0), &[run], None)
            .width
    });
    // The tag's 5 px padding each side, around text at least its shaped width.
    assert!(
        flag.size.width >= measured + px(10.0),
        "the flag is {} wide, its text {measured}",
        flag.size.width
    );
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

#[gpui::test]
fn a_lane_row_click_opens_by_status_with_its_drawer(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &on_lanes(vec![working("s1"), working("s2")]));
    open_lanes(&mut h);
    assert!(
        !drawn(&mut h, "dashboard-body"),
        "By status is not drawn yet"
    );

    h.click_on("dashboard-lane-row-s2");
    let text = std::fs::read_to_string(dir.path().join("native-ui.json")).expect("a saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("native-ui.json is JSON");
    assert_eq!(
        saved["dashboard"]["view"], "by_status",
        "saved like a toggle press"
    );
    assert_eq!(
        h.root(|root, _| root.active_tab_id().map(str::to_owned)),
        Some("d1".to_owned()),
        "the Dashboard stays, no pane is shown"
    );
    assert!(
        h.root(|root, _| root.dashboard_drawer("s2")).is_some(),
        "its drawer is open"
    );
    assert!(h.root(|root, _| root.dashboard_drawer("s1")).is_none());
    let (body, drawer) = (h.bounds("dashboard-body"), h.bounds("dashboard-drawer-s2"));
    assert!(
        drawer.top() >= body.top() && drawer.top() < body.bottom(),
        "the drawer is in view: {drawer:?} in {body:?}"
    );
}

/// Forty idle sessions in `r1`, `idle00` to `idle39`: at 1920 by 800 the
/// By status body shows about a dozen of their rows.
fn forty_idle() -> Vec<SessionSnapshot> {
    (0..40)
        .map(|n| {
            session(&format!("idle{n:02}"))
                .in_repo("r1")
                .status_since(minutes_ago(n))
                .build()
        })
        .collect()
}

/// The By status rows' session ids, in the order its body draws them.
fn by_status_order(h: &mut Harness<'_>) -> Vec<String> {
    h.root(|root, _| root.dashboard_view_rows())
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .map(|row| row.session_id)
        .collect()
}

/// Opens the lanes over forty idle sessions in a 1920 by 800 window.
fn short_lanes<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, &on_lanes(forty_idle()));
    open_lanes(&mut h);
    h.cx.simulate_resize(size(px(1920.0), px(800.0)));
    h
}

/// Scrolls the lanes to `id`'s lane row and clicks it.
fn click_lane_row(h: &mut Harness<'_>, id: &str) {
    let row = format!("dashboard-lane-row-{id}");
    h.scroll_into_view("dashboard-lanes", &row);
    h.click_on(&row);
}

/// Asserts `id`'s By status row sits at the top of the body with its open
/// drawer under it, inside the body.
fn assert_on_top_with_its_drawer(h: &mut Harness<'_>, id: &str) {
    let body = h.bounds("dashboard-body");
    let row = h.bounds(&format!("dashboard-row-{id}"));
    let drawer = h.bounds(&format!("dashboard-drawer-{id}"));
    let gap = row.top() - body.top();
    assert!(
        gap > px(-1.0) && gap < px(1.0),
        "{id}'s row is at the top: {row:?} in {body:?}"
    );
    assert!(
        drawer.top() >= row.bottom() - px(1.0) && drawer.bottom() <= body.bottom(),
        "{id}'s drawer is under it, in view: {drawer:?} in {body:?}"
    );
}

#[gpui::test]
fn a_lane_row_click_scrolls_its_drawer_into_view_on_the_first_by_status_frame(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = short_lanes(cx, &dir);
    assert!(
        !drawn(&mut h, "dashboard-body"),
        "By status was never drawn"
    );
    let order = by_status_order(&mut h);
    assert_eq!(order.len(), 40);

    click_lane_row(&mut h, &order[20]);
    assert_on_top_with_its_drawer(&mut h, &order[20]);
    let body = h.bounds("dashboard-body");
    assert!(
        h.bounds(&format!("dashboard-row-{}", order[0])).bottom() <= body.top(),
        "the body scrolled past its first row"
    );
}

#[gpui::test]
fn a_lane_row_click_scrolls_its_drawer_into_view_from_a_scrolled_by_status(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = short_lanes(cx, &dir);
    h.click_on("dashboard-view-by-status");
    let order = by_status_order(&mut h);
    h.scroll_into_view("dashboard-body", &format!("dashboard-row-{}", order[16]));
    let body = h.bounds("dashboard-body");
    assert!(
        h.bounds(&format!("dashboard-row-{}", order[0])).top() < body.top(),
        "By status is scrolled"
    );
    assert!(
        h.bounds(&format!("dashboard-row-{}", order[22])).top() >= body.bottom(),
        "the target row starts below the fold"
    );
    h.click_on("dashboard-view-by-repo");

    click_lane_row(&mut h, &order[22]);
    assert_on_top_with_its_drawer(&mut h, &order[22]);
}

#[gpui::test]
fn a_lane_row_click_lands_below_two_open_drawers(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = short_lanes(cx, &dir);
    h.click_on("dashboard-view-by-status");
    let order = by_status_order(&mut h);
    h.click_on(&format!("dashboard-row-{}", order[0]));
    h.click_on(&format!("dashboard-row-{}", order[1]));
    assert!(drawn(&mut h, &format!("dashboard-drawer-{}", order[0])));
    assert!(drawn(&mut h, &format!("dashboard-drawer-{}", order[1])));
    let body = h.bounds("dashboard-body");
    assert!(
        h.bounds(&format!("dashboard-row-{}", order[20])).top() >= body.bottom(),
        "the target row starts below the fold"
    );
    h.click_on("dashboard-view-by-repo");

    click_lane_row(&mut h, &order[20]);
    assert_on_top_with_its_drawer(&mut h, &order[20]);
}

/// The Plan tab `plan1`.
fn plan_tab() -> TabEntry {
    serde_json::from_value(json!({
        "id": "plan1",
        "name": "Plan",
        "content": { "kind": "plan" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("plan tab fixture")
}

/// `fixture`'s lanes on a daemon that lists the Plan board, with nothing
/// sent left unread.
fn planned_lanes<'a>(cx: &'a mut TestAppContext, dir: &TestDir, fixture: &Fixture) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, fixture);
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    open_lanes(&mut h);
    h.sent();
    h
}

/// A fresh board: `r1` on team RT with `todo` To do issues RT-1 onward and
/// one in Doing, `r2` on team OT with none when `r2_team`, else with no team.
fn send_plan(h: &mut Harness<'_>, todo: usize, r2_team: bool) {
    let issue = |n: usize, column: &str| {
        json!({
            "identifier": format!("RT-{n}"),
            "title": format!("Draw the strip's long title number {n} over the whole lane"),
            "url": "", "team_key": "RT", "column": column, "priority": n % 5,
        })
    };
    let mut issues: Vec<serde_json::Value> = (1..=todo).map(|n| issue(n, "todo")).collect();
    issues.push(issue(90, "doing"));
    let r2 = if r2_team {
        json!({ "repo_id": "r2", "team_key": "OT", "source": "saved" })
    } else {
        json!({ "repo_id": "r2", "source": "none" })
    };
    let board = json!({
        "fetched_at": Utc::now(),
        "repos": [{ "repo_id": "r1", "team_key": "RT", "source": "saved" }, r2],
        "issues": issues,
    });
    h.send(DaemonMessage::PlanBoard {
        board: serde_json::from_value(board).expect("board fixture"),
    });
}

/// Which of RT-1 to RT-5 `r1`'s strip draws.
fn next_up(h: &mut Harness<'_>) -> Vec<usize> {
    (1..=5)
        .filter(|n| drawn(h, &format!("lane-next-r1-RT-{n}")))
        .collect()
}

#[gpui::test]
fn a_repo_lane_shows_its_to_do_count_and_next_up(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = planned_lanes(cx, &dir, &on_lanes(vec![working("w1")]));
    assert!(!drawn(&mut h, "lane-plan-r1"), "no board has arrived");
    send_plan(&mut h, 5, true);

    assert!(drawn(&mut h, "lane-plan-todo-r1=To do 5"));
    assert_eq!(next_up(&mut h), [1, 2, 3]);
    assert!(drawn(&mut h, "lane-plan-more-r1=+2 more"));
    assert!(drawn(&mut h, "lane-open-plan-r1"));
    let (frame, strip) = (h.bounds("dashboard-lane=repo:r1"), h.bounds("lane-plan-r1"));
    let (head, row) = (
        h.bounds("dashboard-lane-head=repo:r1"),
        h.bounds("dashboard-lane-row-w1"),
    );
    assert!(strip.size.width >= frame.size.width - px(2.0), "full width");
    assert!(
        head.bottom() <= strip.top() && strip.bottom() <= row.top(),
        "between the head and the rows"
    );
    assert!(row.bottom() <= frame.bottom(), "the lane holds the strip");

    send_plan(&mut h, 3, true);
    assert_eq!(next_up(&mut h), [1, 2, 3]);
    assert!(drawn(&mut h, "lane-plan-todo-r1=To do 3"));
    assert!(!drawn(&mut h, "lane-plan-more-r1=+2 more"), "none left out");
}

#[gpui::test]
fn a_lane_with_nothing_to_do_keeps_its_count_and_open_plan(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = planned_lanes(cx, &dir, &on_lanes(vec![working("w1")]));
    send_plan(&mut h, 0, true);
    assert!(drawn(&mut h, "lane-plan-todo-r1=To do 0"));
    assert!(drawn(&mut h, "lane-open-plan-r1"));
    assert_eq!(next_up(&mut h), Vec::<usize>::new());

    assert!(!drawn(&mut h, "lane-plan-r2"), "r2 has no lane yet");
    h.click_on("dashboard-lanes-show-all");
    assert!(
        drawn(&mut h, "lane-plan-todo-r2=To do 0"),
        "a faded lane too"
    );
}

#[gpui::test]
fn a_workspace_lane_and_a_repo_with_no_team_draw_no_strip(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = on_lanes(vec![working("w1"), session("i2").in_repo("r2").build()]);
    fixture.repos.push(repo("r3", "D:/src/r3"));
    fixture.workspaces = vec![workspace("deck", &["r3"])];
    let mut h = planned_lanes(cx, &dir, &fixture);
    h.click_on("dashboard-lanes-show-all");
    send_plan(&mut h, 2, false);
    assert!(drawn(&mut h, "lane-plan-r1"));
    assert!(drawn(&mut h, "dashboard-lane=repo:r2"));
    assert!(!drawn(&mut h, "lane-plan-r2"), "no team");
    assert!(drawn(&mut h, "dashboard-lane=ws:deck"));
    assert!(!drawn(&mut h, "lane-plan-deck"), "a workspace");
}

#[gpui::test]
fn a_daemon_without_the_plan_feature_draws_no_strip(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &on_lanes(vec![working("w1")]));
    open_lanes(&mut h);
    send_plan(&mut h, 5, true);
    assert!(drawn(&mut h, "dashboard-lane=repo:r1"));
    assert!(!drawn(&mut h, "lane-plan-r1"));
}

#[gpui::test]
fn open_plan_and_an_issue_click_show_the_plan_tab_on_that_repo(cx: &mut TestAppContext) {
    for target in ["lane-open-plan-r1", "lane-next-r1-RT-2"] {
        let dir = TestDir::new();
        seed_ui(
            &dir,
            &json!({ "plan": { "repo": "r2", "active_only": true } }),
        );
        let mut fixture = on_lanes(vec![working("w1")]);
        fixture.tabs.push(plan_tab());
        let mut h = planned_lanes(cx, &dir, &fixture);
        send_plan(&mut h, 5, true);
        h.click_on(target);
        assert!(h.root(|root, _| root.plan_active()), "{target}");
        assert!(drawn(&mut h, "plan-card-RT-1"), "{target}: r1's cards");
        let saved = saved_ui(&dir);
        assert_eq!(saved["plan"]["repo"], "r1", "{target}");
        assert_eq!(saved["plan"]["active_only"], false, "{target}");
    }
}

#[gpui::test]
fn open_plan_keeps_the_issue_details_saved_width(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "plan": { "repo": "r2", "detail_width": 512.0 } }),
    );
    let mut h = planned_lanes(cx, &dir, &on_lanes(vec![working("w1")]));
    send_plan(&mut h, 1, true);
    h.click_on("lane-open-plan-r1");
    let saved = saved_ui(&dir);
    assert_eq!(saved["plan"]["repo"], "r1");
    assert_eq!(saved["plan"]["detail_width"], 512.0);
}

#[gpui::test]
fn open_plan_asks_for_the_tab_when_none_is_listed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = planned_lanes(cx, &dir, &on_lanes(vec![working("w1")]));
    send_plan(&mut h, 1, true);
    h.click_on("lane-open-plan-r1");
    let opens = h
        .sent()
        .into_iter()
        .filter(|msg| matches!(msg, ClientMessage::OpenPlanTab { .. }))
        .count();
    assert_eq!(opens, 1);
    assert_eq!(saved_ui(&dir)["plan"]["repo"], "r1");
}

#[gpui::test]
fn a_narrow_lane_hides_the_issues_but_never_open_plan(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = planned_lanes(cx, &dir, &on_lanes(vec![working("w1")]));
    send_plan(&mut h, 5, true);
    let beside = px(1920.0) - h.bounds("dashboard-lanes").size.width;
    let cases: [(f32, &[usize], Option<&str>); 4] = [
        (850.0, &[1, 2, 3], Some("+2 more")),
        (849.0, &[1], Some("+4 more")),
        (760.0, &[1], Some("+4 more")),
        (759.0, &[], None),
    ];
    for (width, issues, more) in cases {
        h.cx.simulate_resize(size(beside + px(width), px(1200.0)));
        assert_eq!(h.bounds("dashboard-lanes").size.width, px(width));
        assert_eq!(next_up(&mut h), issues, "{width}");
        for words in ["+2 more", "+4 more", "+5 more"] {
            assert_eq!(
                drawn(&mut h, &format!("lane-plan-more-r1={words}")),
                more == Some(words),
                "{width}: {words}"
            );
        }
        assert!(drawn(&mut h, "lane-plan-todo-r1=To do 5"), "{width}");
        let (strip, button) = (h.bounds("lane-plan-r1"), h.bounds("lane-open-plan-r1"));
        assert!(
            button.left() > strip.left() && button.right() <= strip.right(),
            "{width}: {button:?} in {strip:?}"
        );
        assert!(button.size.width >= px(50.0), "{width}: {button:?}");
    }
}
