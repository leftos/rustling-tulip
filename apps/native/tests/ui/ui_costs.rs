//! Costs specs: the Dashboard header's Today share, which opens the Costs
//! tab, and the figure it keeps without the feature; the tab's open and
//! focus; the `GetCosts` asked once and then every minute while the Costs
//! or the Dashboard tab shows, with a stale reply ignored; and the tab's
//! tiles, banner, By day and By session switches and empty states; and the
//! This PC / All hosts switch, whose round asks each host that lists costs
//! in turn and shows their sum.

use std::time::Duration;

use crate::support;

use chrono::{Local, NaiveDate, TimeZone, Utc};
use gpui::{Bounds, Pixels, TestAppContext, px, size};
use protocol::{
    ClientMessage, CostsAccount, CostsBar, CostsCounted, CostsDayRow, CostsFigures, CostsHourSpan,
    CostsRepoRow, CostsReport, CostsSessionLists, CostsSessionRow, CostsTile, CostsTiles,
    DaemonMessage, TabEntry,
};
use rustling_tulip_native::target::Target;
use rustling_tulip_native::{Connection, NetEvent};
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

/// Whether `a` and `b` share any area.
fn overlaps(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    a.left() < b.right() && b.left() < a.right() && a.top() < b.bottom() && b.top() < a.bottom()
}

#[gpui::test]
fn the_today_figure_stays_whole_beside_the_sidebar_in_a_narrow_window(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    dashboard_with_costs(&mut h, report());
    h.cx.simulate_resize(size(px(984.0), px(800.0)));
    assert!(drawn(&mut h, "dashboard-figure-costs"));
    let today = h.bounds("dashboard-figure-costs");
    let toggle = h.bounds("dashboard-view-compact");
    let need_you = h.bounds("dashboard-pill-need-you");
    assert!(
        today.size.width > px(0.0),
        "the Today figure has width: {today:?}"
    );
    assert!(
        !overlaps(today, toggle),
        "the Today figure {today:?} is drawn under the view switch {toggle:?}"
    );
    assert!(
        today.left() >= need_you.right(),
        "the Today figure {today:?} starts after the need you pill {need_you:?}"
    );
    h.sent();
    h.click_on("dashboard-figure-costs");
    assert_eq!(opens_sent(&mut h).len(), 1, "the figure asks for the tab");
}

/// This PC reports costs and a busy day's figures are known, the day
/// figures of the narrow-view toggle spec.
fn busy_day_with_costs(h: &mut Harness<'_>) {
    dashboard_with_costs(h, report());
    h.send(DaemonMessage::DashboardFacts {
        facts: Vec::new(),
        totals: protocol::DayTotals {
            cost_usd: 182.46,
            tokens: 31_400_000,
            commits: 48,
            issues_done: 12,
            releases: vec![
                protocol::ReleaseProgress {
                    name: "vNext".to_owned(),
                    done: 11,
                    total: 18,
                },
                protocol::ReleaseProgress {
                    name: "vNext+1".to_owned(),
                    done: 3,
                    total: 21,
                },
            ],
        },
        linear_synced_at: Some(Utc::now() - chrono::Duration::minutes(2)),
    });
}

/// The header parts that give way, and the Today figure that never does.
const HEADER_PARTS: [&str; 5] = [
    "dashboard-figures",
    "dashboard-figure-costs",
    "dashboard-figure-costs-api",
    "dashboard-pills",
    "dashboard-pill-need-you",
];

#[gpui::test]
fn the_header_never_draws_under_the_view_switch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    busy_day_with_costs(&mut h);
    for width in [1400.0, 1000.0, 984.0] {
        h.cx.simulate_resize(size(px(width), px(800.0)));
        assert!(drawn(&mut h, "dashboard-view-toggle"));
        let toggle = h.bounds("dashboard-view-toggle");
        for selector in HEADER_PARTS {
            assert!(drawn(&mut h, selector), "{selector} is drawn at {width}");
            let bounds = h.bounds(selector);
            assert!(
                !overlaps(bounds, toggle),
                "{selector} at {bounds:?} is under the view switch {toggle:?} at {width}"
            );
        }
        if width < 1400.0 {
            let view = h.bounds("dashboard-view");
            assert!(
                toggle.right() <= view.right(),
                "the view switch {toggle:?} ends past the view {view:?} at {width}"
            );
        }
    }
}

