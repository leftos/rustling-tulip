//! Tests of the handshake, connection origins, accounts, automatic switching and logins.

use chrono::{DateTime, Utc};

use super::super::*;

#[test]
fn welcome_daemon_id_is_optional_and_round_trips() {
    assert_eq!(FEATURE_DAEMON_ID, "daemon_id");
    let old: DaemonMessage = serde_json::from_str(r#"{"type":"welcome","protocol_version":23}"#)
        .expect("a welcome without daemon_id decodes");
    assert!(
        matches!(
            old,
            DaemonMessage::Welcome {
                daemon_id: None,
                ..
            }
        ),
        "{old:?}"
    );

    let bare = DaemonMessage::Welcome {
        protocol_version: 23,
        supported_versions: vec![23],
        features: Vec::new(),
        daemon_id: None,
        origin: None,
        build_version: None,
    };
    let json = serde_json::to_string(&bare).expect("serializes");
    assert!(!json.contains("daemon_id"), "None is omitted: {json}");

    let welcome = DaemonMessage::Welcome {
        protocol_version: 23,
        supported_versions: vec![23],
        features: vec![FEATURE_DAEMON_ID.to_owned()],
        daemon_id: Some("3f1c0c1e-8f5b-4d5e-9c1a-2b7d9e0a4c11".to_owned()),
        origin: None,
        build_version: None,
    };
    let json = serde_json::to_string(&welcome).expect("serializes");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::Welcome { daemon_id: Some(id), .. }
                if id == "3f1c0c1e-8f5b-4d5e-9c1a-2b7d9e0a4c11"
        ),
        "{json}"
    );
}

