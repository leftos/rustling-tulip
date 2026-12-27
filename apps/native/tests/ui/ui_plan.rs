//! Plan specs: the Plan tab's open and focus, a refused open's toast, the
//! rail icon, the watch on This PC's board and whose board is kept, and what
//! the tab draws: its filters, groups, session lines, sync line, the states in
//! place of the columns, the docked issue detail with its request, width, links
//! and keys, and the form that starts a session on the issue.

use std::time::Duration;

use crate::support;

use chrono::{TimeDelta, Utc};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size};
use protocol::{
    ClientMessage, DaemonMessage, PlanBoard, SessionMode, SpawnRequest, SpawnTarget, TabEntry,
    WorktreeReusePolicy,
};
use rustling_tulip_native::start_guard::StartMode;
use rustling_tulip_native::target::HostKey;
use rustling_tulip_native::{PopoutKey, RootView, ToastKind};
use serde_json::{Value, json};
use support::{
    Fixture, Harness, Opened, TestDir, pane, plain_repo, repo, saved_remote, saved_remote_over,
    saved_ui, seed_ui, session, tab,
};

fn plan_tab(id: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": "Plan",
        "content": { "kind": "plan" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("tab fixture")
}

/// Session `s1` in tab `t1`, then `extra`, on a daemon that lists the Plan
/// board.
fn harness<'a>(cx: &'a mut TestAppContext, dir: &TestDir, extra: Vec<TabEntry>) -> Harness<'a> {
    let mut fixture = Fixture::single(session("s1").build());
    fixture.tabs.extend(extra);
    let mut h = Harness::with(cx, dir, &fixture);
    h.cx.simulate_resize(size(px(2000.0), px(1200.0)));
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.sent();
    h
}

fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= px(0.0)
}

fn open_plan(h: &mut Harness<'_>) {
    h.root_update(RootView::open_or_focus_plan);
}

/// The ids of the `OpenPlanTab`s the client sent since the last read.
fn opens_sent(h: &mut Harness<'_>) -> Vec<String> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenPlanTab { id } => Some(id),
            _ => None,
        })
        .collect()
}

/// The id of the one `OpenPlanTab` the client sent since the last read.
fn one_open(h: &mut Harness<'_>) -> String {
    let sent = opens_sent(h);
    assert_eq!(sent.len(), 1, "one OpenPlanTab: {sent:?}");
    sent.into_iter().next().expect("an id")
}

fn plan_active(h: &mut Harness<'_>) -> bool {
    h.root(|root, _| root.plan_active())
}

#[gpui::test]
fn opening_plan_sends_open_plan_tab_and_focuses_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    open_plan(&mut h);
    let id = one_open(&mut h);

    h.send(DaemonMessage::PlanTabOpened {
        id,
        tab_id: "p1".to_owned(),
    });
    assert!(!plan_active(&mut h), "p1 is not listed yet");
    h.send(DaemonMessage::TabUpdated {
        tab: plan_tab("p1"),
    });
    assert!(plan_active(&mut h), "the opened tab is focused");
}

#[gpui::test]
fn a_second_open_focuses_the_existing_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![plan_tab("p1")]);
    assert!(!plan_active(&mut h), "another tab shows first");
    open_plan(&mut h);
    assert!(opens_sent(&mut h).is_empty(), "the listed tab is focused");
    assert!(plan_active(&mut h));
}

#[gpui::test]
fn a_refused_open_shows_a_toast(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    open_plan(&mut h);
    let id = one_open(&mut h);
    h.send(DaemonMessage::Error {
        message: "open plan tab failed: disk full".to_owned(),
        request_id: Some(id.clone()),
        code: Some(protocol::error_codes::OPEN_FAILED.to_owned()),
    });
    let toasts: Vec<(ToastKind, String, Option<String>)> = h.root(|root, _| {
        root.toasts()
            .iter()
            .map(|toast| (toast.kind, toast.title.clone(), toast.detail.clone()))
            .collect()
    });
    assert_eq!(
        toasts,
        [(
            ToastKind::Error,
            "Couldn't open Plan".to_owned(),
            Some("open plan tab failed: disk full".to_owned())
        )]
    );

    h.send(DaemonMessage::PlanTabOpened {
        id,
        tab_id: "p1".to_owned(),
    });
    h.send(DaemonMessage::TabUpdated {
        tab: plan_tab("p1"),
    });
    assert!(!plan_active(&mut h), "the refused id is forgotten");
}

#[gpui::test]
fn the_plan_tab_draws_its_loading_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![plan_tab("p1")]);
    assert!(!drawn(&mut h, "plan-loading"), "not while t1 shows");
    h.click_on("tab-p1");
    assert!(plan_active(&mut h));
    assert!(drawn(&mut h, "plan-loading"));
}

/// Repos `tulip` (team RT) and `yaat` (team OT), session `s1` working in
/// tab `t1`, and the Plan tab `p1`.
fn fixture() -> Fixture {
    let mut fixture = Fixture::single(
        session("s1")
            .user_label("Fix the parser")
            .status("working")
            .build(),
    );
    fixture.repos = vec![repo("tulip", "C:/tulip"), repo("yaat", "C:/yaat")];
    fixture.tabs.push(plan_tab("p1"));
    fixture
}

/// [`fixture`] on a daemon that lists the Plan board and `extra`, with the
/// Plan tab active and nothing sent left unread.
fn on_plan_with<'a>(cx: &'a mut TestAppContext, dir: &TestDir, extra: &[&str]) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, &fixture());
    h.cx.simulate_resize(size(px(2000.0), px(1400.0)));
    let mut features = vec![protocol::FEATURE_PLAN_BOARD];
    features.extend(extra);
    h.reconnect_with_features(&features);
    h.click_on("tab-p1");
    h.sent();
    h
}

fn on_plan<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    on_plan_with(cx, dir, &[])
}

/// The `on` of every `WatchPlan` sent since the last read, in order.
fn watches(h: &mut Harness<'_>) -> Vec<bool> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::WatchPlan { on } => Some(on),
            _ => None,
        })
        .collect()
}

fn issue(id: &str, team: &str, column: &str) -> Value {
    json!({ "identifier": id, "title": id, "url": id, "team_key": team, "column": column })
}

/// A board read five minutes ago over both repos, holding `issues`.
fn board(issues: &[Value]) -> PlanBoard {
    serde_json::from_value(json!({
        "fetched_at": Utc::now() - TimeDelta::seconds(310),
        "repos": [
            { "repo_id": "tulip", "team_key": "RT", "source": "saved" },
            { "repo_id": "yaat", "team_key": "OT", "source": "inferred" },
        ],
        "projects": [
            { "id": "p1", "name": "Plan tab", "url": "" },
            { "id": "p2", "name": "Phone", "url": "" },
        ],
        "issues": issues,
    }))
    .expect("board fixture")
}

/// To do RT-1 and OT-1, and RT-2 in Doing, which makes `tulip` active.
fn two_repo_board() -> PlanBoard {
    board(&[
        issue("RT-1", "RT", "todo"),
        issue("OT-1", "OT", "todo"),
        issue("RT-2", "RT", "doing"),
    ])
}

fn send_board(h: &mut Harness<'_>, board: PlanBoard) {
    h.send(DaemonMessage::PlanBoard { board });
}

/// Which of `ids`' cards are drawn.
fn cards<'i>(h: &mut Harness<'_>, ids: &[&'i str]) -> Vec<&'i str> {
    ids.iter()
        .copied()
        .filter(|id| drawn(h, &format!("plan-card-{id}")))
        .collect()
}

const IDS: [&str; 3] = ["RT-1", "OT-1", "RT-2"];

#[gpui::test]
fn the_board_is_watched_while_the_tab_is_active_once_each_way(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![plan_tab("p1")]);
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "t1 shows");
    h.click_on("tab-p1");
    assert_eq!(watches(&mut h), [true]);
    send_board(&mut h, two_repo_board());
    h.advance(Duration::from_secs(120));
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "already watched");
    h.click_on("tab-t1");
    assert_eq!(watches(&mut h), [false]);
    h.advance(Duration::from_secs(120));
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "already ended");
    h.click_on("tab-p1");
    assert_eq!(watches(&mut h), [true]);
    assert_eq!(cards(&mut h, &IDS), IDS, "the last board shows at once");
}

fn dashboard_tab(id: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": "Dashboard",
        "content": { "kind": "dashboard" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("tab fixture")
}

#[gpui::test]
fn the_by_repo_view_watches_the_board_and_by_status_does_not(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![plan_tab("p1"), dashboard_tab("d1")]);
    h.click_on("tab-d1");
    assert_eq!(watches(&mut h), [true], "By repo is the default");
    h.click_on("dashboard-view-by-status");
    assert_eq!(watches(&mut h), [false]);
    h.click_on("tab-t1");
    h.click_on("tab-d1");
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "By status, again");
    h.click_on("dashboard-view-by-repo");
    assert_eq!(watches(&mut h), [true]);
    h.click_on("tab-p1");
    assert!(plan_active(&mut h));
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "on to the Plan tab");
    h.click_on("tab-d1");
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "and back");
    h.click_on("tab-t1");
    assert_eq!(watches(&mut h), [false], "any other tab");
}

#[gpui::test]
fn the_by_repo_view_needs_the_feature_and_a_connection_to_watch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = fixture();
    fixture.tabs.push(dashboard_tab("d1"));
    let mut h = Harness::with(cx, &dir, &fixture);
    h.cx.simulate_resize(size(px(2000.0), px(1200.0)));
    h.sent();
    h.click_on("tab-d1");
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "no feature");

    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture);
    assert_eq!(watches(&mut h), [true]);
    h.lose_connection();
    h.click_on("dashboard-view-by-status");
    h.click_on("dashboard-view-by-repo");
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "no connection");
}

