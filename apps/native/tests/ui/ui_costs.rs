//! Costs specs: the Dashboard header's Today share, which opens the Costs
//! tab, and the figure it keeps without the feature; the tab's open and
//! focus; the `GetCosts` asked once and then every minute while the Costs
//! or the Dashboard tab shows, with a stale reply ignored; and the tab's
//! tiles, banner, By day and By session switches and empty states.

use std::time::Duration;

use crate::support;

use chrono::{Local, NaiveDate, TimeZone, Utc};
use gpui::{TestAppContext, px, size};
use protocol::{
    ClientMessage, CostsAccount, CostsBar, CostsDayRow, CostsFigures, CostsRepoRow, CostsReport,
    CostsSessionLists, CostsSessionRow, CostsTile, CostsTiles, DaemonMessage, TabEntry,
};
use serde_json::json;
use support::{Fixture, Harness, TestDir, session};

/// A field-less tab of `kind` named `name`.
fn special_tab(id: &str, name: &str, kind: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "content": { "kind": kind },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("tab fixture")
}

fn costs_tab(id: &str) -> TabEntry {
    special_tab(id, "Costs", "costs")
}

/// Session `s1` in tab `t1`, then a Dashboard tab `d1`, then `extra`.
fn fixture(extra: Vec<TabEntry>) -> Fixture {
    let mut fixture = Fixture::single(session("s1").build());
    fixture
        .tabs
        .push(special_tab("d1", "Dashboard", "dashboard"));
    fixture.tabs.extend(extra);
    fixture
}

fn harness<'a>(cx: &'a mut TestAppContext, dir: &TestDir, extra: Vec<TabEntry>) -> Harness<'a> {
    let h = Harness::with(cx, dir, &fixture(extra));
    h.cx.simulate_resize(size(px(2000.0), px(1200.0)));
    h
}

fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= px(0.0)
}

fn tile(share_usd: f64, subscriptions_usd: Option<f64>) -> CostsTile {
    CostsTile {
        share_usd,
        api_usd: share_usd * 3.0,
        dispatch_usd: 0.0,
        subscriptions_usd,
        partly_counted: false,
    }
}

fn figures(share_usd: f64) -> CostsFigures {
    CostsFigures {
        share_usd,
        api_usd: share_usd * 2.0,
        dispatch_usd: 0.0,
    }
}

fn session_row(label: &str, share_usd: f64) -> CostsSessionRow {
    CostsSessionRow {
        label: label.to_owned(),
        repo: Some("tulip".to_owned()),
        share_usd,
        api_usd: share_usd * 4.0,
    }
}

fn local_today() -> NaiveDate {
    Local::now().date_naive()
}

/// A report: Today $9.50 of a $19 day, 30 bars and days, one repo, and a
/// session list per range.
fn report() -> CostsReport {
    let today = local_today();
    let bars = (0..30_u64)
        .map(|back| CostsBar {
            day: today - chrono::Days::new(29 - back),
            share_usd: 2.0,
            api_usd: 5.0,
            dispatch_usd: 0.0,
        })
        .collect();
    let by_day = (0..30_u64)
        .map(|back| CostsDayRow {
            day: today - chrono::Days::new(back),
            share_usd: 1.5,
            api_usd: 6.0,
            dispatch_usd: 0.0,
            sessions: 3,
        })
        .collect();
    CostsReport {
        tiles: CostsTiles {
            today: tile(9.5, Some(19.0)),
            week: tile(67.5, Some(135.0)),
            month: tile(290.5, Some(581.0)),
            all: tile(400.0, None),
        },
        subscriptions_per_day_usd: 19.0,
        bars,
        by_repository: vec![CostsRepoRow {
            label: "tulip".to_owned(),
            matched: true,
            today: figures(4.0),
            week: figures(20.0),
            month: figures(80.0),
        }],
        by_day,
        by_session: CostsSessionLists {
            today: vec![session_row("today one", 3.0)],
            week: vec![session_row("week one", 12.0), session_row("week two", 1.0)],
            month: vec![session_row("month one", 40.0)],
        },
        accounts: vec![CostsAccount {
            key: "a".to_owned(),
            price_usd: 200.0,
            identity: String::new(),
        }],
        counted: Vec::new(),
        since: None,
        dispatch_label: None,
    }
}