/// The widths of the header parts that give way, and of the Today figure.
#[derive(Clone, Copy, Debug)]
struct HeaderWidths {
    figures: Pixels,
    today: Pixels,
    api: Pixels,
    pills: Pixels,
    need_you: Pixels,
}

fn header_widths(h: &mut Harness<'_>) -> HeaderWidths {
    let [figures, today, api, pills, need_you] =
        HEADER_PARTS.map(|selector| h.bounds(selector).size.width);
    HeaderWidths {
        figures,
        today,
        api,
        pills,
        need_you,
    }
}

/// Decision 2: each part shrinks only once the part before it is gone.
fn gives_way_in_order(width: u16, natural: HeaderWidths, now: HeaderWidths) {
    let seen = format!("at {width}: {now:?}, natural {natural:?}");
    if now.api < natural.api {
        assert_eq!(
            now.figures,
            px(0.0),
            "the day figures go before the API-equiv {seen}"
        );
    }
    if now.pills < natural.pills {
        assert_eq!(
            now.api,
            px(0.0),
            "the API-equiv goes before the count pills {seen}"
        );
    }
    if now.need_you < natural.need_you {
        assert_eq!(
            now.pills,
            px(0.0),
            "the count pills go before need you {seen}"
        );
    }
}

/// Decision 1: the Today figure keeps its natural width, left of the switch.
fn today_stays_whole(h: &mut Harness<'_>, width: u16, natural: Pixels) {
    let today = h.bounds("dashboard-figure-costs");
    let toggle = h.bounds("dashboard-view-toggle");
    assert_eq!(
        today.size.width, natural,
        "the Today figure {today:?} is whole at {width}"
    );
    assert!(
        today.right() <= toggle.left(),
        "the Today figure {today:?} ends past the view switch {toggle:?} at {width}"
    );
}

/// The narrowest window the give-way sweep tries before it gives up.
const SWEEP_FLOOR: u16 = 200;

#[gpui::test]
fn the_header_gives_way_figures_then_api_equiv_then_pills(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, Vec::new());
    busy_day_with_costs(&mut h);
    h.cx.simulate_resize(size(px(2000.0), px(800.0)));
    let natural = header_widths(&mut h);
    for width in (SWEEP_FLOOR..=1400).rev().step_by(20) {
        h.cx.simulate_resize(size(px(f32::from(width)), px(800.0)));
        let now = header_widths(&mut h);
        gives_way_in_order(width, natural, now);
        if now.need_you < natural.need_you {
            return;
        }
        today_stays_whole(&mut h, width, natural.today);
    }
    unreachable!("the need you pill never gave way down to {SWEEP_FLOOR}: {natural:?}");
}

/// The tailnet hosts the All hosts specs connect beside This PC.
fn remote() -> Target {
    Target::tailnet("box.tail1234.ts.net", None)
}

fn cask() -> Target {
    Target::tailnet("cask.tail1234.ts.net", None)
}

fn counted(identity: &str) -> CostsCounted {
    CostsCounted {
        identity: identity.to_owned(),
        subscription: true,
        spans: vec![CostsHourSpan {
            first: "2026-11-30T10:00:00Z".to_owned(),
            last: "2026-11-30T12:00:00Z".to_owned(),
        }],
    }
}

/// Each of `remotes` connects listing costs, then the Costs tab `c1`
/// shows This PC's `report()`; what the remotes were sent is drained.
fn costs_on_hosts(h: &mut Harness<'_>, remotes: &[Target]) {
    for target in remotes {
        h.host(target)
            .connect_with_features(&[protocol::FEATURE_COSTS]);
    }
    costs_shown(h, report());
    for target in remotes {
        h.host(target).sent();
    }
}

/// The id and skip of each `GetCosts` `target` was sent since the last
/// read.
fn remote_costs(h: &mut Harness<'_>, target: &Target) -> Vec<(Option<String>, Vec<CostsCounted>)> {
    h.host(target)
        .sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GetCosts { request_id, skip } => Some((request_id, skip)),
            _ => None,
        })
        .collect()
}

/// The id of the one `GetCosts` `target` was sent since the last read.
fn one_remote_costs(h: &mut Harness<'_>, target: &Target) -> String {
    let sent = remote_costs(h, target);
    assert!(
        matches!(sent.as_slice(), [(Some(_), _)]),
        "one GetCosts with an id: {sent:?}"
    );
    sent.into_iter().find_map(|(id, _)| id).expect("an id")
}