#[gpui::test]
fn a_daemon_without_the_feature_gets_no_watch_and_shows_no_icon(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &fixture());
    h.cx.simulate_resize(size(px(2000.0), px(1200.0)));
    h.sent();
    assert!(!drawn(&mut h, "activity-plan"));
    h.click_on("tab-p1");
    assert!(plan_active(&mut h), "a restored tab still shows");
    assert_eq!(watches(&mut h), Vec::<bool>::new());
    assert!(drawn(&mut h, "plan-unsupported"));
    assert!(!drawn(&mut h, "plan-loading"));
}

#[gpui::test]
fn the_rail_icon_under_the_dashboard_opens_the_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    let (dashboard, plan) = (h.bounds("activity-dashboard"), h.bounds("activity-plan"));
    assert_eq!(plan.top(), dashboard.bottom(), "right under the Dashboard");
    h.click_on("activity-plan");
    one_open(&mut h);
}

#[gpui::test]
fn a_board_from_another_host_is_ignored(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &fixture(), &["b1"]);
    h.cx.simulate_resize(size(px(2000.0), px(1200.0)));
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.click_on("tab-p1");
    h.host(&saved_remote()).send(DaemonMessage::PlanBoard {
        board: two_repo_board(),
    });
    assert!(drawn(&mut h, "plan-loading"));
    assert_eq!(cards(&mut h, &IDS), Vec::<&str>::new());
    send_board(&mut h, two_repo_board());
    assert_eq!(cards(&mut h, &IDS), IDS);
}

#[gpui::test]
fn a_disconnect_clears_the_board_and_the_next_connection_watches_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    h.lose_connection();
    assert_eq!(watches(&mut h), Vec::<bool>::new(), "nothing on a drop");
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture());
    assert_eq!(watches(&mut h), [true]);
    assert!(drawn(&mut h, "plan-loading"), "the old board is gone");
    assert_eq!(cards(&mut h, &IDS), Vec::<&str>::new());
}

#[gpui::test]
fn a_pill_pick_narrows_the_cards_and_survives_a_reload(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    assert_eq!(cards(&mut h, &IDS), IDS);
    h.click_on("plan-pill-yaat");
    assert_eq!(cards(&mut h, &IDS), ["OT-1"]);
    assert_eq!(saved_ui(&dir)["plan"]["repo"], "yaat");
    drop(h);

    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    assert_eq!(cards(&mut h, &IDS), ["OT-1"], "the pick came back");
    h.click_on("plan-pill-yaat");
    assert_eq!(cards(&mut h, &IDS), IDS, "a second pick goes back to All");
    h.click_on("plan-pill-tulip");
    assert_eq!(cards(&mut h, &IDS), ["RT-1", "RT-2"]);
    h.click_on("plan-pill-all");
    assert_eq!(cards(&mut h, &IDS), IDS);
}

#[gpui::test]
fn active_only_narrows_the_cards_and_survives_a_reload(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    h.click_on("plan-active-only");
    assert_eq!(cards(&mut h, &IDS), ["RT-1", "RT-2"]);
    assert!(!drawn(&mut h, "plan-pill-yaat"), "no pill for an idle repo");
    assert_eq!(saved_ui(&dir)["plan"]["active_only"], true);
    drop(h);

    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    assert_eq!(
        cards(&mut h, &IDS),
        ["RT-1", "RT-2"],
        "the switch came back"
    );
    h.click_on("plan-active-only");
    assert_eq!(cards(&mut h, &IDS), IDS);
}

#[gpui::test]
fn show_all_expands_one_group_only(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    let mut issues = Vec::new();
    for (project, first) in [("p1", 10), ("p2", 20)] {
        for at in 0..9 {
            let mut issue = issue(&format!("RT-{}", first + at), "RT", "todo");
            issue["project_id"] = json!(project);
            issues.push(issue);
        }
    }
    send_board(&mut h, board(&issues));
    let last = ["RT-16", "RT-18", "RT-26", "RT-28"];
    assert_eq!(cards(&mut h, &last), ["RT-16", "RT-26"], "seven of nine");
    h.click_on("plan-more-RT-p1");
    assert_eq!(cards(&mut h, &last), ["RT-16", "RT-18", "RT-26"]);
    h.click_on("plan-more-RT-p1");
    assert_eq!(cards(&mut h, &last), ["RT-16", "RT-26"], "Show fewer");
}

#[gpui::test]
fn each_problem_says_why_and_a_key_problem_opens_the_linear_settings(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan_with(cx, &dir, &[protocol::FEATURE_LINEAR_SETTINGS]);
    for (problem, text, button) in [
        (
            "no_key",
            "This host has no Linear API key. Add one in Settings › Linear.",
            true,
        ),
        (
            "key_rejected",
            "Linear refused this host's API key. Check it in Settings › Linear.",
            true,
        ),
        (
            "off",
            "Linear is off on this host. Turn it on in Settings › Linear.",
            true,
        ),
        (
            "offline",
            "This daemon runs offline, so it does not read Linear.",
            false,
        ),
        ("no_teams", "No repo on this host has a Linear team.", false),
        (
            "a_later_reason",
            "This host cannot read its Linear board.",
            false,
        ),
    ] {
        let board = serde_json::from_value(json!({ "problem": problem })).expect("a problem");
        send_board(&mut h, board);
        assert!(drawn(&mut h, "plan-problem"), "{problem}");
        assert!(drawn(&mut h, &format!("plan-problem={text}")), "{problem}");
        assert_eq!(drawn(&mut h, "plan-open-settings"), button, "{problem}");
        assert!(!drawn(&mut h, "plan-pill-all"), "no pills: {problem}");
    }
    let board = serde_json::from_value(json!({ "problem": "no_key" })).expect("a problem");
    send_board(&mut h, board);
    h.click_on("plan-open-settings");
    assert_eq!(h.root(|root, _| root.settings_tab()), "Linear");
    assert!(drawn(&mut h, "settings-tab-linear"));
}

#[gpui::test]
fn a_stale_board_keeps_its_cards_and_says_its_age_and_the_error(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    assert!(drawn(&mut h, "plan-sync=Linear · 5m ago"));
    let mut stale = two_repo_board();
    stale.stale = true;
    stale.error = Some("Linear answered HTTP 500".to_owned());
    send_board(&mut h, stale);
    assert!(drawn(
        &mut h,
        "plan-sync=Linear · 5m ago · Linear answered HTTP 500"
    ));
    assert_eq!(cards(&mut h, &IDS), IDS);
}

#[gpui::test]
fn a_failed_first_read_is_no_empty_board(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(
        &mut h,
        PlanBoard {
            stale: true,
            error: Some("timed out".to_owned()),
            ..PlanBoard::default()
        },
    );
    assert!(drawn(&mut h, "plan-failed"));
    assert!(drawn(
        &mut h,
        "plan-failed=The plan could not be read: timed out"
    ));
    assert!(!drawn(&mut h, "plan-column-todo"));
}

#[gpui::test]
fn a_filter_that_leaves_nothing_offers_every_repo(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, board(&[issue("RT-1", "RT", "todo")]));
    h.click_on("plan-active-only");
    assert!(drawn(&mut h, "plan-no-match"));
    assert!(!drawn(&mut h, "plan-column-todo"));
    h.click_on("plan-pill-all");
    assert!(drawn(&mut h, "plan-no-match"), "Active only still hides it");
    h.click_on("plan-clear-filter");
    assert_eq!(cards(&mut h, &["RT-1"]), ["RT-1"]);
    let saved = saved_ui(&dir);
    assert_eq!(saved["plan"]["active_only"], false);
    assert_eq!(saved["plan"]["repo"], Value::Null);
}

#[gpui::test]
fn a_doing_card_lists_its_known_sessions_and_skips_an_unknown_one(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    let mut doing = issue("RT-2", "RT", "doing");
    doing["session_ids"] = json!(["ghost", "s1"]);
    doing["state"] = json!({ "name": "In Review", "kind": "started", "color": "#f2c94c" });
    send_board(&mut h, board(&[doing]));
    assert!(drawn(&mut h, "plan-session-RT-2-s1"));
    assert!(drawn(
        &mut h,
        "plan-session-RT-2-s1=Fix the parser · Working"
    ));
    assert!(!drawn(&mut h, "plan-session-RT-2-ghost"));
    assert!(!drawn(&mut h, "plan-session-more-RT-2"), "none left out");
    assert!(drawn(&mut h, "plan-state-RT-2=In Review"));
}

#[gpui::test]
fn a_safe_start_resets_the_filter(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "plan": { "repo": "yaat", "active_only": true } }),
    );
    let mut h = Harness::open_in_mode(cx, &dir, StartMode::Ask);
    h.send(DaemonMessage::Tabs {
        tabs: vec![plan_tab("p1")],
    });
    h.click_on("start-prompt-without");
    let saved = saved_ui(&dir);
    assert_eq!(saved["plan"]["repo"], Value::Null);
    assert_eq!(saved["plan"]["active_only"], false);
}

/// The team and the id of every backlog request sent since the last read,
/// in order.
fn backlog_asks(h: &mut Harness<'_>) -> Vec<(String, String)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GetPlanBacklog {
                team_key,
                request_id,
            } => Some((team_key, request_id.expect("a request id"))),
            _ => None,
        })
        .collect()
}

fn teams(asks: &[(String, String)]) -> Vec<&str> {
    asks.iter().map(|(team, _)| team.as_str()).collect()
}

/// Answers request `ask` with backlog issues `ids`, read `minutes` ago
/// when the answer is `stale`.
fn answer(h: &mut Harness<'_>, ask: &(String, String), ids: &[&str], stale: Option<i64>) {
    let issues: Vec<Value> = ids.iter().map(|id| issue(id, &ask.0, "backlog")).collect();
    let msg = json!({
        "type": "plan_backlog",
        "request_id": ask.1,
        "team_key": ask.0,
        "issues": issues,
        "fetched_at": Utc::now() - TimeDelta::seconds(stale.unwrap_or(0) * 60 + 5),
        "stale": stale.is_some(),
    });
    h.send(serde_json::from_value(msg).expect("a backlog answer"));
}