/// `report()` with dispatched runs' spend at "Provider": $2.50 today, $4
/// over 7 and 30 days, all of it in tulip, and today's bar and day.
fn spent_report() -> CostsReport {
    let mut report = report();
    report.dispatch_label = Some("Provider".to_owned());
    report.tiles.today.dispatch_usd = 2.5;
    report.tiles.week.dispatch_usd = 4.0;
    report.tiles.month.dispatch_usd = 4.0;
    report.tiles.all.dispatch_usd = 4.0;
    if let Some(bar) = report.bars.last_mut() {
        bar.dispatch_usd = 2.5;
    }
    report.by_day[0].dispatch_usd = 2.5;
    report.by_repository[0].today.dispatch_usd = 2.5;
    report.by_repository[0].week.dispatch_usd = 4.0;
    report.by_repository[0].month.dispatch_usd = 4.0;
    report
}

/// The request ids of the `GetCosts` the client sent since the last read.
fn costs_sent(h: &mut Harness<'_>) -> Vec<Option<String>> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GetCosts { request_id, .. } => Some(request_id),
            _ => None,
        })
        .collect()
}

/// The id of the one `GetCosts` the client sent since the last read.
fn one_costs(h: &mut Harness<'_>) -> String {
    let sent = costs_sent(h);
    assert!(
        matches!(sent.as_slice(), [Some(_)]),
        "one GetCosts with an id: {sent:?}"
    );
    sent.into_iter().flatten().next().expect("an id")
}

fn answer(h: &mut Harness<'_>, id: String, report: Option<CostsReport>) {
    h.send(DaemonMessage::Costs {
        request_id: Some(id),
        report,
    });
}

/// The ids of the `OpenCostsTab`s the client sent since the last read.
fn opens_sent(h: &mut Harness<'_>) -> Vec<String> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenCostsTab { id } => Some(id),
            _ => None,
        })
        .collect()
}

/// The day's figures the Dashboard header draws: $1.50 API-equiv.
fn day_totals(h: &mut Harness<'_>) {
    h.send(DaemonMessage::DashboardFacts {
        facts: Vec::new(),
        totals: protocol::DayTotals {
            cost_usd: 1.5,
            tokens: 1_000,
            ..protocol::DayTotals::default()
        },
        linear_synced_at: None,
    });
}

/// This PC lists the costs feature, the Dashboard shows, its `GetCosts`
/// is answered with `report` and the day's figures are known.
fn dashboard_with_costs(h: &mut Harness<'_>, report: CostsReport) {
    h.reconnect_with_features(&[protocol::FEATURE_COSTS]);
    h.sent();
    h.click_on("tab-d1");
    let id = one_costs(h);
    answer(h, id, Some(report));
    day_totals(h);
}

/// This PC lists the costs feature and the Costs tab `c1` shows with
/// `report`.
fn costs_shown(h: &mut Harness<'_>, report: CostsReport) {
    h.reconnect_with_features(&[protocol::FEATURE_COSTS]);
    h.sent();
    h.click_on("tab-c1");
    let id = one_costs(h);
    answer(h, id, Some(report));
}

fn costs_active(h: &mut Harness<'_>) -> bool {
    h.root(|root, _| root.costs_active())
}

#[gpui::test]
fn opening_costs_sends_open_costs_tab_and_focuses_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    dashboard_with_costs(&mut h, report());
    h.sent();
    h.click_on("dashboard-figure-costs");
    let sent = opens_sent(&mut h);
    let [id] = sent.as_slice() else {
        unreachable!("one OpenCostsTab: {sent:?}");
    };

    h.send(DaemonMessage::CostsTabOpened {
        id: id.clone(),
        tab_id: "c1".to_owned(),
    });
    assert!(!costs_active(&mut h), "c1 is not listed yet");
    h.send(DaemonMessage::TabUpdated {
        tab: costs_tab("c1"),
    });
    assert!(costs_active(&mut h), "the opened tab is focused");
    assert!(drawn(&mut h, "costs-view"));
}

#[gpui::test]
fn a_second_open_focuses_the_existing_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    dashboard_with_costs(&mut h, report());
    h.sent();
    h.click_on("dashboard-figure-costs");
    assert!(opens_sent(&mut h).is_empty(), "the listed tab is focused");
    assert!(costs_active(&mut h));
}

