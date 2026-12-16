//! Plan specs: the Plan tab's open and focus, a refused open's toast, and
//! the line the tab draws while no board has arrived.

use crate::support;

use gpui::{TestAppContext, px, size};
use protocol::{ClientMessage, DaemonMessage, TabEntry};
use rustling_tulip_native::{RootView, ToastKind};
use serde_json::json;
use support::{Fixture, Harness, TestDir, session};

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