fn refuse(h: &mut Harness<'_>, id: &str, message: &str) {
    h.send(DaemonMessage::Error {
        message: message.to_owned(),
        request_id: Some(id.to_owned()),
        code: None,
    });
}

/// The Plan tab over [`two_repo_board`] with the Backlog column open, and
/// the requests that sent.
fn backlog_open<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
) -> (Harness<'a>, Vec<(String, String)>) {
    let mut h = on_plan(cx, dir);
    send_board(&mut h, two_repo_board());
    h.sent();
    h.click_on("plan-backlog");
    let asks = backlog_asks(&mut h);
    (h, asks)
}

#[gpui::test]
fn opening_the_backlog_asks_once_per_shown_team(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    assert!(backlog_asks(&mut h).is_empty(), "closed at start");
    assert!(!drawn(&mut h, "plan-column-backlog"));
    h.click_on("plan-backlog");
    let asks = backlog_asks(&mut h);
    assert_eq!(teams(&asks), ["RT", "OT"]);
    assert!(drawn(&mut h, "plan-backlog-loading"));
    let (backlog, todo) = (
        h.bounds("plan-column-backlog"),
        h.bounds("plan-column-todo"),
    );
    assert!(backlog.right() < todo.left(), "left of To do");

    send_board(&mut h, two_repo_board());
    h.click_on("plan-backlog");
    assert!(!drawn(&mut h, "plan-column-backlog"));
    h.click_on("plan-backlog");
    assert!(backlog_asks(&mut h).is_empty(), "both still pending");

    answer(&mut h, &asks[0], &["RT-50", "RT-51"], None);
    answer(&mut h, &asks[1], &["OT-50"], Some(25));
    let held = ["RT-50", "RT-51", "OT-50"];
    assert_eq!(cards(&mut h, &held), held);
    assert!(drawn(&mut h, "plan-note-backlog=25m old"));
}

#[gpui::test]
fn a_backlog_answer_with_an_unknown_id_is_ignored(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, asks) = backlog_open(cx, &dir);
    let stranger = ("RT".to_owned(), "not-asked".to_owned());
    answer(&mut h, &stranger, &["RT-50"], None);
    assert_eq!(cards(&mut h, &["RT-50"]), Vec::<&str>::new());
    assert!(drawn(&mut h, "plan-backlog-loading"));
    answer(&mut h, &asks[0], &["RT-51"], None);
    answer(&mut h, &asks[0], &["RT-52"], None);
    assert_eq!(
        cards(&mut h, &["RT-51", "RT-52"]),
        ["RT-51"],
        "an answered id is spent"
    );
}

#[gpui::test]
fn a_filter_change_asks_for_the_newly_shown_team_only(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    h.click_on("plan-pill-tulip");
    h.click_on("plan-backlog");
    assert_eq!(teams(&backlog_asks(&mut h)), ["RT"]);
    h.click_on("plan-pill-all");
    assert_eq!(teams(&backlog_asks(&mut h)), ["OT"]);
}

#[gpui::test]
fn a_refused_backlog_shows_its_message_and_retry_asks_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, asks) = backlog_open(cx, &dir);
    answer(&mut h, &asks[0], &["RT-50"], None);
    refuse(&mut h, &asks[1].1, "Linear answered HTTP 503");
    let line = "plan-backlog-error=The backlog could not be read: Linear answered HTTP 503";
    assert!(drawn(&mut h, line));
    assert_eq!(cards(&mut h, &["RT-50"]), ["RT-50"], "what is held stays");
    assert!(h.root(|root, _| root.toasts().is_empty()));
    send_board(&mut h, two_repo_board());
    h.advance(Duration::from_secs(60));
    assert!(backlog_asks(&mut h).is_empty(), "not asked on its own");
    h.click_on("plan-backlog-retry");
    let again = backlog_asks(&mut h);
    assert_eq!(teams(&again), ["OT"]);
    assert!(!drawn(&mut h, line));

    refuse(&mut h, &again[0].1, "Linear answered HTTP 503");
    h.click_on("plan-backlog");
    h.click_on("plan-backlog");
    assert_eq!(teams(&backlog_asks(&mut h)), ["OT"], "reopening asks again");
}

#[gpui::test]
fn an_open_backlog_asks_again_after_five_minutes_and_a_closed_one_does_not(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (mut h, asks) = backlog_open(cx, &dir);
    for ask in &asks {
        answer(&mut h, ask, &[], None);
    }
    assert!(drawn(&mut h, "plan-empty-backlog"));
    for _ in 0..4 {
        h.advance(Duration::from_secs(60));
    }
    assert!(backlog_asks(&mut h).is_empty(), "four minutes old");
    h.advance(Duration::from_secs(60));
    let again = backlog_asks(&mut h);
    assert_eq!(teams(&again), ["RT", "OT"]);
    for ask in &again {
        answer(&mut h, ask, &[], None);
    }
    h.click_on("plan-backlog");
    for _ in 0..6 {
        h.advance(Duration::from_secs(60));
    }
    assert!(backlog_asks(&mut h).is_empty(), "closed");
}

#[gpui::test]
fn a_disconnect_or_a_lost_feature_forgets_a_pending_backlog(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, old) = backlog_open(cx, &dir);
    h.lose_connection();
    assert!(backlog_asks(&mut h).is_empty(), "nothing on a drop");
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture());
    send_board(&mut h, two_repo_board());
    let asks = backlog_asks(&mut h);
    assert_eq!(teams(&asks), ["RT", "OT"], "asked anew");
    answer(&mut h, &old[0], &["RT-50"], None);
    assert!(cards(&mut h, &["RT-50"]).is_empty(), "the old id is gone");
    answer(&mut h, &asks[0], &["RT-51"], None);
    assert_eq!(cards(&mut h, &["RT-51"]), ["RT-51"]);

    h.reconnect_with_features(&[]);
    h.load(&fixture());
    assert!(drawn(&mut h, "plan-unsupported"));
    assert_eq!(teams(&backlog_asks(&mut h)), Vec::<&str>::new());
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture());
    send_board(&mut h, two_repo_board());
    assert!(cards(&mut h, &["RT-51"]).is_empty(), "the answers are gone");
    assert_eq!(teams(&backlog_asks(&mut h)), ["RT", "OT"]);
}

#[gpui::test]
fn the_backlog_chip_counts_once_every_shown_team_answered(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, asks) = backlog_open(cx, &dir);
    assert!(drawn(&mut h, "plan-backlog=Backlog"));
    answer(&mut h, &asks[0], &["RT-50", "RT-51"], None);
    assert!(drawn(&mut h, "plan-backlog=Backlog"), "OT has not answered");
    answer(&mut h, &asks[1], &["OT-50"], None);
    assert!(drawn(&mut h, "plan-backlog=Backlog 3"));
    h.click_on("plan-pill-yaat");
    assert!(drawn(&mut h, "plan-backlog=Backlog 1"));
    h.click_on("plan-backlog");
    assert!(drawn(&mut h, "plan-backlog=Backlog 1"), "closing keeps it");
}

/// [`two_repo_board`] with `yaat` on no team.
fn yaat_without_team() -> PlanBoard {
    let mut board = two_repo_board();
    board.repos[1].team_key = None;
    board.repos[1].source = protocol::PlanTeamSource::None;
    board
}

/// The No team menu open over [`yaat_without_team`] on a host that read
/// teams RT and OT, with nothing sent left unread.
fn team_menu<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = on_plan(cx, dir);
    h.send(DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_owned(), "OT".to_owned()],
        workspace: Some("acme".to_owned()),
        key_configured: true,
    });
    send_board(&mut h, yaat_without_team());
    h.click_on("plan-no-team");
    h.sent();
    h
}

/// The repo, the team key and the id of every team save sent since the
/// last read.
fn team_saves(h: &mut Harness<'_>) -> Vec<(String, Option<String>, String)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::SetRepoLinearTeam {
                repo_id,
                team_key,
                request_id,
            } => Some((repo_id, team_key, request_id.expect("a request id"))),
            _ => None,
        })
        .collect()
}

fn menu_open(h: &mut Harness<'_>) -> bool {
    h.root(|root, _| root.plan_menu_open())
}

#[gpui::test]
fn the_no_team_menu_lists_only_repos_without_a_team(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    assert!(!drawn(&mut h, "plan-no-team"), "every repo has a team");
    send_board(&mut h, yaat_without_team());
    assert!(drawn(&mut h, "plan-no-team=1 with no team"));
    h.click_on("plan-no-team");
    assert!(drawn(&mut h, "plan-team-none"), "no team keys yet");
    h.keys("escape");
    drop(h);

    let mut h = team_menu(cx, &dir);
    assert!(drawn(&mut h, "plan-team-row-yaat"));
    assert!(!drawn(&mut h, "plan-team-row-tulip"));
    assert!(drawn(&mut h, "plan-team-yaat-RT"));
    assert!(drawn(&mut h, "plan-team-yaat-OT"));
}

#[gpui::test]
fn a_picked_team_is_saved_and_saving_ends_on_the_board_that_has_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = team_menu(cx, &dir);
    h.click_on("plan-team-yaat-OT");
    let saves = team_saves(&mut h);
    let sent = (saves[0].0.as_str(), saves[0].1.as_deref());
    assert_eq!((saves.len(), sent), (1, ("yaat", Some("OT"))));
    assert!(drawn(&mut h, "plan-team-saving-yaat"));
    assert!(!drawn(&mut h, "plan-team-yaat-OT"), "no second pick");
    send_board(&mut h, yaat_without_team());
    assert!(drawn(&mut h, "plan-team-saving-yaat"), "not listed yet");
    send_board(&mut h, two_repo_board());
    assert!(!drawn(&mut h, "plan-team-saving-yaat"));
    assert!(!menu_open(&mut h), "no repo is left to list");
    send_board(&mut h, yaat_without_team());
    h.click_on("plan-no-team");
    assert!(drawn(&mut h, "plan-team-yaat-OT"), "the save is over");
}