#[gpui::test]
fn the_costs_tab_asks_for_costs_once_then_every_minute(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    h.reconnect_with_features(&[protocol::FEATURE_COSTS]);
    assert_eq!(costs_sent(&mut h), [], "not while neither tab shows");
    h.click_on("tab-c1");
    let id = one_costs(&mut h);
    h.click_on("tab-c1");
    assert_eq!(costs_sent(&mut h), [], "one request per show");

    h.advance(Duration::from_secs(60));
    assert_eq!(costs_sent(&mut h), [], "not while one is unanswered");
    answer(&mut h, id, Some(report()));
    h.advance(Duration::from_secs(59));
    assert_eq!(costs_sent(&mut h), [], "not before the minute");
    h.advance(Duration::from_secs(1));
    let id = one_costs(&mut h);
    answer(&mut h, id, Some(report()));

    h.click_on("tab-t1");
    h.advance(Duration::from_secs(120));
    assert_eq!(costs_sent(&mut h), [], "a grid tab asks for nothing");
}

#[gpui::test]
fn a_stale_reply_is_ignored(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    h.reconnect_with_features(&[protocol::FEATURE_COSTS]);
    h.click_on("tab-c1");
    let id = one_costs(&mut h);
    answer(&mut h, "stale".to_owned(), Some(report()));
    assert_eq!(
        h.root(|root, _| root.costs_body_text()),
        Some("Loading costs…"),
        "a reply to another request is not kept"
    );
    answer(&mut h, id, Some(report()));
    assert_eq!(h.root(|root, _| root.costs_body_text()), None);
}

#[gpui::test]
fn the_tiles_show_share_api_and_subscriptions(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_shown(&mut h, report());
    assert_eq!(
        h.root(|root, _| root.costs_tile_texts()),
        [
            "Today | $9.50 | share $9.50 | API $28.50 | 50% of the subscriptions' day ($19)",
            "7 days | $67.50 | share $67.50 | API $202.50 | 50% of the subscriptions' week ($135)",
            "30 days | $290.50 | share $290.50 | API $871.50 | 50% of the subscriptions' 30 days ($581)",
            "All | $400.00 | share $400.00 | API $1200.00 | ",
        ]
    );
    for selector in [
        "costs-tile-today",
        "costs-tile-week",
        "costs-tile-month",
        "costs-tile-all",
        "costs-chart",
        "costs-by-repo",
        "costs-by-day",
        "costs-by-session",
    ] {
        assert!(drawn(&mut h, selector), "{selector} is drawn");
    }
    assert!(!drawn(&mut h, "costs-partly"), "nothing is partly counted");
}

#[gpui::test]
fn the_tiles_add_dispatch_spend_to_the_share(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_shown(&mut h, spent_report());
    assert_eq!(
        h.root(|root, _| root.costs_tile_texts()),
        [
            "Today | $12.00 | share $9.50 | Provider $2.50 | API $28.50 | 50% of the subscriptions' day ($19)",
            "7 days | $71.50 | share $67.50 | Provider $4.00 | API $202.50 | 50% of the subscriptions' week ($135)",
            "30 days | $294.50 | share $290.50 | Provider $4.00 | API $871.50 | 50% of the subscriptions' 30 days ($581)",
            "All | $404.00 | share $400.00 | Provider $4.00 | API $1200.00 | ",
        ]
    );
    assert_eq!(
        h.root(|root, _| root.dashboard_costs_figure()),
        Some(("$9.50".to_owned(), "$28.50".to_owned())),
        "the header's Today stays the share"
    );
}

#[gpui::test]
fn the_dispatch_column_shows_only_with_spend(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    let heads = |h: &mut Harness<'_>| {
        let repo = h.root(|root, _| root.costs_repo_heads());
        let day = h.root(|root, _| root.costs_day_heads());
        [repo.join(" | "), day.join(" | ")]
    };
    let plain = [
        "Today | 7 d | 30 d".to_owned(),
        "Share | API | Sessions".to_owned(),
    ];
    costs_shown(&mut h, report());
    assert_eq!(heads(&mut h), plain, "no label");

    let mut unspent = report();
    unspent.dispatch_label = Some("Provider".to_owned());
    h.advance(Duration::from_secs(60));
    let id = one_costs(&mut h);
    answer(&mut h, id, Some(unspent));
    assert_eq!(heads(&mut h), plain, "a label with no spend");

    h.advance(Duration::from_secs(60));
    let id = one_costs(&mut h);
    answer(&mut h, id, Some(spent_report()));
    assert_eq!(
        heads(&mut h),
        [
            "Today | 7 d | 30 d | Provider 30 d".to_owned(),
            "Share | Provider | Total | API | Sessions".to_owned(),
        ],
        "a label with spend"
    );
    assert!(drawn(&mut h, "costs-by-repo"));
    assert!(drawn(&mut h, "costs-by-day"));
}

