//! The Costs and dispatch-spend shots and the fake daemon's spend replies.

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use gpui::{App, Window};
use protocol::DaemonMessage;
use rustling_tulip_native::RootView;
use serde_json::json;

/// The `costs` shot's Costs tab.
const COSTS_TAB: &str = "tab-costs";

/// Opens the Costs tab, as the Dashboard header's Today figure does.
pub(super) fn open_costs(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.open_or_focus_costs(window, cx));
    Ok(())
}

/// The daemon's answer to the `costs` shot's `OpenCostsTab` `id`: the new
/// tab, then the open's reply naming it.
pub(super) fn costs_opened(id: &str) -> Result<Vec<DaemonMessage>> {
    let tab = serde_json::from_value(json!({
        "id": COSTS_TAB,
        "name": "Costs",
        "content": { "kind": "costs" },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .context("the Costs tab fixture")?;
    Ok(vec![
        DaemonMessage::TabUpdated { tab },
        DaemonMessage::CostsTabOpened {
            id: id.to_owned(),
            tab_id: COSTS_TAB.to_owned(),
        },
    ])
}

/// The `costs` shot's share on the local day `back` days before today:
/// a weekly pattern, nothing before counting began 18 days ago.
fn shot_costs_spend(back: u64) -> f64 {
    const WEEK: [f64; 7] = [14.2, 9.8, 22.4, 17.1, 6.3, 0.0, 11.7];
    if back > 18 {
        return 0.0;
    }
    usize::try_from(back % 7).map_or(0.0, |day| WEEK[day])
}

/// The `costs` shot's dispatched runs' spend on the local day `back` days
/// before today: several days of the last two weeks.
fn shot_dispatch_spend(back: u64) -> f64 {
    match back {
        0 => 2.4,
        2 => 3.1,
        4 => 1.2,
        6 => 4.6,
        9 => 2.2,
        13 => 1.7,
        _ => 0.0,
    }
}

/// One `costs` shot session row.
fn shot_costs_session(
    label: &str,
    repo: Option<&str>,
    share_usd: f64,
) -> protocol::CostsSessionRow {
    protocol::CostsSessionRow {
        label: label.to_owned(),
        repo: repo.map(str::to_owned),
        share_usd,
        api_usd: share_usd * 4.3,
    }
}

/// The `costs` shot's By session lists: five sessions and Other sessions,
/// each range's figures a multiple of today's.
fn shot_costs_sessions() -> protocol::CostsSessionLists {
    let list = |scale: f64| {
        vec![
            shot_costs_session("RT-2340 Costs tab", Some("rustling-tulip"), 5.1 * scale),
            shot_costs_session("Fix the approach gate", Some("yaat"), 3.4 * scale),
            shot_costs_session("Tidy the hooks", Some("claude-config"), 2.2 * scale),
            shot_costs_session("RT-2311 phone inbox", Some("rustling-tulip"), 1.6 * scale),
            shot_costs_session("Release notes", Some("rustling-tulip"), 0.9 * scale),
            shot_costs_session("Other sessions", None, 1.0 * scale),
        ]
    };
    protocol::CostsSessionLists {
        today: list(1.0),
        week: list(6.1),
        month: list(15.3),
    }
}

/// The fake daemon's `Costs` reply to `request_id` at `now`: three
/// accounts at $200, 30 days of bars and rows with counting begun 18 days
/// ago (so All is partly counted), three repositories and the unmatched
/// row, and five sessions plus Other sessions per range.
pub(super) fn shot_costs(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    use protocol::{
        CostsAccount, CostsBar, CostsDayRow, CostsFigures, CostsRepoRow, CostsReport, CostsTile,
        CostsTiles,
    };
    let today = now.with_timezone(&chrono::Local).date_naive();
    let per_day = 600.0 / 31.0;
    let sum = |days: u64| (0..days).map(shot_costs_spend).sum::<f64>();
    let spent = |days: u64| (0..days).map(shot_dispatch_spend).sum::<f64>();
    let tile = |days: u64, subscribed: bool, partly_counted: bool| CostsTile {
        share_usd: sum(days),
        api_usd: sum(days) * 4.3,
        dispatch_usd: spent(days),
        subscriptions_usd: subscribed
            .then(|| per_day * f64::from(u32::try_from(days).unwrap_or(0))),
        partly_counted,
    };
    let figures = |days: u64, part: f64, dispatch: f64| CostsFigures {
        share_usd: sum(days) * part,
        api_usd: sum(days) * part * 4.3,
        dispatch_usd: spent(days) * dispatch,
    };
    let repo = |label: &str, matched: bool, part: f64, dispatch: f64| CostsRepoRow {
        label: label.to_owned(),
        matched,
        today: figures(1, part, dispatch),
        week: figures(7, part, dispatch),
        month: figures(30, part, dispatch),
    };
    let report = CostsReport {
        tiles: CostsTiles {
            today: tile(1, true, false),
            week: tile(7, true, false),
            month: tile(30, true, true),
            all: tile(30, false, true),
        },
        subscriptions_per_day_usd: per_day,
        bars: (0..30_u64)
            .map(|back| CostsBar {
                day: today - chrono::Days::new(back),
                share_usd: shot_costs_spend(back),
                api_usd: shot_costs_spend(back) * 4.3,
                dispatch_usd: shot_dispatch_spend(back),
            })
            .rev()
            .collect(),
        by_repository: vec![
            repo("rustling-tulip", true, 0.55, 0.5),
            repo("yaat", true, 0.25, 0.3),
            repo("claude-config", true, 0.12, 0.2),
            repo("Not matched to a repository", false, 0.08, 0.0),
        ],
        by_day: (0..30_u64)
            .map(|back| CostsDayRow {
                day: today - chrono::Days::new(back),
                share_usd: shot_costs_spend(back),
                api_usd: shot_costs_spend(back) * 4.3,
                dispatch_usd: shot_dispatch_spend(back),
                sessions: if shot_costs_spend(back) > 0.0 {
                    3 + u32::try_from(back % 4).unwrap_or(0)
                } else {
                    0
                },
            })
            .collect(),
        by_session: shot_costs_sessions(),
        accounts: ["work", "personal", "lab"]
            .into_iter()
            .map(|key| CostsAccount {
                key: key.to_owned(),
                price_usd: 200.0,
                identity: String::new(),
            })
            .collect(),
        counted: Vec::new(),
        since: Some(now - chrono::Duration::days(18)),
        dispatch_label: Some("DeepSeek".to_owned()),
    };
    DaemonMessage::Costs {
        request_id,
        report: Some(report),
    }
}
