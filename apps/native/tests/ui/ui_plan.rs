//! Plan specs: the Plan tab's open and focus, a refused open's toast, the
//! rail icon, the watch on This PC's board and whose board is kept, and what
//! the tab draws: its filters, groups, session lines, sync line and the
//! states in place of the columns.

use std::time::Duration;

use crate::support;

use chrono::{TimeDelta, Utc};
use gpui::{TestAppContext, px, size};
use protocol::{ClientMessage, DaemonMessage, PlanBoard, TabEntry};
use rustling_tulip_native::start_guard::StartMode;
use rustling_tulip_native::{RootView, ToastKind};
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