#[gpui::test]
fn a_refused_team_save_shows_its_message_in_the_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = team_menu(cx, &dir);
    h.click_on("plan-team-yaat-OT");
    let saves = team_saves(&mut h);
    refuse(&mut h, &saves[0].2, "disk full");
    assert!(drawn(&mut h, "plan-team-error-yaat=disk full"));
    assert!(!drawn(&mut h, "plan-team-saving-yaat"));
    assert!(h.root(|root, _| root.toasts().is_empty()));
    h.click_on("plan-team-yaat-RT");
    assert_eq!(team_saves(&mut h).len(), 1, "another pick goes out");
    assert!(!drawn(&mut h, "plan-team-error-yaat=disk full"));
}

#[gpui::test]
fn forgetting_a_saved_team_sends_none(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, two_repo_board());
    h.right_click_on("plan-pill-yaat");
    assert!(!menu_open(&mut h), "an inferred team has nothing to forget");
    h.right_click_on("plan-pill-tulip");
    h.click_on("plan-forget-team");
    let saves = team_saves(&mut h);
    let sent = (saves[0].0.as_str(), saves[0].1.as_deref());
    assert_eq!((saves.len(), sent), (1, ("tulip", None)));
    assert!(!menu_open(&mut h));
    refuse(&mut h, &saves[0].2, "disk full");
    let toasts: Vec<String> = h.root(|root, _| {
        let toasts = root.toasts();
        toasts.iter().map(|toast| toast.title.clone()).collect()
    });
    assert_eq!(toasts, ["Couldn't forget the repo's Linear team"]);
}

#[gpui::test]
fn escape_or_a_click_outside_closes_the_team_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = team_menu(cx, &dir);
    assert!(menu_open(&mut h));
    h.keys("ctrl-shift-n");
    assert!(menu_open(&mut h));
    assert!(!drawn(&mut h, "spawn-dialog"), "the menu has the keyboard");
    h.keys("escape");
    assert!(!menu_open(&mut h));
    assert!(!drawn(&mut h, "plan-team-menu"));

    h.click_on("plan-no-team");
    assert!(menu_open(&mut h));
    h.click_on("plan-column-done");
    assert!(!menu_open(&mut h), "a click outside");
}

#[gpui::test]
fn a_partly_answered_backlog_says_more_is_loading(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, asks) = backlog_open(cx, &dir);
    answer(&mut h, &asks[0], &["RT-50", "RT-51"], None);
    assert_eq!(cards(&mut h, &["RT-50", "RT-51"]), ["RT-50", "RT-51"]);
    assert!(drawn(&mut h, "plan-backlog-loading"), "OT is pending");
    assert!(h.bounds("plan-backlog-loading").top() > h.bounds("plan-card-RT-51").bottom());
    assert!(!drawn(&mut h, "plan-count-backlog=2"), "no partial count");
    answer(&mut h, &asks[1], &[], None);
    assert!(!drawn(&mut h, "plan-backlog-loading"));
    assert!(drawn(&mut h, "plan-count-backlog=2"));

    for _ in 0..5 {
        h.advance(Duration::from_secs(60));
    }
    assert_eq!(teams(&backlog_asks(&mut h)), ["RT", "OT"], "a refresh");
    assert!(!drawn(&mut h, "plan-backlog-loading"), "both are held");
    assert!(drawn(&mut h, "plan-count-backlog=2"));
}

#[gpui::test]
fn a_team_save_refused_with_the_menu_closed_raises_a_toast(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = team_menu(cx, &dir);
    h.click_on("plan-team-yaat-OT");
    let saves = team_saves(&mut h);
    h.keys("escape");
    refuse(&mut h, &saves[0].2, "disk full");
    let toasts: Vec<(ToastKind, String, Option<String>)> = h.root(|root, _| {
        root.toasts()
            .iter()
            .map(|toast| (toast.kind, toast.title.clone(), toast.detail.clone()))
            .collect()
    });
    assert_eq!(
        toasts,
        [(
            ToastKind::Error,
            "Couldn't save the repo's Linear team".to_owned(),
            Some("disk full".to_owned())
        )]
    );
    h.click_on("plan-no-team");
    assert!(drawn(&mut h, "plan-team-yaat-OT"), "it can be picked again");
    assert!(!drawn(&mut h, "plan-team-saving-yaat"));
}

/// Which of the spawn, Shell… and workspace dialogs are open.
fn dialogs_open(h: &mut Harness<'_>) -> [bool; 3] {
    h.root(|root, _| {
        [
            root.spawn_dialog_open(),
            root.shell_dialog_open(),
            root.workspace_creator_open(),
        ]
    })
}

/// The No team menu open in the main window beside popped-out tab `t1`,
/// whose session exited.
fn team_menu_beside_a_popout<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
) -> (Harness<'a>, VisualTestContext) {
    let mut fixture = fixture();
    fixture.sessions = vec![session("s1").in_repo("tulip").exited(3).build()];
    let mut h = Harness::with(cx, dir, &fixture);
    h.cx.simulate_resize(size(px(2000.0), px(1400.0)));
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.root_update(|root, window, cx| {
        let key = PopoutKey::Tab {
            tab_id: "t1".to_owned(),
        };
        root.open_popout(key, window, cx)
    });
    h.click_on("tab-p1");
    send_board(&mut h, yaat_without_team());
    h.click_on("plan-no-team");
    assert!(menu_open(&mut h));
    let popout = h.popout_window();
    (h, popout)
}

/// Presses the pop-out's button that starts a new session.
fn press_new_session(h: &mut Harness<'_>, popout: &mut VisualTestContext) {
    popout.run_until_parked_with_frame();
    let button = popout
        .debug_bounds("exited-new-session-p1")
        .expect("the pop-out offers a new session");
    popout.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::none());
    h.cx.run_until_parked_with_frame();
}

#[gpui::test]
fn a_popouts_new_session_opens_no_dialog_under_the_team_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, mut popout) = team_menu_beside_a_popout(cx, &dir);
    press_new_session(&mut h, &mut popout);
    assert_eq!(dialogs_open(&mut h), [false; 3]);
    assert!(menu_open(&mut h), "the menu stays");
    h.keys("escape");
    press_new_session(&mut h, &mut popout);
    assert_eq!(dialogs_open(&mut h), [true, false, false], "without it");
}

#[gpui::test]
fn the_shell_dialog_does_not_open_under_the_team_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = team_menu(cx, &dir);
    h.root_update(RootView::open_shell_dialog);
    assert_eq!(dialogs_open(&mut h), [false; 3]);
    h.keys("escape");
    h.root_update(RootView::open_shell_dialog);
    assert_eq!(dialogs_open(&mut h), [false, true, false], "without it");
}

#[gpui::test]
fn the_workspace_creator_does_not_open_under_the_team_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = team_menu(cx, &dir);
    let open = |h: &mut Harness<'_>| {
        h.root_update(|root, window, cx| root.open_workspace_creator(HostKey::Local, window, cx));
    };
    open(&mut h);
    assert_eq!(dialogs_open(&mut h), [false; 3]);
    h.keys("escape");
    open(&mut h);
    assert_eq!(dialogs_open(&mut h), [false, false, true], "without it");
}

/// The identifier and the id of every issue request sent since the last
/// read, in order.
fn detail_asks(h: &mut Harness<'_>) -> Vec<(String, String)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GetPlanIssue {
                identifier,
                request_id,
            } => Some((identifier, request_id.expect("a request id"))),
            _ => None,
        })
        .collect()
}

/// The id of the one issue request sent since the last read, for
/// `identifier`.
fn one_ask(h: &mut Harness<'_>, identifier: &str) -> String {
    let asks = detail_asks(h);
    assert_eq!(asks.len(), 1, "one GetPlanIssue: {asks:?}");
    assert_eq!(asks[0].0, identifier);
    asks[0].1.clone()
}

/// [`issue`] with a title, a Linear address and `updated_at` that many minutes
/// after a fixed time.
fn dated(id: &str, column: &str, minutes: i64) -> Value {
    let start: chrono::DateTime<Utc> = "2026-11-18T09:30:00Z".parse().expect("a time");
    let mut issue = issue(id, "RT", column);
    issue["title"] = json!(format!("Title of {id}"));
    issue["url"] = json!(format!("https://linear.app/acme/issue/{id}"));
    issue["updated_at"] = json!(start + TimeDelta::minutes(minutes));
    issue
}

/// RT-1 to do and RT-2 in Doing, RT-1 changed at `minutes`.
fn dated_board(minutes: i64) -> PlanBoard {
    board(&[dated("RT-1", "todo", minutes), dated("RT-2", "doing", 0)])
}

/// Answers issue request `id` with `issue` and `extra`'s fields over an empty
/// detail.
fn answer_detail(h: &mut Harness<'_>, id: &str, issue: &Value, extra: &Value) {
    let mut detail = json!({ "issue": issue, "description": "", "fetched_at": Utc::now() });
    for (name, value) in extra.as_object().expect("fields") {
        detail[name.as_str()] = value.clone();
    }
    let msg = json!({ "type": "plan_issue_detail", "request_id": id, "detail": detail });
    h.send(serde_json::from_value(msg).expect("a detail answer"));
}

/// The Plan tab over [`dated_board`] with RT-1's card clicked, and the id of
/// its request.
fn detail_open<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, String) {
    let mut h = on_plan(cx, dir);
    h.send(DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_owned()],
        workspace: Some("acme".to_owned()),
        key_configured: true,
    });
    send_board(&mut h, dated_board(0));
    h.click_on("plan-card-RT-1");
    let id = one_ask(&mut h, "RT-1");
    (h, id)
}