fn answer_remote(h: &mut Harness<'_>, target: &Target, id: String, report: Option<CostsReport>) {
    h.host(target).send(DaemonMessage::Costs {
        request_id: Some(id),
        report,
    });
}

/// All hosts is switched on and This PC answers its step with `report()`
/// counting identity `a`.
fn all_hosts_after_this_pc(h: &mut Harness<'_>) {
    h.click_on("costs-scope-all");
    let id = one_costs(h);
    let mut local = report();
    local.counted = vec![counted("a")];
    answer(h, id, Some(local));
}

fn not_counted(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.costs_not_counted_text())
}

fn first_tile(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.costs_tile_texts()).into_iter().next()
}

#[gpui::test]
fn the_scope_switch_shows_only_with_two_costs_hosts(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_shown(&mut h, report());
    assert!(!drawn(&mut h, "costs-scope-all"), "This PC alone");
    h.host(&remote()).connect();
    assert!(
        !drawn(&mut h, "costs-scope-all"),
        "a second host without the feature"
    );
    h.host(&remote())
        .connect_with_features(&[protocol::FEATURE_COSTS]);
    assert!(drawn(&mut h, "costs-scope-this-pc"));
    assert!(drawn(&mut h, "costs-scope-all"));
}

#[gpui::test]
fn all_hosts_asks_this_pc_then_the_remote_with_its_counted_as_skip(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote()]);
    h.click_on("costs-scope-all");
    let id = one_costs(&mut h);
    assert_eq!(
        remote_costs(&mut h, &remote()),
        [],
        "the remote waits for This PC"
    );
    let mut local = report();
    local.counted = vec![counted("a")];
    answer(&mut h, id, Some(local));
    let asked = remote_costs(&mut h, &remote());
    assert!(
        matches!(asked.as_slice(), [(Some(_), skip)] if *skip == [counted("a")]),
        "the remote skips what This PC counted: {asked:?}"
    );
}

#[gpui::test]
fn all_hosts_shows_the_sum_once_both_answer(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote()]);
    all_hosts_after_this_pc(&mut h);
    let id = one_remote_costs(&mut h, &remote());
    assert_eq!(
        h.root(|root, _| root.costs_body_text()),
        Some("Loading costs…"),
        "no sum before the round ends"
    );
    answer_remote(&mut h, &remote(), id, Some(report()));
    assert_eq!(h.root(|root, _| root.costs_body_text()), None);
    assert_eq!(
        first_tile(&mut h).as_deref(),
        Some("Today | $19.00 | share $19.00 | API $57.00 | 50% of the subscriptions' day ($38)")
    );
    assert_eq!(not_counted(&mut h), None, "both hosts counted");
    assert!(drawn(&mut h, "costs-tile-today"));
}

#[gpui::test]
fn a_remote_that_drops_mid_round_is_named_went_offline(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote(), cask()]);
    all_hosts_after_this_pc(&mut h);
    let to_box = remote_costs(&mut h, &remote());
    let to_cask = remote_costs(&mut h, &cask());
    let (dropped, name, other) = if to_box.is_empty() {
        (cask(), "cask", remote())
    } else {
        (remote(), "box", cask())
    };
    assert_eq!(
        to_box.len() + to_cask.len(),
        1,
        "one remote is asked at a time: {to_box:?} {to_cask:?}"
    );

    let mut conn = Connection::for_target(dropped.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    conn.on_welcome(support::PROTOCOL, support::daemon_features(), None);
    let _ = conn.on_closed("socket closed".to_owned());
    h.host(&dropped).event(NetEvent::State(conn));

    let id = one_remote_costs(&mut h, &other);
    answer_remote(&mut h, &other, id, Some(report()));
    assert_eq!(
        not_counted(&mut h),
        Some(format!("Not counted: {name} (went offline)"))
    );
    assert!(drawn(&mut h, "costs-not-counted"));
    assert_eq!(
        first_tile(&mut h).as_deref(),
        Some("Today | $19.00 | share $19.00 | API $57.00 | 50% of the subscriptions' day ($38)")
    );
}