#[gpui::test]
fn the_partly_counted_banner_shows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    let since = Utc
        .with_ymd_and_hms(2026, 9, 12, 10, 30, 0)
        .single()
        .expect("a time");
    let mut report = report();
    report.since = Some(since);
    report.tiles.all.partly_counted = true;
    costs_shown(&mut h, report);
    let began = since.with_timezone(&Local).format("%-d %b %H:%M");
    assert_eq!(
        h.root(|root, _| root.costs_banner_text()),
        Some(format!(
            "Counting began {began}; spend before then is missing."
        ))
    );
    assert!(drawn(&mut h, "costs-partly"));
}

#[gpui::test]
fn show_30_days_toggles_the_by_day_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_shown(&mut h, report());
    let labels = h.root(|root, _| root.costs_day_labels());
    assert_eq!(labels.len(), 7, "{labels:?}");
    assert_eq!(labels[0], "Today");
    h.click_on("costs-by-day-more");
    assert_eq!(h.root(|root, _| root.costs_day_labels()).len(), 30);
    h.click_on("costs-by-day-more");
    assert_eq!(h.root(|root, _| root.costs_day_labels()).len(), 7);
}

#[gpui::test]
fn the_session_switch_changes_the_list(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_shown(&mut h, report());
    let labels = |h: &mut Harness<'_>| h.root(|root, _| root.costs_session_labels());
    assert_eq!(labels(&mut h), ["today one"], "Today by default");
    h.click_on("costs-session-week");
    assert_eq!(labels(&mut h), ["week one", "week two"]);
    h.click_on("costs-session-month");
    assert_eq!(labels(&mut h), ["month one"]);
    h.click_on("costs-session-today");
    assert_eq!(labels(&mut h), ["today one"]);
}

#[gpui::test]
fn a_host_without_costs_shows_the_no_costs_text(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    h.click_on("tab-c1");
    assert_eq!(
        costs_sent(&mut h),
        [],
        "a daemon without the feature is not asked"
    );
    assert_eq!(
        h.root(|root, _| root.costs_body_text()),
        Some("This host's daemon does not report costs.")
    );
    assert!(drawn(&mut h, "costs-empty"));

    h.reconnect_with_features(&[protocol::FEATURE_COSTS]);
    let id = one_costs(&mut h);
    assert_eq!(
        h.root(|root, _| root.costs_body_text()),
        Some("Loading costs…")
    );
    answer(&mut h, id, None);
    assert_eq!(
        h.root(|root, _| root.costs_body_text()),
        Some("This host keeps no costs.")
    );
}

#[gpui::test]
fn the_dashboard_header_shows_the_share_and_opens_costs(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    dashboard_with_costs(&mut h, report());
    assert_eq!(
        h.root(|root, _| root.dashboard_costs_figure()),
        Some(("$9.50".to_owned(), "$28.50".to_owned()))
    );
    assert!(drawn(&mut h, "dashboard-figure-costs"));
    h.sent();
    h.click_on("dashboard-figure-costs");
    assert_eq!(opens_sent(&mut h).len(), 1, "the figure asks for the tab");
}

#[gpui::test]
fn without_costs_the_header_keeps_api_equiv(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    h.sent();
    h.click_on("tab-d1");
    day_totals(&mut h);
    assert_eq!(
        costs_sent(&mut h),
        [],
        "a daemon without the feature is not asked"
    );
    assert_eq!(h.root(|root, _| root.dashboard_costs_figure()), None);
    let figures = h
        .root(|root, _| root.dashboard_figures())
        .expect("the day's figures are known");
    assert_eq!(figures.cost, "$1.50");
    assert!(drawn(&mut h, "dashboard-figures"));
    assert!(!drawn(&mut h, "dashboard-figure-costs"));
}