#[gpui::test]
fn the_start_button_stays_put_when_the_detail_arrives(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    let before = h.bounds("plan-detail-start");
    assert!(
        before.origin.x >= px(0.0),
        "Start shows while the issue loads"
    );
    let mut issue = dated("RT-1", "todo", 0);
    issue["labels"] = json!(["Bug"]);
    issue["project_id"] = json!("p1");
    answer_detail(&mut h, &id, &issue, &json!({ "description": "Some words" }));
    assert!(drawn(&mut h, "plan-detail-meta"), "the meta line arrives");
    let after = h.bounds("plan-detail-start");
    assert_eq!(after.origin.x, before.origin.x, "Start keeps its x");
    assert_eq!(after.origin.y, before.origin.y, "Start keeps its y");
}

#[gpui::test]
fn the_start_button_stays_put_when_the_issue_request_fails(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    let before = h.bounds("plan-detail-start");
    refuse(&mut h, &id, "busy");
    assert!(drawn(&mut h, "plan-detail-error=busy"), "the error shows");
    let refused = h.bounds("plan-detail-start");
    assert_eq!(refused, before, "Start stays where it was on an error");

    send_board(&mut h, dated_board(1));
    let id = one_ask(&mut h, "RT-1");
    let mut issue = dated("RT-1", "todo", 1);
    issue["labels"] = json!(["Bug"]);
    answer_detail(&mut h, &id, &issue, &json!({ "description": "Some words" }));
    assert!(drawn(&mut h, "plan-detail-meta"), "the meta line arrives");
    let after = h.bounds("plan-detail-start");
    assert_eq!(after, before, "Start stays where it was on the retry");
}

#[gpui::test]
fn a_backlog_issues_project_shows_from_the_detail(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    let mut issue = dated("RT-1", "todo", 0);
    issue["project_id"] = json!("p9");
    answer_detail(&mut h, &id, &issue, &json!({ "project_name": "Ops" }));
    assert!(drawn(&mut h, "plan-detail-meta"), "the meta line arrives");
    assert!(
        drawn(&mut h, "plan-detail-project=Ops"),
        "a project the board does not list reads its name from the detail"
    );
}

fn no_toasts(h: &mut Harness<'_>) -> bool {
    h.root(|root, _| root.toasts().is_empty())
}

fn pane_focused(h: &mut Harness<'_>, pane_id: &str) -> bool {
    let root = h.root.clone();
    h.cx.run_until_parked_with_frame();
    h.cx.update(|window, cx| root.read(cx).pane_terminal_focused(pane_id, window, cx))
}

fn active_tab(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.active_tab_id().map(str::to_owned))
}

#[gpui::test]
fn a_clicked_card_asks_once_and_a_repaint_or_the_same_board_does_not(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    assert!(drawn(&mut h, "plan-detail"));
    assert!(drawn(&mut h, "plan-detail-loading"));
    assert!(drawn(&mut h, "plan-detail-title=Title of RT-1"));
    h.advance(Duration::from_secs(120));
    send_board(&mut h, dated_board(0));
    assert!(detail_asks(&mut h).is_empty(), "one is in flight");
    let description = json!({ "description": "Some words" });
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 0), &description);
    assert!(drawn(&mut h, "plan-detail-description"));
    assert!(!drawn(&mut h, "plan-detail-loading"));
    h.advance(Duration::from_secs(120));
    send_board(&mut h, dated_board(0));
    assert!(detail_asks(&mut h).is_empty(), "nothing changed");
}

#[gpui::test]
fn an_answer_to_an_earlier_selection_is_ignored(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, first) = detail_open(cx, &dir);
    h.click_on("plan-card-RT-2");
    let second = one_ask(&mut h, "RT-2");
    let words = json!({ "description": "Some words" });
    answer_detail(&mut h, &first, &dated("RT-1", "todo", 0), &words);
    assert!(drawn(&mut h, "plan-detail-title=Title of RT-2"));
    assert!(drawn(&mut h, "plan-detail-loading"));
    refuse(&mut h, &first, "timed out");
    assert!(!drawn(&mut h, "plan-detail-error=timed out"));
    assert!(no_toasts(&mut h), "a dropped request raises nothing");
    answer_detail(&mut h, &second, &dated("RT-2", "doing", 0), &words);
    assert!(drawn(&mut h, "plan-detail-description"));
}

#[gpui::test]
fn a_refused_request_shows_its_message_and_keeps_the_held_detail(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    refuse(&mut h, &id, "no such issue");
    assert!(drawn(&mut h, "plan-detail-error=no such issue"));
    assert!(!drawn(&mut h, "plan-detail-loading"));
    assert!(no_toasts(&mut h));

    send_board(&mut h, dated_board(1));
    let id = one_ask(&mut h, "RT-1");
    let words = json!({ "description": "Some words" });
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 1), &words);
    assert!(!drawn(&mut h, "plan-detail-error=no such issue"));
    send_board(&mut h, dated_board(2));
    let id = one_ask(&mut h, "RT-1");
    refuse(&mut h, &id, "timed out");
    assert!(drawn(&mut h, "plan-detail-error=timed out"));
    assert!(drawn(&mut h, "plan-detail-description"), "still held");
    assert!(no_toasts(&mut h));
    send_board(&mut h, dated_board(2));
    assert!(detail_asks(&mut h).is_empty(), "not again for that change");
}

#[gpui::test]
fn a_board_with_a_later_change_asks_again_and_keeps_what_is_shown(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    let words = json!({ "description": "Some words" });
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 5), &words);
    send_board(&mut h, dated_board(4));
    assert!(detail_asks(&mut h).is_empty(), "the held detail is newer");
    send_board(&mut h, dated_board(6));
    let id = one_ask(&mut h, "RT-1");
    assert!(drawn(&mut h, "plan-detail-description"));
    assert!(!drawn(&mut h, "plan-detail-loading"));
    send_board(&mut h, dated_board(7));
    assert!(detail_asks(&mut h).is_empty(), "one at a time");
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 6), &words);
    one_ask(&mut h, "RT-1");
    send_board(&mut h, board(&[dated("RT-2", "doing", 0)]));
    assert!(drawn(&mut h, "plan-detail-title=Title of RT-1"), "it stays");
}

#[gpui::test]
fn a_disconnect_drops_the_request_and_the_next_board_asks_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, old) = detail_open(cx, &dir);
    h.lose_connection();
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture());
    assert!(detail_asks(&mut h).is_empty(), "no board yet");
    send_board(&mut h, dated_board(0));
    let id = one_ask(&mut h, "RT-1");
    let words = json!({ "description": "Some words" });
    answer_detail(&mut h, &old, &dated("RT-1", "todo", 0), &words);
    assert!(drawn(&mut h, "plan-detail-loading"), "the old id is gone");
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 0), &words);
    assert!(drawn(&mut h, "plan-detail-description"));
}

#[gpui::test]
fn the_selected_cards_second_click_and_the_close_button_close_the_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = detail_open(cx, &dir);
    h.click_on("plan-card-RT-1");
    assert!(!drawn(&mut h, "plan-detail"));
    assert!(detail_asks(&mut h).is_empty(), "closing asks nothing");
    h.click_on("plan-card-RT-1");
    one_ask(&mut h, "RT-1");
    h.click_on("plan-detail-close");
    assert!(!drawn(&mut h, "plan-detail"));
}

#[gpui::test]
fn escape_closes_an_open_menu_first_and_then_the_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    send_board(&mut h, yaat_without_team());
    h.click_on("plan-card-RT-1");
    h.click_on("plan-no-team");
    assert!(menu_open(&mut h));
    h.keys("escape");
    assert!(!menu_open(&mut h));
    assert!(drawn(&mut h, "plan-detail"), "the menu took that press");
    h.keys("escape");
    assert!(!drawn(&mut h, "plan-detail"));
    h.click_on("plan-card-RT-1");
    assert!(drawn(&mut h, "plan-detail"));
    h.keys("escape");
    assert!(!drawn(&mut h, "plan-detail"), "straight after a card click");
}

#[gpui::test]
fn the_panes_width_drags_clamps_and_survives_a_reload(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = detail_open(cx, &dir);
    let width = |h: &mut Harness<'_>| h.bounds("plan-detail").size.width / px(1.0);
    let near = |width: f32, wanted: f32| (width - wanted).abs() <= 3.0;
    let tab_width = h.bounds("plan-view").size.width / px(1.0);
    assert!(near(width(&mut h), 440.0), "{}", width(&mut h));
    let from = h.center("plan-detail-divider");
    h.drag(
        from,
        point(from.x + px(300.0), from.y),
        [Modifiers::none(); 2],
    );
    assert!(near(width(&mut h), 320.0), "{}", width(&mut h));
    let from = h.center("plan-detail-divider");
    h.drag(from, point(px(400.0), from.y), [Modifiers::none(); 2]);
    assert!(near(width(&mut h), tab_width / 2.0), "{}", width(&mut h));
    let from = h.center("plan-detail-divider");
    let to = h.bounds("plan-view").right() - px(500.0);
    h.drag(from, point(to, from.y), [Modifiers::none(); 2]);
    assert!(near(width(&mut h), 500.0), "{}", width(&mut h));
    let saved = saved_ui(&dir)["plan"]["detail_width"].as_f64();
    assert!(saved.is_some_and(|saved| (saved - 500.0).abs() <= 3.0));
    h.click_on("plan-pill-tulip");
    assert!(near(width(&mut h), 500.0), "a filter change keeps it");
    drop(h);

    let (mut h, _) = detail_open(cx, &dir);
    assert!(near(width(&mut h), 500.0), "{}", width(&mut h));
}

