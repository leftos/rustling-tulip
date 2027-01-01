//! The Claude accounts shots and their saved-account fixtures.

use chrono::{DateTime, Utc};
use protocol::DaemonMessage;

/// The fake daemon's accounts at `now`, the mock's five: main in use, ops
/// and lab ready (lab's five-hour window near its limit), spare out of
/// rotation and fetched long ago, client signed out. Extra usage: main's
/// capped, ops' uncapped, lab's at its limit, spare's off; main and lab
/// hold prepaid credits, main reloading them and allowed to spend them.
/// Sign-ins near their end: main's (in use) in two days, ops' in five, whose
/// row the rows shot presses, and lab's tomorrow.
pub(super) fn shot_accounts(now: DateTime<Utc>, request_id: Option<String>) -> DaemonMessage {
    let window = |pct: f64, resets_in_minutes: Option<i64>| protocol::AccountUsageWindow {
        pct,
        resets_at: resets_in_minutes.map(|minutes| now + chrono::Duration::minutes(minutes)),
    };
    let extra = |used: f64, limit: Option<f64>| protocol::AccountExtraUsage {
        enabled: true,
        user_disabled: false,
        spend_limit_reached: false,
        limit,
        used: Some(used),
        currency: Some("USD".to_owned()),
        resets_at: Some(now + chrono::Duration::days(15)),
    };
    let prepaid = |amount_minor: i64, auto_reload: bool| protocol::AccountPrepaid {
        amount_minor,
        exponent: 2,
        currency: Some("USD".to_owned()),
        auto_reload: Some(auto_reload),
        fetched_at: Some(now - chrono::Duration::seconds(12)),
    };
    let account = |number: u32, alias: &str, five: f64, seven: f64| protocol::AccountSnapshot {
        number,
        email: format!("{alias}@example.com"),
        alias: Some(alias.to_owned()),
        organization_name: None,
        kind: protocol::AccountKind::Oauth,
        active: false,
        disabled: false,
        status: protocol::AccountUsageStatus::Ok,
        five_hour: Some(window(five, Some(140))),
        seven_day: Some(window(seven, Some(60 * 45))),
        model_limits: Vec::new(),
        extra_usage: None,
        prepaid: None,
        may_spend_credits: false,
        sign_in_ends_at: None,
        fetched_at: Some(now - chrono::Duration::seconds(12)),
        error: None,
    };
    let main = protocol::AccountSnapshot {
        active: true,
        model_limits: vec![protocol::AccountModelLimit {
            model: "Fable".to_owned(),
            pct: 37.0,
            resets_at: Some(now + chrono::Duration::minutes(60 * 45)),
        }],
        extra_usage: Some(extra(12.4, Some(50.0))),
        prepaid: Some(prepaid(102_003, true)),
        may_spend_credits: true,
        sign_in_ends_at: Some(now + chrono::Duration::days(2)),
        ..account(1, "main", 34.0, 41.0)
    };
    let ops = protocol::AccountSnapshot {
        extra_usage: Some(extra(1_284.5, None)),
        sign_in_ends_at: Some(now + chrono::Duration::days(5)),
        ..account(2, "ops", 12.0, 28.0)
    };
    let lab = protocol::AccountSnapshot {
        five_hour: Some(window(86.0, Some(55))),
        extra_usage: Some(protocol::AccountExtraUsage {
            spend_limit_reached: true,
            ..extra(20.0, Some(20.0))
        }),
        prepaid: Some(prepaid(0, false)),
        sign_in_ends_at: Some(now + chrono::Duration::days(1)),
        ..account(3, "lab", 86.0, 63.0)
    };
    let spare = protocol::AccountSnapshot {
        disabled: true,
        five_hour: Some(window(3.0, None)),
        fetched_at: Some(now - chrono::Duration::minutes(42)),
        extra_usage: Some(protocol::AccountExtraUsage {
            enabled: false,
            ..extra(0.0, None)
        }),
        ..account(4, "spare", 3.0, 9.0)
    };
    let client = protocol::AccountSnapshot {
        status: protocol::AccountUsageStatus::ReloginRequired,
        ..account(5, "client", 0.0, 0.0)
    };
    DaemonMessage::Accounts {
        accounts: vec![main, ops, lab, spare, client],
        auto: Some(shot_auto(now)),
        request_id,
    }
}

/// The fake daemon's auto-switch engine at `now`, running on the stock
/// rules with a fleet verdict that runs dry in two days.
fn shot_auto(now: DateTime<Utc>) -> protocol::AutoSwitchState {
    protocol::AutoSwitchState {
        enabled: true,
        threshold_pct: 85.0,
        hysteresis_pct: 5.0,
        cooldown_secs: 300,
        strategy: protocol::AutoSwitchStrategy::Best,
        rate_window_minutes: Some(60),
        paused_reason: None,
        warm_up_done: true,
        last_decision: None,
        fleet_verdict: Some(protocol::FleetVerdict {
            window: protocol::FleetWindow::SevenDay,
            members: 5,
            accounts: 5,
            remaining: 1.8,
            rate: 0.4,
            rate_window: protocol::FleetWindow::FiveHour,
            runs_dry: true,
            blocked_at: Some(now + chrono::Duration::days(2)),
            resumes_at: Some(now + chrono::Duration::days(3)),
            first_reset: Some(now + chrono::Duration::days(1)),
        }),
        continue_across_accounts: Some(false),
    }
}