#[test]
fn welcome_origin_round_trips() {
    for (origin, wire) in [
        (ConnectionOrigin::Local, "local"),
        (ConnectionOrigin::Remote, "remote"),
    ] {
        let welcome = DaemonMessage::Welcome {
            protocol_version: 23,
            supported_versions: vec![23],
            features: Vec::new(),
            daemon_id: None,
            origin: Some(origin),
            build_version: None,
        };
        let json = serde_json::to_string(&welcome).expect("serializes");
        assert!(
            json.contains(&format!(r#""origin":"{wire}""#)),
            "the origin is on the wire: {json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(&back, DaemonMessage::Welcome { origin: Some(o), .. } if *o == origin),
            "{back:?}"
        );
    }

    let bare = DaemonMessage::Welcome {
        protocol_version: 23,
        supported_versions: vec![23],
        features: Vec::new(),
        daemon_id: None,
        origin: None,
        build_version: None,
    };
    let json = serde_json::to_string(&bare).expect("serializes");
    assert!(!json.contains("origin"), "None is omitted: {json}");
}

#[test]
fn welcome_without_origin_reads_none() {
    let old: DaemonMessage = serde_json::from_str(r#"{"type":"welcome","protocol_version":23}"#)
        .expect("an older daemon's welcome decodes");
    assert!(
        matches!(old, DaemonMessage::Welcome { origin: None, .. }),
        "{old:?}"
    );
}

#[test]
fn welcome_without_build_version_reads_none() {
    let old: DaemonMessage = serde_json::from_str(r#"{"type":"welcome","protocol_version":23}"#)
        .expect("an older daemon's welcome decodes");
    assert!(
        matches!(
            old,
            DaemonMessage::Welcome {
                build_version: None,
                ..
            }
        ),
        "{old:?}"
    );
}

#[test]
fn hello_without_client_fields_reads_none() {
    let old = r#"{"type":"hello","protocol_version":23,"auth_token":"abc"}"#;
    let parsed: ClientMessage = serde_json::from_str(old).expect("an older client's hello decodes");
    assert!(
        matches!(
            parsed,
            ClientMessage::Hello {
                client_version: None,
                client_kind: None,
                ..
            }
        ),
        "{parsed:?}"
    );
}

#[test]
fn hello_without_client_features_decodes() {
    let old = r#"{"type":"hello","protocol_version":23,"auth_token":"abc"}"#;
    let parsed: ClientMessage = serde_json::from_str(old).expect("an older client's hello decodes");
    assert!(
        matches!(
            &parsed,
            ClientMessage::Hello { client_features, .. } if client_features.is_empty()
        ),
        "{parsed:?}"
    );
}

#[test]
fn an_unknown_client_kind_reads_unknown() {
    let later = r#"{
            "type": "hello",
            "protocol_version": 23,
            "auth_token": "abc",
            "client_kind": "toaster"
        }"#;
    let parsed: ClientMessage =
        serde_json::from_str(later).expect("a kind this build does not know still decodes");
    assert!(
        matches!(
            parsed,
            ClientMessage::Hello {
                client_kind: Some(ClientKind::Unknown),
                ..
            }
        ),
        "{parsed:?}"
    );
}

#[test]
fn build_version_is_the_workspace_version() {
    assert_eq!(BUILD_VERSION, env!("CARGO_PKG_VERSION"));
    assert_ne!(BUILD_VERSION, "", "a build never reports an empty version");
}

#[test]
fn connection_origin_unknown_value_reads_unknown() {
    let later: DaemonMessage = serde_json::from_str(
        r#"{"type":"welcome","protocol_version":23,"origin":"from_the_moon"}"#,
    )
    .expect("a welcome with an origin this build does not know still decodes");
    assert!(
        matches!(
            later,
            DaemonMessage::Welcome {
                origin: Some(ConnectionOrigin::Unknown),
                ..
            }
        ),
        "{later:?}"
    );
}

#[test]
fn list_accounts_round_trips() {
    let old: ClientMessage = serde_json::from_str(r#"{"type":"list_accounts"}"#)
        .expect("a request without an id decodes");
    assert!(
        matches!(old, ClientMessage::ListAccounts { request_id: None }),
        "{old:?}"
    );

    let bare = ClientMessage::ListAccounts { request_id: None };
    let json = serde_json::to_string(&bare).expect("serializes");
    assert_eq!(json, r#"{"type":"list_accounts"}"#, "None is omitted");

    let asked = ClientMessage::ListAccounts {
        request_id: Some("acc-1".to_owned()),
    };
    let json = serde_json::to_string(&asked).expect("serializes");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(&back, ClientMessage::ListAccounts { request_id: Some(id) } if id == "acc-1"),
        "{back:?}"
    );
}

#[test]
fn account_write_messages_round_trip() {
    let cases: Vec<(ClientMessage, &str, &str)> = vec![
        (
            ClientMessage::SwitchAccount {
                number: 2,
                request_id: Some("r1".to_owned()),
            },
            r#"{"type":"switch_account","number":2,"request_id":"r1"}"#,
            r#"{"type":"switch_account","number":2}"#,
        ),
        (
            ClientMessage::AddCurrentLogin {
                request_id: Some("r1".to_owned()),
            },
            r#"{"type":"add_current_login","request_id":"r1"}"#,
            r#"{"type":"add_current_login"}"#,
        ),
        (
            ClientMessage::RemoveAccount {
                number: 3,
                request_id: Some("r1".to_owned()),
            },
            r#"{"type":"remove_account","number":3,"request_id":"r1"}"#,
            r#"{"type":"remove_account","number":3}"#,
        ),
        (
            ClientMessage::SetAccountAlias {
                number: 1,
                alias: Some("work".to_owned()),
                request_id: Some("r1".to_owned()),
            },
            r#"{"type":"set_account_alias","number":1,"alias":"work","request_id":"r1"}"#,
            r#"{"type":"set_account_alias","number":1}"#,
        ),
        (
            ClientMessage::SetAccountMaySpendCredits {
                number: 1,
                enabled: true,
                request_id: Some("r1".to_owned()),
            },
            r#"{"type":"set_account_may_spend_credits","number":1,"enabled":true,"request_id":"r1"}"#,
            r#"{"type":"set_account_may_spend_credits","number":1,"enabled":false}"#,
        ),
        (
            ClientMessage::SetAccountOrder {
                order: vec![2, 1],
                request_id: Some("r1".to_owned()),
            },
            r#"{"type":"set_account_order","order":[2,1],"request_id":"r1"}"#,
            r#"{"type":"set_account_order","order":[2,1]}"#,
        ),
    ];
    for (msg, json, bare) in cases {
        let sent = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(sent, json);
        let back: ClientMessage = serde_json::from_str(&sent).expect("round-trips");
        assert_eq!(
            serde_json::to_string(&back).expect("serializes"),
            json,
            "{back:?}"
        );

        let old: ClientMessage =
            serde_json::from_str(bare).expect("a request without an id decodes");
        let id = match &old {
            ClientMessage::SwitchAccount { request_id, .. }
            | ClientMessage::AddCurrentLogin { request_id }
            | ClientMessage::RemoveAccount { request_id, .. }
            | ClientMessage::SetAccountAlias { request_id, .. }
            | ClientMessage::SetAccountMaySpendCredits { request_id, .. }
            | ClientMessage::SetAccountOrder { request_id, .. } => request_id.clone(),
            other => panic!("not an account write: {other:?}"),
        };
        assert_eq!(id, None, "{old:?}");
        assert_eq!(
            serde_json::to_string(&old).expect("serializes"),
            bare,
            "None is omitted"
        );
    }
    let cleared: ClientMessage = serde_json::from_str(r#"{"type":"set_account_alias","number":1}"#)
        .expect("an alias-less request decodes");
    assert!(
        matches!(
            cleared,
            ClientMessage::SetAccountAlias {
                number: 1,
                alias: None,
                ..
            }
        ),
        "{cleared:?}"
    );
}

#[test]
fn error_codes_list_the_account_codes() {
    for code in [
        error_codes::ACCOUNT_BUSY,
        error_codes::ACCOUNT_DRAINING,
        error_codes::ACCOUNT_UNKNOWN,
        error_codes::ACCOUNT_REFUSED,
        error_codes::ACCOUNT_UNSUPPORTED,
        error_codes::ACCOUNT_FAILED,
    ] {
        assert!(code.starts_with("account_"), "{code}");
        assert!(error_codes::ALL.contains(&code), "{code} is not in ALL");
    }
}

/// An account snapshot with every field set, so a test sees each key.
fn full_account_snapshot() -> AccountSnapshot {
    let at = DateTime::parse_from_rfc3339("2026-11-04T10:00:00Z")
        .expect("a valid timestamp")
        .with_timezone(&Utc);
    AccountSnapshot {
        number: 2,
        email: "owner@example.com".to_owned(),
        alias: Some("work".to_owned()),
        organization_name: Some("Example Org".to_owned()),
        kind: AccountKind::Oauth,
        active: true,
        disabled: false,
        status: AccountUsageStatus::Ok,
        five_hour: Some(AccountUsageWindow {
            pct: 42.5,
            resets_at: Some(at),
        }),
        seven_day: Some(AccountUsageWindow {
            pct: 12.0,
            resets_at: None,
        }),
        model_limits: vec![AccountModelLimit {
            model: "big-model".to_owned(),
            pct: 80.0,
            resets_at: Some(at),
        }],
        extra_usage: Some(AccountExtraUsage {
            enabled: true,
            user_disabled: false,
            spend_limit_reached: false,
            limit: Some(50.0),
            used: Some(7.29),
            currency: Some("USD".to_owned()),
            resets_at: Some(at),
        }),
        prepaid: Some(AccountPrepaid {
            amount_minor: 102_003,
            exponent: 2,
            currency: Some("USD".to_owned()),
            auto_reload: Some(false),
            fetched_at: Some(at),
        }),
        may_spend_credits: true,
        sign_in_ends_at: None,
        fetched_at: Some(at),
        error: Some("http-429".to_owned()),
    }
}

#[test]
fn account_snapshot_carries_spend_prepaid_and_the_credits_opt_in() {
    let sent = full_account_snapshot();
    let json = serde_json::to_string(&sent).expect("serializes");
    assert!(json.contains(r#""may_spend_credits":true"#), "{json}");
    assert!(json.contains(r#""amount_minor":102003"#), "{json}");
    let back: AccountSnapshot = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, sent);
}

#[test]
fn an_account_snapshot_carries_when_the_sign_in_ends() {
    let mut sent = full_account_snapshot();
    let ends = DateTime::from_timestamp_millis(1_798_000_000_000).expect("a time in range");
    sent.sign_in_ends_at = Some(ends);

    let json = serde_json::to_string(&sent).expect("serializes");
    let back: AccountSnapshot = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back.sign_in_ends_at, Some(ends));

    let old: AccountSnapshot =
        serde_json::from_str(r#"{"number":1,"email":"a@b.c","kind":"oauth","status":"ok"}"#)
            .expect("a snapshot from before the date decodes");
    assert_eq!(old.sign_in_ends_at, None);
}

#[test]
fn an_account_snapshot_without_spend_or_prepaid_decodes() {
    let old: AccountSnapshot = serde_json::from_str(
        r#"{"number":1,"email":"a@b.c","kind":"oauth","active":true,"disabled":false,"status":"ok","extra_usage":{"enabled":true,"limit":20.0}}"#,
    )
    .expect("a snapshot from before spend and prepaid decodes");
    assert_eq!(old.prepaid, None);
    assert!(!old.may_spend_credits);
    let extra = old.extra_usage.expect("the extra usage stays");
    assert!(extra.enabled);
    assert_eq!(extra.limit, Some(20.0));
    assert_eq!(extra.used, None);
    assert_eq!(extra.currency, None);
    assert_eq!(extra.resets_at, None);
}

fn full_auto_switch_state() -> AutoSwitchState {
    AutoSwitchState {
        enabled: true,
        threshold_pct: 90.0,
        hysteresis_pct: 5.0,
        cooldown_secs: 600,
        strategy: AutoSwitchStrategy::ConsumeFirst,
        rate_window_minutes: Some(120),
        paused_reason: Some("another engine holds the lease".to_owned()),
        warm_up_done: true,
        last_decision: Some("stay".to_owned()),
        fleet_verdict: Some(FleetVerdict {
            window: FleetWindow::FiveHour,
            members: 2,
            accounts: 3,
            remaining: 120.0,
            rate: 30.5,
            rate_window: FleetWindow::SevenDay,
            runs_dry: true,
            blocked_at: None,
            resumes_at: None,
            first_reset: None,
        }),
        continue_across_accounts: Some(true),
    }
}

#[test]
fn accounts_reply_round_trips_without_auto() {
    let old: DaemonMessage = serde_json::from_str(r#"{"type":"accounts","accounts":[]}"#)
        .expect("a reply without auto or an id decodes");
    assert!(
        matches!(
            &old,
            DaemonMessage::Accounts { accounts, auto: None, request_id: None }
                if accounts.is_empty()
        ),
        "{old:?}"
    );

    let reply = DaemonMessage::Accounts {
        accounts: vec![full_account_snapshot()],
        auto: None,
        request_id: Some("acc-1".to_owned()),
    };
    let json = serde_json::to_string(&reply).expect("serializes");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::Accounts { accounts, auto: None, request_id: Some(id) }
                if *accounts == [full_account_snapshot()] && id == "acc-1"
        ),
        "{back:?}"
    );

    let later: DaemonMessage = serde_json::from_str(
        r#"{"type":"accounts","accounts":[{"number":1,"email":"a@b.c","kind":"later_kind","active":false,"disabled":false,"status":"later_status"}]}"#,
    )
    .expect("a snapshot with values this build does not know still decodes");
    assert!(
        matches!(
            &later,
            DaemonMessage::Accounts { accounts, .. }
                if accounts[0].kind == AccountKind::Unknown
                    && accounts[0].status == AccountUsageStatus::Unknown
        ),
        "{later:?}"
    );
}

#[test]
fn accounts_updated_round_trips() {
    let update = DaemonMessage::AccountsUpdated {
        accounts: vec![full_account_snapshot()],
        auto: Some(full_auto_switch_state()),
    };
    let json = serde_json::to_string(&update).expect("serializes");
    assert!(json.contains(r#""type":"accounts_updated""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::AccountsUpdated { accounts, auto: Some(auto) }
                if *accounts == [full_account_snapshot()] && *auto == full_auto_switch_state()
        ),
        "{back:?}"
    );
}

#[test]
fn set_auto_switch_round_trips() {
    let cases = [
        (
            Some(true),
            Some(85.0),
            Some("r1"),
            r#"{"type":"set_auto_switch","enabled":true,"threshold_pct":85.0,"request_id":"r1"}"#,
        ),
        (
            None,
            Some(90.5),
            None,
            r#"{"type":"set_auto_switch","threshold_pct":90.5}"#,
        ),
        (
            Some(false),
            None,
            Some("r2"),
            r#"{"type":"set_auto_switch","enabled":false,"request_id":"r2"}"#,
        ),
        (None, None, None, r#"{"type":"set_auto_switch"}"#),
    ];
    for (enabled, threshold_pct, request_id, json) in cases {
        let msg = ClientMessage::SetAutoSwitch {
            enabled,
            threshold_pct,
            request_id: request_id.map(str::to_owned),
        };
        let sent = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(sent, json, "a field left out is omitted");
        let back: ClientMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(
                &back,
                ClientMessage::SetAutoSwitch { enabled: e, threshold_pct: t, request_id: id }
                    if *e == enabled && *t == threshold_pct && id.as_deref() == request_id
            ),
            "{back:?}"
        );
    }
}

#[test]
fn set_auto_switch_rules_round_trips() {
    let msg = ClientMessage::SetAutoSwitchRules {
        hysteresis_pct: Some(7.5),
        cooldown_secs: Some(600),
        strategy: Some(AutoSwitchStrategy::ConsumeFirst),
        rate_window_minutes: Some(120),
        continue_across_accounts: Some(true),
        request_id: Some("r1".to_owned()),
    };
    let sent = serde_json::to_string(&msg).expect("serializes");
    let want = concat!(
        r#"{"type":"set_auto_switch_rules","hysteresis_pct":7.5,"cooldown_secs":600,"#,
        r#""strategy":"consume_first","rate_window_minutes":120,"#,
        r#""continue_across_accounts":true,"request_id":"r1"}"#
    );
    assert_eq!(sent, want);
    let back: ClientMessage = serde_json::from_str(&sent).expect("decodes");
    assert!(
        matches!(
            &back,
            ClientMessage::SetAutoSwitchRules {
                hysteresis_pct: Some(hysteresis_pct),
                cooldown_secs: Some(cooldown_secs),
                strategy: Some(strategy),
                rate_window_minutes: Some(rate_window_minutes),
                continue_across_accounts: Some(true),
                request_id: Some(id),
            } if (*hysteresis_pct - 7.5).abs() < f64::EPSILON
                && *cooldown_secs == 600
                && *strategy == AutoSwitchStrategy::ConsumeFirst
                && *rate_window_minutes == 120
                && id == "r1"
        ),
        "{back:?}"
    );

    let empty: ClientMessage = serde_json::from_str(r#"{"type":"set_auto_switch_rules"}"#)
        .expect("the empty form decodes");
    assert!(
        matches!(
            &empty,
            ClientMessage::SetAutoSwitchRules {
                hysteresis_pct: None,
                cooldown_secs: None,
                strategy: None,
                rate_window_minutes: None,
                continue_across_accounts: None,
                request_id: None,
            }
        ),
        "{empty:?}"
    );
}

#[test]
fn an_unknown_strategy_decodes_as_unknown() {
    let msg: ClientMessage =
        serde_json::from_str(r#"{"type":"set_auto_switch_rules","strategy":"newest"}"#)
            .expect("a strategy this build does not know still decodes");

    assert!(
        matches!(
            &msg,
            ClientMessage::SetAutoSwitchRules {
                strategy: Some(AutoSwitchStrategy::Unknown),
                ..
            }
        ),
        "{msg:?}"
    );
}

#[test]
fn an_auto_switch_state_without_rules_fields_decodes() {
    let state: AutoSwitchState = serde_json::from_str(concat!(
        r#"{"enabled":true,"threshold_pct":90.0,"hysteresis_pct":5.0,"#,
        r#""cooldown_secs":600}"#
    ))
    .expect("a state from before the rules fields decodes");

    assert_eq!(state.strategy, AutoSwitchStrategy::Best);
    assert_eq!(state.rate_window_minutes, None);
    assert_eq!(state.continue_across_accounts, None);
}

#[test]
fn an_auto_switch_state_round_trips_whether_sessions_continue() {
    for on in [true, false] {
        let state = AutoSwitchState {
            continue_across_accounts: Some(on),
            ..full_auto_switch_state()
        };
        let json = serde_json::to_string(&state).expect("serializes");
        let back: AutoSwitchState = serde_json::from_str(&json).expect("decodes");
        assert_eq!(back, state, "{json}");
    }
}

#[test]
fn account_event_round_trips_each_kind() {
    let at = DateTime::parse_from_rfc3339("2026-11-04T10:00:00Z")
        .expect("a valid timestamp")
        .with_timezone(&Utc);
    let cases = [
        (
            AccountEventKind::Switched {
                from: Some(1),
                to: 2,
                trigger: "manual".to_owned(),
            },
            r#"{"type":"account_event","event":{"kind":"switched","from":1,"to":2,"trigger":"manual"}}"#,
        ),
        (
            AccountEventKind::Switched {
                from: None,
                to: 3,
                trigger: "at-limit".to_owned(),
            },
            r#"{"type":"account_event","event":{"kind":"switched","from":null,"to":3,"trigger":"at-limit"}}"#,
        ),
        (
            AccountEventKind::AllExhausted {
                earliest_reset_at: Some(at),
            },
            r#"{"type":"account_event","event":{"kind":"all_exhausted","earliest_reset_at":"2026-11-04T10:00:00Z"}}"#,
        ),
        (
            AccountEventKind::AllExhausted {
                earliest_reset_at: None,
            },
            r#"{"type":"account_event","event":{"kind":"all_exhausted","earliest_reset_at":null}}"#,
        ),
        (
            AccountEventKind::Quarantined { number: 4 },
            r#"{"type":"account_event","event":{"kind":"quarantined","number":4}}"#,
        ),
        (
            AccountEventKind::Unquarantined { number: 4 },
            r#"{"type":"account_event","event":{"kind":"unquarantined","number":4}}"#,
        ),
        (
            AccountEventKind::Halted {
                message: "a rollback failed".to_owned(),
            },
            r#"{"type":"account_event","event":{"kind":"halted","message":"a rollback failed"}}"#,
        ),
    ];
    for (event, json) in cases {
        let msg = DaemonMessage::AccountEvent {
            event: event.clone(),
        };
        assert_eq!(serde_json::to_string(&msg).expect("serializes"), json);
        let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(&back, DaemonMessage::AccountEvent { event: got } if *got == event),
            "{back:?}"
        );
    }
    let bare: DaemonMessage =
        serde_json::from_str(r#"{"type":"account_event","event":{"kind":"all_exhausted"}}"#)
            .expect("an exhaustion with no reset decodes");
    assert!(
        matches!(
            &bare,
            DaemonMessage::AccountEvent {
                event: AccountEventKind::AllExhausted {
                    earliest_reset_at: None
                }
            }
        ),
        "{bare:?}"
    );
}

#[test]
fn an_unknown_account_event_kind_reads_unknown() {
    let later: DaemonMessage = serde_json::from_str(
        r#"{"type":"account_event","event":{"kind":"later_kind","number":7}}"#,
    )
    .expect("an event this build does not know still decodes");
    assert!(
        matches!(
            &later,
            DaemonMessage::AccountEvent {
                event: AccountEventKind::Unknown
            }
        ),
        "{later:?}"
    );
}

#[test]
fn account_login_requests_round_trip() {
    let cases = [
        (
            ClientMessage::StartAccountLogin {
                account: None,
                request_id: Some("l1".to_owned()),
            },
            r#"{"type":"start_account_login","request_id":"l1"}"#,
        ),
        (
            ClientMessage::StartAccountLogin {
                account: Some(4),
                request_id: Some("l1".to_owned()),
            },
            r#"{"type":"start_account_login","account":4,"request_id":"l1"}"#,
        ),
        (
            ClientMessage::StartAccountLogin {
                account: None,
                request_id: None,
            },
            r#"{"type":"start_account_login"}"#,
        ),
        (
            ClientMessage::CancelAccountLogin {
                request_id: Some("l2".to_owned()),
            },
            r#"{"type":"cancel_account_login","request_id":"l2"}"#,
        ),
        (
            ClientMessage::CancelAccountLogin { request_id: None },
            r#"{"type":"cancel_account_login"}"#,
        ),
    ];
    for (msg, json) in cases {
        assert_eq!(serde_json::to_string(&msg).expect("serializes"), json);
        let back: ClientMessage = serde_json::from_str(json).expect("decodes");
        assert_eq!(
            serde_json::to_string(&back).expect("serializes again"),
            json,
            "{back:?}"
        );
    }
}

#[test]
fn account_login_round_trips_each_state() {
    let cases = [
        (
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Started,
                session_id: Some("s1".to_owned()),
                message: None,
                request_id: Some("l1".to_owned()),
            },
            r#"{"type":"account_login","state":"started","session_id":"s1","request_id":"l1"}"#,
        ),
        (
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Succeeded,
                session_id: Some("s1".to_owned()),
                message: None,
                request_id: None,
            },
            r#"{"type":"account_login","state":"succeeded","session_id":"s1"}"#,
        ),
        (
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Failed,
                session_id: Some("s1".to_owned()),
                message: Some("the login exited with code 3".to_owned()),
                request_id: None,
            },
            r#"{"type":"account_login","state":"failed","session_id":"s1","message":"the login exited with code 3"}"#,
        ),
        (
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Cancelled,
                session_id: None,
                message: Some("the daemon is shutting down".to_owned()),
                request_id: Some("l2".to_owned()),
            },
            r#"{"type":"account_login","state":"cancelled","message":"the daemon is shutting down","request_id":"l2"}"#,
        ),
    ];
    for (msg, json) in cases {
        assert_eq!(serde_json::to_string(&msg).expect("serializes"), json);
        let back: DaemonMessage = serde_json::from_str(json).expect("decodes");
        assert_eq!(
            serde_json::to_string(&back).expect("serializes again"),
            json,
            "{back:?}"
        );
    }
    let bare: DaemonMessage = serde_json::from_str(r#"{"type":"account_login","state":"started"}"#)
        .expect("a login message with only its state decodes");
    assert!(
        matches!(
            &bare,
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Started,
                session_id: None,
                message: None,
                request_id: None,
            }
        ),
        "{bare:?}"
    );
}

#[test]
fn an_unknown_account_login_state_reads_unknown() {
    let later: DaemonMessage =
        serde_json::from_str(r#"{"type":"account_login","state":"later_state","session_id":"s1"}"#)
            .expect("a state this build does not know still decodes");
    assert!(
        matches!(
            &later,
            DaemonMessage::AccountLogin {
                state: AccountLoginState::Unknown,
                ..
            }
        ),
        "{later:?}"
    );
}

#[test]
fn account_snapshot_has_no_credential_fields() {
    fn keys(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, inner) in map {
                    out.push(key.clone());
                    keys(inner, out);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    keys(item, out);
                }
            }
            _ => {}
        }
    }
    let reply = DaemonMessage::Accounts {
        accounts: vec![full_account_snapshot()],
        auto: Some(full_auto_switch_state()),
        request_id: None,
    };
    let value = serde_json::to_value(&reply).expect("serializes");
    let mut seen = Vec::new();
    keys(&value, &mut seen);
    assert!(
        seen.contains(&"email".to_owned()),
        "walked the snapshot: {seen:?}"
    );
    for key in &seen {
        let lower = key.to_lowercase();
        assert!(
            !["token", "key", "credential"]
                .iter()
                .any(|banned| lower.contains(banned)),
            "no field may carry a secret, but {key} looks like one"
        );
    }
}