#[gpui::test]
fn a_narrow_tab_gives_the_pane_all_its_room_and_a_way_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = detail_open(cx, &dir);
    assert!(!drawn(&mut h, "plan-detail-back"));
    h.cx.simulate_resize(size(px(1100.0), px(900.0)));
    // The view measures itself as it draws, then lays out to that width.
    h.cx.run_until_parked_with_frame();
    assert!(drawn(&mut h, "plan-detail-back"));
    assert!(!drawn(&mut h, "plan-board"));
    assert!(!drawn(&mut h, "plan-detail-divider"));
    assert_eq!(h.bounds("plan-detail"), h.bounds("plan-view"));
    h.click_on("plan-detail-back");
    assert!(!drawn(&mut h, "plan-detail"));
    assert!(drawn(&mut h, "plan-board"));
}

#[gpui::test]
fn open_in_linear_opens_the_issues_address(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 0), &json!({}));
    h.click_on("plan-detail-open-linear");
    let web = "https://linear.app/acme/issue/RT-1".to_owned();
    assert_eq!(h.opened(), [Opened::Url(web.clone())]);
    h.register_linear_scheme();
    h.click_on("plan-detail-open-linear");
    let app = "linear://linear.app/acme/issue/RT-1".to_owned();
    assert_eq!(h.opened(), [Opened::Url(web), Opened::LinearApp(app)]);
}

/// The Plan tab over RT-2 with sessions `s1`, in tab `t1`, and `s2`, in no
/// tab, its pane open.
fn with_sessions<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut fixture = fixture();
    let placeless = session("s2").user_label("Fix the lexer").status("working");
    fixture.sessions.push(placeless.build());
    let mut h = Harness::with(cx, dir, &fixture);
    h.cx.simulate_resize(size(px(2000.0), px(1400.0)));
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.click_on("tab-p1");
    let mut doing = dated("RT-2", "doing", 0);
    doing["session_ids"] = json!(["ghost", "s1", "s2"]);
    send_board(&mut h, board(&[doing]));
    h.click_on("plan-card-RT-2");
    h.sent();
    h
}

#[gpui::test]
fn go_to_session_focuses_the_tab_that_shows_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = with_sessions(cx, &dir);
    assert!(!drawn(&mut h, "plan-detail-session-ghost"));
    h.click_on("plan-detail-session-s1");
    assert_eq!(active_tab(&mut h).as_deref(), Some("t1"));
    assert!(pane_focused(&mut h, "p1"));
}

#[gpui::test]
fn go_to_a_session_in_no_tab_opens_a_grid_tab_with_the_keyboard(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = with_sessions(cx, &dir);
    h.click_on("plan-detail-session-s2");
    let sent = h.sent();
    let layout: Vec<_> = sent
        .iter()
        .filter(|msg| !matches!(msg, ClientMessage::WatchPlan { .. }))
        .collect();
    assert!(
        layout.iter().any(|msg| matches!(
            msg,
            ClientMessage::CreateTab { initial_session_id: Some(id), .. } if id == "s2"
        )),
        "a new tab: {layout:?}"
    );
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p2", Some("s2"))),
    });
    assert_eq!(active_tab(&mut h).as_deref(), Some("t2"));
    assert!(pane_focused(&mut h, "p2"));
    h.click_on("tab-p1");
    assert!(plan_active(&mut h), "the Plan tab is still there");
    assert!(drawn(&mut h, "plan-detail"));
}

#[gpui::test]
fn a_row_or_an_issue_link_selects_the_issue_it_names(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    let mut issue = dated("RT-1", "blocked", 0);
    issue["parent"] = json!("RT-8");
    issue["waits_on"] = json!({ "blockers": [{ "identifier": "RT-2", "title": "Board read" }] });
    let extra = json!({
        "description": "RT-9 comes first\n\nhttps://linear.app/acme/issue/RT-7/a-slug",
        "children": [
            { "identifier": "RT-3", "title": "Wire types", "column": "done" },
            { "identifier": "RT-4", "title": "The view", "column": "todo" },
        ],
    });
    answer_detail(&mut h, &id, &issue, &extra);
    assert!(drawn(&mut h, "plan-detail-sub-issues=1 of 2 done"));
    let on_line = |h: &mut Harness<'_>, block: usize| {
        let line = h.bounds(&format!("viewer-md-block-plan-detail-description-{block}"));
        let at = point(line.left() + px(8.0), line.top() + px(8.0));
        h.click(at, Modifiers::none());
    };
    on_line(&mut h, 1);
    let web = "https://linear.app/acme/issue/RT-7/a-slug".to_owned();
    assert_eq!(h.opened(), [Opened::Url(web)], "an address opens in Linear");
    assert!(detail_asks(&mut h).is_empty(), "nothing is selected");

    on_line(&mut h, 0);
    one_ask(&mut h, "RT-9");
    assert!(drawn(&mut h, "plan-detail-loading"));
    h.click_on("plan-card-RT-1");
    let id = one_ask(&mut h, "RT-1");
    answer_detail(&mut h, &id, &issue, &extra);
    h.click_on("plan-detail-blocker-RT-2");
    one_ask(&mut h, "RT-2");
    assert!(drawn(&mut h, "plan-detail-title=Title of RT-2"));
    for link in ["plan-detail-child-RT-4", "plan-detail-parent-RT-8"] {
        h.click_on("plan-card-RT-1");
        let id = one_ask(&mut h, "RT-1");
        answer_detail(&mut h, &id, &issue, &extra);
        h.click_on(link);
        one_ask(&mut h, &link[link.len() - 4..]);
    }
}

#[gpui::test]
fn the_eleventh_comment_waits_behind_read_all_in_linear(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    let comments = |count: i64| -> Vec<Value> {
        (0..count)
            .map(|at| {
                let written = Utc::now() - TimeDelta::hours(count - at);
                json!({ "body": format!("Comment {at}"), "created_at": written })
            })
            .collect()
    };
    let issue = dated("RT-1", "todo", 0);
    answer_detail(&mut h, &id, &issue, &json!({ "comments": comments(10) }));
    assert!(drawn(&mut h, "plan-detail-comments=10"));
    assert!(!drawn(&mut h, "plan-detail-read-all"));

    send_board(&mut h, dated_board(1));
    let id = one_ask(&mut h, "RT-1");
    let issue = dated("RT-1", "todo", 1);
    answer_detail(&mut h, &id, &issue, &json!({ "comments": comments(11) }));
    assert!(drawn(&mut h, "plan-detail-comments=11"));
    assert!(
        drawn(&mut h, "plan-detail-comment-0=Unknown · 1h ago"),
        "newest first"
    );
    assert!(drawn(&mut h, "plan-detail-comment-9=Unknown · 10h ago"));
    assert!(!drawn(&mut h, "plan-detail-comment-10=Unknown · 11h ago"));
    h.click_on("plan-detail-read-all");
    let web = "https://linear.app/acme/issue/RT-1".to_owned();
    assert_eq!(h.opened(), [Opened::Url(web)]);
}

/// A board that says only why the host has none.
fn problem_board() -> PlanBoard {
    serde_json::from_value(json!({ "problem": "no_key" })).expect("a problem")
}

#[gpui::test]
fn an_issue_is_asked_for_under_a_problem_board_and_once_more_after_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = detail_open(cx, &dir);
    h.lose_connection();
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture());
    send_board(&mut h, problem_board());
    let id = one_ask(&mut h, "RT-1");
    refuse(&mut h, &id, "no Linear API key");
    assert!(drawn(&mut h, "plan-detail-error=no Linear API key"));
    assert!(!drawn(&mut h, "plan-detail-loading"));
    send_board(&mut h, problem_board());
    assert!(detail_asks(&mut h).is_empty(), "the same problem");

    send_board(&mut h, dated_board(0));
    let id = one_ask(&mut h, "RT-1");
    refuse(&mut h, &id, "timed out");
    send_board(&mut h, dated_board(0));
    assert!(detail_asks(&mut h).is_empty(), "once for the good board");

    send_board(&mut h, dated_board(1));
    let id = one_ask(&mut h, "RT-1");
    let mut issue = dated("RT-1", "blocked", 1);
    issue["waits_on"] = json!({ "blockers": [{ "identifier": "RT-2", "title": "Board read" }] });
    answer_detail(&mut h, &id, &issue, &json!({}));
    let failed = PlanBoard {
        stale: true,
        error: Some("timed out".to_owned()),
        ..PlanBoard::default()
    };
    send_board(&mut h, failed);
    h.click_on("plan-detail-blocker-RT-2");
    let id = one_ask(&mut h, "RT-2");
    send_board(&mut h, dated_board(1));
    assert!(detail_asks(&mut h).is_empty(), "one is in flight");
    refuse(&mut h, &id, "timed out");
    let id = one_ask(&mut h, "RT-2");
    answer_detail(&mut h, &id, &dated("RT-2", "doing", 0), &json!({}));
    send_board(&mut h, problem_board());
    send_board(&mut h, dated_board(1));
    assert!(detail_asks(&mut h).is_empty(), "a held detail stays");
}

#[gpui::test]
fn a_held_detail_wins_over_a_backlog_copy_and_the_board_over_both(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, asks) = backlog_open(cx, &dir);
    let copy = |state: &str, sessions: &[&str]| {
        let mut issue = dated("RT-50", "backlog", 0);
        issue["state"] = json!({ "name": state, "kind": "backlog", "color": "#bec2c8" });
        issue["session_ids"] = json!(sessions);
        issue
    };
    let backlog = json!({
        "type": "plan_backlog",
        "request_id": asks[0].1,
        "team_key": asks[0].0,
        "issues": [copy("Backlog", &[])],
        "fetched_at": Utc::now(),
        "stale": false,
    });
    h.send(serde_json::from_value(backlog).expect("a backlog answer"));
    h.click_on("plan-card-RT-50");
    let id = one_ask(&mut h, "RT-50");
    assert!(
        drawn(&mut h, "plan-detail-state=Backlog"),
        "nothing is held"
    );

    answer_detail(&mut h, &id, &copy("In Progress", &["s1"]), &json!({}));
    assert!(drawn(&mut h, "plan-detail-state=In Progress"));
    assert!(!drawn(&mut h, "plan-detail-state=Backlog"));
    assert!(drawn(&mut h, "plan-detail-session-s1"));

    send_board(&mut h, board(&[copy("In Review", &[])]));
    assert!(drawn(&mut h, "plan-detail-state=In Review"));
    assert!(!drawn(&mut h, "plan-detail-session-s1"));
}