#[gpui::test]
fn flipping_back_to_this_pc_sends_nothing_more(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote()]);
    all_hosts_after_this_pc(&mut h);
    let id = one_remote_costs(&mut h, &remote());
    h.click_on("costs-scope-this-pc");
    answer_remote(&mut h, &remote(), id, Some(report()));
    h.advance(Duration::from_secs(60));
    assert_eq!(
        remote_costs(&mut h, &remote()),
        [],
        "the remote is not asked again"
    );
    let id = one_costs(&mut h);
    answer(&mut h, id, Some(report()));
    assert_eq!(
        first_tile(&mut h).as_deref(),
        Some("Today | $9.50 | share $9.50 | API $28.50 | 50% of the subscriptions' day ($19)"),
        "This PC's figures"
    );
    assert_eq!(not_counted(&mut h), None);
}

#[gpui::test]
fn a_refresh_during_a_round_starts_no_second_round(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote()]);
    all_hosts_after_this_pc(&mut h);
    one_remote_costs(&mut h, &remote());
    h.advance(Duration::from_secs(60));
    assert_eq!(costs_sent(&mut h), [], "This PC is not asked mid-round");
    assert_eq!(remote_costs(&mut h, &remote()), [], "nor the remote again");
    h.advance(Duration::from_secs(60));
    assert_eq!(costs_sent(&mut h), []);
    assert_eq!(
        not_counted(&mut h),
        Some("Not counted: box (did not answer)".to_owned()),
        "the second tick gives up on the remote"
    );
    h.advance(Duration::from_secs(60));
    one_costs(&mut h);
}

#[gpui::test]
fn the_dashboard_figure_stays_this_pcs_with_all_hosts_on(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote()]);
    all_hosts_after_this_pc(&mut h);
    let id = one_remote_costs(&mut h, &remote());
    let mut theirs = report();
    theirs.tiles.today = tile(3.0, Some(19.0));
    answer_remote(&mut h, &remote(), id, Some(theirs));
    assert_eq!(
        first_tile(&mut h).as_deref(),
        Some("Today | $12.50 | share $12.50 | API $37.50 | 33% of the subscriptions' day ($38)")
    );
    assert_eq!(
        h.root(|root, _| root.dashboard_costs_figure()),
        Some(("$9.50".to_owned(), "$28.50".to_owned())),
        "the header keeps This PC's share"
    );
    assert!(h.root(|root, _| root.costs_report_known()));
}

#[gpui::test]
fn the_scope_switch_hides_while_this_pc_lists_no_costs(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    for target in [remote(), cask()] {
        h.host(&target)
            .connect_with_features(&[protocol::FEATURE_COSTS]);
        h.host(&target).sent();
    }
    h.click_on("tab-c1");
    assert!(
        !drawn(&mut h, "costs-scope-all"),
        "two remotes list costs, This PC does not"
    );
    h.advance(Duration::from_secs(120));
    assert_eq!(remote_costs(&mut h, &remote()), []);
    assert_eq!(remote_costs(&mut h, &cask()), []);
    assert_eq!(costs_sent(&mut h), [], "This PC is not asked either");
    assert_eq!(
        h.root(|root, _| root.costs_body_text()),
        Some("This host's daemon does not report costs.")
    );
}

#[gpui::test]
fn the_dashboard_alone_sends_no_round(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = harness(cx, &dir, vec![costs_tab("c1")]);
    costs_on_hosts(&mut h, &[remote()]);
    all_hosts_after_this_pc(&mut h);
    let id = one_remote_costs(&mut h, &remote());
    answer_remote(&mut h, &remote(), id, Some(report()));

    h.click_on("tab-d1");
    h.advance(Duration::from_secs(60));
    assert_eq!(
        remote_costs(&mut h, &remote()),
        [],
        "the Dashboard alone asks no remote"
    );
    let id = one_costs(&mut h);
    answer(&mut h, id, Some(report()));
    h.advance(Duration::from_secs(60));
    assert_eq!(remote_costs(&mut h, &remote()), []);
    let id = one_costs(&mut h);
    answer(&mut h, id, Some(report()));

    h.click_on("tab-c1");
    let id = one_costs(&mut h);
    assert_eq!(
        remote_costs(&mut h, &remote()),
        [],
        "back on Costs, the round starts at This PC"
    );
    answer(&mut h, id, Some(report()));
    one_remote_costs(&mut h, &remote());
}
