//! Plan specs: the Plan tab's open and focus, a refused open's toast, the
//! rail icon, the watch on This PC's board and whose board is kept, and what
//! the tab draws: its filters, groups, session lines, sync line and the
//! states in place of the columns.

use std::time::Duration;

use crate::support;

use chrono::{TimeDelta, Utc};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
use protocol::{ClientMessage, DaemonMessage, PlanBoard, TabEntry};
use rustling_tulip_native::start_guard::StartMode;
use rustling_tulip_native::target::HostKey;
use rustling_tulip_native::{PopoutKey, RootView, ToastKind};
use serde_json::{Value, json};
use support::{
    Fixture, Harness, TestDir, repo, saved_remote, saved_remote_over, saved_ui, seed_ui, session,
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
    popout.run_until_parked();
    let button = popout
        .debug_bounds("exited-new-session-p1")
        .expect("the pop-out offers a new session");
    popout.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::none());
    h.cx.run_until_parked();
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