/// [`on_plan`] over `fixture`.
fn on_plan_over<'a>(cx: &'a mut TestAppContext, dir: &TestDir, fixture: &Fixture) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, fixture);
    h.cx.simulate_resize(size(px(2000.0), px(1400.0)));
    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.click_on("tab-p1");
    h.sent();
    h
}

/// The branch and the prompt typed in the form open on `identifier`.
fn start_text(h: &mut Harness<'_>, identifier: &str) -> Option<(String, String)> {
    h.root(|root, cx| {
        let branch = root.plan_start_branch(identifier, cx)?;
        Some((branch, root.plan_start_prompt(identifier, cx)?))
    })
}

/// [`start_text`] of the form Start opens on RT-1, with `typed` after its prompt.
fn rt_1_text(typed: &str) -> (String, String) {
    let prompt = "Work on RT-1: Title of RT-1\nhttps://linear.app/acme/issue/RT-1";
    let branch = "feat/rt-1-title-of-rt-1".to_owned();
    (branch, format!("{prompt}{typed}"))
}

/// [`detail_open`] with Start clicked and nothing sent left unread.
fn start_open<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let (mut h, _) = detail_open(cx, dir);
    h.click_on("plan-detail-start");
    h.sent();
    h
}

/// Every spawn sent since the last read, in order.
fn spawns(h: &mut Harness<'_>) -> Vec<SpawnRequest> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::SpawnSession(request) => Some(request),
            _ => None,
        })
        .collect()
}

/// The one spawn a click on Start session sends.
fn started(h: &mut Harness<'_>) -> SpawnRequest {
    h.sent();
    h.click_on("plan-start-session");
    let mut sent = spawns(h);
    assert_eq!(sent.len(), 1, "one SpawnSession: {sent:?}");
    sent.remove(0)
}

/// A new worktree of `repo_id` on `branch`.
fn new_worktree(repo_id: &str, branch: &str) -> SpawnTarget {
    SpawnTarget::Single {
        repo_id: repo_id.to_owned(),
        branch_name: branch.to_owned(),
        base_branch: None,
        use_worktree: true,
        checkout_strategy: None,
        worktree_reuse: WorktreeReusePolicy::RefuseLeftover,
        existing_worktree: None,
    }
}

/// Which of Start and Answer in a session the pane draws.
fn offered(h: &mut Harness<'_>) -> [bool; 2] {
    ["plan-detail-start", "plan-detail-answer"].map(|selector| drawn(h, selector))
}

#[gpui::test]
fn start_opens_a_form_that_sends_one_spawn(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = detail_open(cx, &dir);
    assert!(!drawn(&mut h, "plan-start"));
    h.click_on("plan-detail-start");
    assert!(drawn(&mut h, "plan-start"));
    assert_eq!(
        offered(&mut h),
        [false, false],
        "not while the form is open"
    );
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("")));
    h.keys("x");
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("x")));
    assert!(spawns(&mut h).is_empty(), "nothing is sent yet");

    let request = started(&mut h);
    let (branch, prompt) = rt_1_text("x");
    assert_eq!(request.target, new_worktree("tulip", &branch));
    assert_eq!(request.initial_prompt, Some(prompt));
    assert_eq!(request.mode, SessionMode::Interactive);
    assert_eq!(request.agent.expect("an agent").agent.0, "claude");
    assert!(drawn(&mut h, "plan-start-session=Starting…"));

    h.click_on("plan-start-session");
    h.keys("ctrl-enter");
    h.click_on("plan-start-branch");
    h.keys("enter");
    assert!(spawns(&mut h).is_empty(), "one spawn at a time");
    h.click_on("plan-start-cancel");
    assert!(!drawn(&mut h, "plan-start"), "Cancel still closes it");
}

#[gpui::test]
fn an_activating_click_on_start_session_sends_no_spawn(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    h.keys("x");
    h.sent();
    h.activating_click_on("plan-start-session");
    assert!(
        spawns(&mut h).is_empty(),
        "the press that brings the window forward starts no session"
    );
    assert_eq!(
        start_text(&mut h, "RT-1"),
        Some(rt_1_text("x")),
        "the form keeps its text"
    );
    assert!(drawn(&mut h, "plan-start"), "the form stays open");
    h.click_on("plan-start-session");
    let sent = spawns(&mut h);
    assert_eq!(sent.len(), 1, "the next click starts one session: {sent:?}");
}

#[gpui::test]
fn ctrl_enter_in_the_prompt_and_enter_in_the_branch_send(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    h.keys("ctrl-enter");
    let first = spawns(&mut h);
    assert_eq!(first.len(), 1, "{first:?}");
    let id = first[0].request_id.clone().expect("an id");
    refuse(&mut h, &id, "no");
    h.click_on("plan-start-branch");
    h.keys("enter");
    assert_eq!(spawns(&mut h).len(), 1);
}

#[gpui::test]
fn the_started_session_closes_the_form_and_opens_in_a_new_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    let request_id = started(&mut h).request_id;
    h.send(DaemonMessage::SessionUpdated {
        session: session("new").in_repo("tulip").build(),
        request_id,
    });
    assert_eq!(start_text(&mut h, "RT-1"), None);
    assert!(!drawn(&mut h, "plan-start"));
    let sent = h.sent();
    assert!(
        sent.iter().any(|msg| matches!(
            msg,
            ClientMessage::CreateTab { initial_session_id: Some(id), .. } if id == "new"
        )),
        "a new tab: {sent:?}"
    );
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p2", Some("new"))),
    });
    assert_eq!(active_tab(&mut h).as_deref(), Some("t2"));
    assert!(pane_focused(&mut h, "p2"));
}

#[gpui::test]
fn a_refused_start_keeps_the_form_to_send_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    let first = started(&mut h);
    refuse(
        &mut h,
        first.request_id.as_deref().expect("an id"),
        "branch exists",
    );
    let errors = h.root(|root, _| {
        let toasts = root.toasts().iter();
        toasts
            .filter(|toast| toast.kind == ToastKind::Error)
            .map(|toast| toast.detail.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(errors, [Some("branch exists".to_owned())]);
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("")));
    h.click_on("plan-start-branch");
    h.keys("end x");
    let second = started(&mut h);
    let target = new_worktree("tulip", "feat/rt-1-title-of-rt-1x");
    assert_eq!(second.target, target);
    assert_ne!(second.request_id, first.request_id);
}

#[gpui::test]
fn a_lost_connection_frees_the_form_with_its_text(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    h.keys("x");
    started(&mut h);
    h.lose_connection();
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("x")));
    let offline = "plan-start-problem=This PC is not connected.";
    assert!(drawn(&mut h, offline));
    assert!(drawn(&mut h, "plan-start-session=Start session"));
    h.click_on("plan-start-session");
    assert!(spawns(&mut h).is_empty(), "it is disabled");

    h.reconnect_with_features(&[protocol::FEATURE_PLAN_BOARD]);
    h.load(&fixture());
    send_board(&mut h, dated_board(0));
    assert!(!drawn(&mut h, offline));
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("x")));
    let (branch, prompt) = rt_1_text("x");
    let request = started(&mut h);
    assert_eq!(request.target, new_worktree("tulip", &branch));
    assert_eq!(request.initial_prompt, Some(prompt));
}

#[gpui::test]
fn escape_closes_the_form_before_the_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    h.keys("escape");
    assert!(!drawn(&mut h, "plan-start"), "from the prompt");
    assert!(drawn(&mut h, "plan-detail"));
    h.keys("escape");
    assert!(!drawn(&mut h, "plan-detail"));

    h.click_on("plan-card-RT-1");
    h.click_on("plan-detail-start");
    h.click_on("plan-card-RT-2");
    h.click_on("plan-card-RT-1");
    h.keys("x");
    assert_eq!(
        start_text(&mut h, "RT-1"),
        Some(rt_1_text("")),
        "no field has it"
    );
    h.keys("escape");
    assert_eq!(start_text(&mut h, "RT-1"), None, "from outside the fields");
    assert!(drawn(&mut h, "plan-detail"));
    h.keys("escape");
    assert!(!drawn(&mut h, "plan-detail"));
}

#[gpui::test]
fn another_card_or_a_closed_pane_keeps_the_typed_text(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    h.keys("x");
    h.click_on("plan-card-RT-2");
    assert!(!drawn(&mut h, "plan-start"), "RT-2 has no form");
    h.keys("y");
    h.click_on("plan-card-RT-1");
    assert!(drawn(&mut h, "plan-start"));
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("x")));
    h.click_on("plan-start-prompt");
    h.click_on("plan-detail-close");
    assert!(!drawn(&mut h, "plan-start"));
    h.keys("y");
    h.click_on("plan-card-RT-1");
    assert!(drawn(&mut h, "plan-start"));
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("x")));
}

#[gpui::test]
fn the_issues_column_session_and_note_decide_the_buttons(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = on_plan(cx, &dir);
    let mut noted = dated("RT-1", "blocked", 0);
    noted["waits_on"] = json!({ "note": "Which one?\n\nA or B" });
    let mut live = dated("RT-3", "doing", 0);
    live["session_ids"] = json!(["s1"]);
    let mut gone = dated("RT-4", "doing", 0);
    gone["session_ids"] = json!(["ghost"]);
    let issues = [
        noted,
        dated("RT-2", "blocked", 0),
        live,
        gone,
        dated("RT-5", "done", 0),
    ];
    send_board(&mut h, board(&issues));
    for (id, wanted) in [
        ("RT-1", [true, true]),
        ("RT-2", [true, false]),
        ("RT-3", [false, false]),
        ("RT-4", [true, false]),
        ("RT-5", [false, false]),
    ] {
        h.click_on(&format!("plan-card-{id}"));
        assert!(drawn(&mut h, &format!("plan-detail-title=Title of {id}")));
        assert_eq!(offered(&mut h), wanted, "{id}");
    }
    h.click_on("plan-card-RT-1");
    h.click_on("plan-detail-answer");
    let prompt = "RT-1: Title of RT-1\nhttps://linear.app/acme/issue/RT-1\n\n\
        This issue waits on an answer:\n\n> Which one?\n>\n> A or B\n\nAnswer: ";
    let branch = "feat/rt-1-title-of-rt-1".to_owned();
    assert_eq!(
        start_text(&mut h, "RT-1"),
        Some((branch, prompt.to_owned()))
    );
}

#[gpui::test]
fn two_repos_on_one_team_are_chips_to_pick_from(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    assert!(!drawn(&mut h, "plan-start-repo-tulip"), "one is no choice");
    let mut both = dated_board(0);
    both.repos[1].team_key = Some("RT".to_owned());
    send_board(&mut h, both);
    assert!(drawn(&mut h, "plan-start-repo-tulip"));
    h.click_on("plan-start-repo-yaat");
    let target = new_worktree("yaat", "feat/rt-1-title-of-rt-1");
    assert_eq!(started(&mut h).target, target);
}

#[gpui::test]
fn a_folder_that_is_no_git_repo_offers_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = fixture();
    fixture.repos[0] = plain_repo("tulip", "C:/tulip");
    let mut h = on_plan_over(cx, &dir, &fixture);
    send_board(&mut h, dated_board(0));
    h.click_on("plan-card-RT-1");
    assert!(drawn(&mut h, "plan-detail-open-linear"));
    assert_eq!(offered(&mut h), [false, false]);
}

#[gpui::test]
fn a_stored_bypass_is_named_in_the_agent_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = fixture();
    let config = json!({
        "target": { "kind": "single", "repo_id": "tulip", "branch_name": "wt/old",
            "base_branch": null, "use_worktree": true },
        "mode": "interactive",
        "dangerously_skip_permissions": true,
        "agent": { "agent": "claude", "options": { "permission_mode": "bypass_permissions" } },
    });
    let config = serde_json::from_value(config).expect("spawn config fixture");
    fixture.repos[0].last_spawn_config = Some(config);
    let mut h = on_plan_over(cx, &dir, &fixture);
    send_board(&mut h, dated_board(0));
    h.click_on("plan-card-RT-1");
    h.click_on("plan-detail-start");
    assert!(drawn(
        &mut h,
        "plan-start-agent=Claude · Bypass permissions"
    ));
    assert!(started(&mut h).dangerously_skip_permissions);
}

#[gpui::test]
fn another_tab_takes_the_keyboard_from_the_prompt(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = fixture();
    fixture.tabs.push(dashboard_tab("d1"));
    let mut h = on_plan_over(cx, &dir, &fixture);
    send_board(&mut h, dated_board(0));
    h.click_on("plan-card-RT-1");
    h.click_on("plan-detail-start");
    h.click_on("tab-d1");
    h.keys("x");
    assert_eq!(
        start_text(&mut h, "RT-1"),
        Some(rt_1_text("")),
        "not the prompt"
    );

    h.click_on("tab-p1");
    h.click_on("plan-start-prompt");
    h.click_on("tab-t1");
    assert!(pane_focused(&mut h, "p1"));
}

#[gpui::test]
fn a_moved_issue_and_its_detail_keep_the_form_and_its_keyboard(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    h.click_on("plan-detail-start");
    let mut doing = dated("RT-1", "doing", 1);
    doing["session_ids"] = json!(["s1"]);
    send_board(&mut h, board(std::slice::from_ref(&doing)));
    assert!(drawn(&mut h, "plan-start"));
    h.keys("x");
    answer_detail(&mut h, &id, &doing, &json!({ "description": "Some words" }));
    h.keys("y");
    assert_eq!(start_text(&mut h, "RT-1"), Some(rt_1_text("xy")));
}

#[gpui::test]
fn the_form_fits_the_pane_at_its_least_width(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = start_open(cx, &dir);
    let mut both = dated_board(0);
    both.repos[1].team_key = Some("RT".to_owned());
    send_board(&mut h, both);
    let from = h.center("plan-detail-divider");
    let to = point(from.x + px(300.0), from.y);
    h.drag(from, to, [Modifiers::none(); 2]);
    let pane = h.bounds("plan-detail");
    let form = h.bounds("plan-start");
    assert!(pane.size.width <= px(323.0), "{pane:?}");
    assert!(form.right() <= pane.right(), "{form:?} in {pane:?}");
    for part in [
        "plan-start-repo-tulip",
        "plan-start-repo-yaat",
        "plan-start-branch",
        "plan-start-prompt",
        "plan-start-session",
        "plan-start-cancel",
    ] {
        let part = h.bounds(part);
        assert!(part.left() >= form.left(), "{part:?} in {form:?}");
        assert!(part.right() <= form.right(), "{part:?} in {form:?}");
    }
}

/// Paragraphs enough to run the detail far below a 601 px window.
fn long_description() -> Value {
    let words = "A paragraph of the issue's description, long enough to wrap in the pane.";
    json!({ "description": vec![words; 40].join("\n\n") })
}

/// The Plan tab at 984 x 601, the detail filling it, over `issue` (RT-1)
/// under a title that wraps over lines, with its card clicked and its detail
/// answered with [`long_description`].
fn narrow_detail<'a>(cx: &'a mut TestAppContext, dir: &TestDir, issue: &Value) -> Harness<'a> {
    let mut issue = issue.clone();
    issue["title"] =
        json!(["A title long enough to wrap over several lines of the pane"; 5].join(", "));
    let issue = &issue;
    let mut h = on_plan(cx, dir);
    h.send(DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_owned()],
        workspace: Some("acme".to_owned()),
        key_configured: true,
    });
    send_board(&mut h, board(std::slice::from_ref(issue)));
    h.click_on("plan-card-RT-1");
    let id = one_ask(&mut h, "RT-1");
    h.cx.simulate_resize(size(px(984.0), px(601.0)));
    answer_detail(&mut h, &id, issue, &long_description());
    assert_eq!(h.bounds("plan-detail"), h.bounds("plan-view"));
    h
}

/// Asserts Start session is painted whole inside the detail's body.
fn session_button_in_view(h: &mut Harness<'_>) {
    let body = h.bounds("plan-detail-body");
    let button = h.bounds("plan-start-session");
    assert!(
        button.bottom() <= body.bottom(),
        "{button:?} below {body:?}"
    );
    assert!(button.top() >= body.top(), "{button:?} above {body:?}");
}

#[gpui::test]
fn opening_start_scrolls_its_form_into_view(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = narrow_detail(cx, &dir, &dated("RT-1", "todo", 0));
    h.click_on("plan-detail-start");
    assert!(start_text(&mut h, "RT-1").is_some());
    session_button_in_view(&mut h);
    let form = h.bounds("plan-start");
    assert!(form.top() >= h.bounds("plan-detail-body").top(), "{form:?}");
    started(&mut h);
}

#[gpui::test]
fn opening_answer_scrolls_its_form_into_view(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut noted = dated("RT-1", "blocked", 0);
    noted["waits_on"] = json!({ "note": "Which one?\n\nA or B" });
    let mut h = narrow_detail(cx, &dir, &noted);
    h.click_on("plan-detail-answer");
    assert!(start_text(&mut h, "RT-1").is_some());
    session_button_in_view(&mut h);
    let form = h.bounds("plan-start");
    assert!(form.top() >= h.bounds("plan-detail-body").top(), "{form:?}");
    started(&mut h);
}

#[gpui::test]
fn a_visible_form_opens_without_scrolling(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    answer_detail(&mut h, &id, &dated("RT-1", "todo", 0), &long_description());
    let title = "plan-detail-title=Title of RT-1";
    let before = h.bounds(title);
    h.click_on("plan-detail-start");
    session_button_in_view(&mut h);
    assert_eq!(h.bounds(title), before);
}

#[gpui::test]
fn an_issue_that_moved_team_keeps_its_form_on_the_selected_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, id) = detail_open(cx, &dir);
    send_board(&mut h, board(&[dated("RT-2", "doing", 0)]));
    answer_detail(&mut h, &id, &dated("XX-9", "todo", 0), &json!({}));
    h.click_on("plan-detail-start");
    assert!(drawn(&mut h, "plan-start"));
    let (branch, _) = start_text(&mut h, "RT-1").expect("the form");
    assert_eq!(branch, "feat/xx-9-title-of-xx-9");
    h.click_on("tab-t1");
    h.click_on("tab-p1");
    assert!(drawn(&mut h, "plan-start"), "the keyboard left its fields");
    h.keys("escape");
    assert!(!drawn(&mut h, "plan-start"));
    assert!(drawn(&mut h, "plan-detail"), "the form took that press");

    h.click_on("plan-detail-start");
    h.keys("x");
    let typed = start_text(&mut h, "RT-1");
    assert!(
        typed
            .as_ref()
            .is_some_and(|(_, prompt)| prompt.ends_with("XX-9x"))
    );
    h.lose_connection();
    assert!(drawn(&mut h, "plan-start"));
    assert_eq!(start_text(&mut h, "RT-1"), typed);
}
