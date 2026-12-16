//! Tests of the Costs report, remote status, resuming, notices and Welcome's features.

use chrono::NaiveDate;

use super::super::*;

/// A costs report with one row in every list and a counting start.
fn costs_report() -> CostsReport {
    let figures = |share_usd: f64| CostsFigures {
        share_usd,
        api_usd: share_usd * 2.0,
        dispatch_usd: share_usd / 2.0,
    };
    let tile = |share_usd: f64, subscriptions_usd: Option<f64>| CostsTile {
        share_usd,
        api_usd: share_usd * 2.0,
        dispatch_usd: share_usd / 2.0,
        subscriptions_usd,
        partly_counted: subscriptions_usd.is_none(),
    };
    let day = NaiveDate::from_ymd_opt(2026, 11, 30).expect("a valid day");
    let session = CostsSessionRow {
        label: "Live work".to_owned(),
        repo: Some("repo".to_owned()),
        share_usd: 1.5,
        api_usd: 3.0,
    };
    CostsReport {
        tiles: CostsTiles {
            today: tile(1.5, Some(6.0)),
            week: tile(4.0, Some(42.0)),
            month: tile(9.25, Some(180.0)),
            all: tile(12.0, None),
        },
        subscriptions_per_day_usd: 6.0,
        bars: vec![CostsBar {
            day,
            share_usd: 1.5,
            api_usd: 3.0,
            dispatch_usd: 0.75,
        }],
        by_repository: vec![CostsRepoRow {
            label: "repo".to_owned(),
            matched: true,
            today: figures(1.5),
            week: figures(4.0),
            month: figures(9.25),
        }],
        by_day: vec![CostsDayRow {
            day,
            share_usd: 1.5,
            api_usd: 3.0,
            dispatch_usd: 0.75,
            sessions: 2,
        }],
        by_session: CostsSessionLists {
            today: vec![session.clone()],
            week: vec![session.clone()],
            month: vec![session],
        },
        accounts: vec![CostsAccount {
            key: "account-1".to_owned(),
            price_usd: 180.0,
            identity: "id-1".to_owned(),
        }],
        counted: vec![CostsCounted {
            identity: "id-1".to_owned(),
            subscription: true,
            spans: vec![CostsHourSpan {
                first: "2026-11-30T10:00:00Z".to_owned(),
                last: "2026-11-30T12:00:00Z".to_owned(),
            }],
        }],
        since: Some("2026-11-01T00:00:00Z".parse().expect("a timestamp")),
        dispatch_label: Some("Provider".to_owned()),
    }
}

#[test]
fn get_costs_round_trips() {
    for (request_id, json) in [
        (Some("c1"), r#"{"type":"get_costs","request_id":"c1"}"#),
        (None, r#"{"type":"get_costs"}"#),
    ] {
        let msg = ClientMessage::GetCosts {
            request_id: request_id.map(str::to_owned),
            skip: Vec::new(),
        };
        let sent = serde_json::to_string(&msg).expect("serializes");
        assert_eq!(sent, json, "an absent request_id is omitted");
        let back: ClientMessage = serde_json::from_str(json).expect("decodes");
        assert!(
            matches!(&back, ClientMessage::GetCosts { request_id: id, .. } if id.as_deref() == request_id),
            "{back:?}"
        );
    }
}

#[test]
fn a_get_costs_without_skip_parses() {
    let back: ClientMessage = serde_json::from_str(r#"{"type":"get_costs"}"#).expect("decodes");

    assert!(
        matches!(&back, ClientMessage::GetCosts { skip, .. } if skip.is_empty()),
        "{back:?}"
    );
}

#[test]
fn get_costs_with_skip_round_trips() {
    let skip = vec![
        CostsCounted {
            identity: "id-1".to_owned(),
            subscription: false,
            spans: vec![CostsHourSpan {
                first: "2026-11-30T10:00:00Z".to_owned(),
                last: "2026-11-30T10:00:00Z".to_owned(),
            }],
        },
        CostsCounted {
            identity: "id-2".to_owned(),
            subscription: true,
            spans: Vec::new(),
        },
    ];
    let msg = ClientMessage::GetCosts {
        request_id: Some("c1".to_owned()),
        skip: skip.clone(),
    };

    let json = serde_json::to_string(&msg).expect("serializes");
    let back: ClientMessage = serde_json::from_str(&json).expect("decodes");

    assert!(json.contains(r#""skip":[{"identity":"id-1""#), "{json}");
    assert!(
        matches!(&back, ClientMessage::GetCosts { request_id: Some(id), skip: back } if id == "c1" && *back == skip),
        "{back:?}"
    );
}

#[test]
fn a_get_costs_without_skip_serializes_no_skip_key() {
    let msg = ClientMessage::GetCosts {
        request_id: None,
        skip: Vec::new(),
    };

    let json = serde_json::to_string(&msg).expect("serializes");

    assert!(!json.contains("skip"), "{json}");
}

#[test]
fn a_costs_report_without_counted_parses() {
    let json = r#"{
            "tiles": {
                "today": {"share_usd": 1.5, "api_usd": 3.0, "subscriptions_usd": 6.0, "partly_counted": false},
                "week": {"share_usd": 4.0, "api_usd": 8.0, "subscriptions_usd": 42.0, "partly_counted": false},
                "month": {"share_usd": 9.25, "api_usd": 18.5, "subscriptions_usd": 180.0, "partly_counted": false},
                "all": {"share_usd": 12.0, "api_usd": 24.0, "partly_counted": true}
            },
            "subscriptions_per_day_usd": 6.0,
            "by_session": {"today": [], "week": [], "month": []},
            "accounts": [{"key": "1", "price_usd": 200.0}]
        }"#;

    let report: CostsReport = serde_json::from_str(json).expect("an older report decodes");

    assert!(report.counted.is_empty(), "{:?}", report.counted);
    assert_eq!(report.accounts.len(), 1);
    assert_eq!(report.accounts[0].identity, "");
}

#[test]
fn a_costs_counted_without_flags_parses() {
    let counted: CostsCounted = serde_json::from_str(r#"{"identity":"a"}"#).expect("decodes");

    assert_eq!(counted.identity, "a");
    assert!(!counted.subscription);
    assert!(counted.spans.is_empty(), "{:?}", counted.spans);
}

#[test]
fn a_costs_reply_round_trips() {
    let report = costs_report();
    let msg = DaemonMessage::Costs {
        request_id: Some("c1".to_owned()),
        report: Some(report.clone()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"costs""#), "{json}");
    assert!(
        json.contains(r#""day":"2026-11-30""#),
        "a day is an ISO date: {json}"
    );
    assert!(
        !json.contains(r#""subscriptions_usd":null"#),
        "an absent subscriptions figure is omitted: {json}"
    );
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(
            &back,
            DaemonMessage::Costs { request_id: Some(id), report: Some(r) } if id == "c1" && *r == report
        ),
        "{back:?}"
    );
}

#[test]
fn a_costs_report_without_dispatch_fields_parses() {
    let json = r#"{
            "tiles": {
                "today": {"share_usd": 1.5, "api_usd": 3.0, "subscriptions_usd": 6.0, "partly_counted": false},
                "week": {"share_usd": 4.0, "api_usd": 8.0, "subscriptions_usd": 42.0, "partly_counted": false},
                "month": {"share_usd": 9.25, "api_usd": 18.5, "subscriptions_usd": 180.0, "partly_counted": false},
                "all": {"share_usd": 12.0, "api_usd": 24.0, "partly_counted": true}
            },
            "subscriptions_per_day_usd": 6.0,
            "bars": [{"day": "2026-11-30", "share_usd": 1.5, "api_usd": 3.0}],
            "by_repository": [{
                "label": "repo",
                "matched": true,
                "today": {"share_usd": 1.5, "api_usd": 3.0},
                "week": {"share_usd": 4.0, "api_usd": 8.0},
                "month": {"share_usd": 9.25, "api_usd": 18.5}
            }],
            "by_day": [{"day": "2026-11-30", "share_usd": 1.5, "api_usd": 3.0, "sessions": 2}],
            "by_session": {"today": [], "week": [], "month": []}
        }"#;
    let report: CostsReport = serde_json::from_str(json).expect("an older report decodes");
    assert_eq!(report.dispatch_label, None);
    assert_eq!(report.tiles.today.dispatch_usd, 0.0);
    assert_eq!(report.tiles.all.dispatch_usd, 0.0);
    assert_eq!(report.bars[0].dispatch_usd, 0.0);
    assert_eq!(report.by_repository[0].month.dispatch_usd, 0.0);
    assert_eq!(report.by_day[0].dispatch_usd, 0.0);

    let mut unlabelled = costs_report();
    unlabelled.dispatch_label = None;
    let sent = serde_json::to_string(&unlabelled).expect("serializes");
    assert!(
        !sent.contains("dispatch_label"),
        "an absent label is omitted: {sent}"
    );
}

#[test]
fn a_costs_reply_without_a_report_parses() {
    let msg = DaemonMessage::Costs {
        request_id: None,
        report: None,
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert_eq!(json, r#"{"type":"costs"}"#, "absent fields are omitted");
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(
            &back,
            DaemonMessage::Costs {
                request_id: None,
                report: None
            }
        ),
        "{back:?}"
    );
}

/// Every [`RemoteState`] arm the daemon sends.
fn every_remote_state() -> Vec<RemoteState> {
    vec![
        RemoteState::Off,
        RemoteState::Starting,
        RemoteState::NotInstalled,
        RemoteState::NotRunning,
        RemoteState::OtherWindowsUser,
        RemoteState::NotConnected,
        RemoteState::TailscaleError {
            reason: "the tailscale CLI did not finish in time".to_owned(),
        },
        RemoteState::HttpsDisabled,
        RemoteState::HostTagged,
        RemoteState::CertFailed {
            reason: "no certificate".to_owned(),
        },
        RemoteState::PortInUse,
        RemoteState::BindFailed {
            reason: "100.64.0.1:8787: access denied".to_owned(),
        },
        RemoteState::Serving {
            name: "desktop.tail1234.ts.net".to_owned(),
            port: 8787,
            cert_expires_at: Some(1_790_000_000),
            cli_slow: false,
        },
        RemoteState::Serving {
            name: "desktop.tail1234.ts.net".to_owned(),
            port: 9000,
            cert_expires_at: None,
            cli_slow: true,
        },
    ]
}

#[test]
fn remote_status_round_trips_every_state() {
    for state in every_remote_state() {
        let msg = DaemonMessage::RemoteStatus {
            enabled: true,
            port: 8787,
            state: state.clone(),
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::RemoteStatus {
            enabled,
            port,
            state: back_state,
        } = back
        else {
            panic!("expected RemoteStatus from {json}");
        };
        assert!(enabled);
        assert_eq!(port, 8787);
        assert_eq!(back_state, state, "{json}");
    }
}

#[test]
fn resize_claim_round_trips_and_defaults_to_false() {
    for claim in [false, true] {
        let msg = ClientMessage::Resize {
            session_id: "s1".to_owned(),
            cols: 120,
            rows: 40,
            claim,
        };
        let json = serde_json::to_value(&msg).expect("encodes");
        assert_eq!(
            json.get("claim"),
            Some(&serde_json::Value::Bool(claim)),
            "the field is always sent: {json}"
        );
        let back: ClientMessage = serde_json::from_value(json.clone()).expect("round-trips");
        assert!(
            matches!(
                back,
                ClientMessage::Resize { cols: 120, rows: 40, claim: c, .. } if c == claim
            ),
            "{json}"
        );
    }

    let absent: ClientMessage =
        serde_json::from_str(r#"{"type":"resize","session_id":"s1","cols":80,"rows":24}"#)
            .expect("a resize without the field decodes");
    assert!(
        matches!(absent, ClientMessage::Resize { claim: false, .. }),
        "an absent claim is no claim"
    );
}

#[test]
fn serving_without_cli_slow_decodes_as_not_slow() {
    let old: DaemonMessage = serde_json::from_str(
        r#"{"type":"remote_status","enabled":true,"port":8787,"state":{"kind":"serving","name":"x","port":8787,"cert_expires_at":null}}"#,
    )
    .expect("a serving state without the field decodes");
    assert!(
        matches!(
            old,
            DaemonMessage::RemoteStatus {
                state: RemoteState::Serving {
                    cli_slow: false,
                    ..
                },
                ..
            }
        ),
        "an absent cli_slow is not slow: {old:?}"
    );
}

#[test]
fn send_input_omits_automatic_when_false_and_defaults_it_when_absent() {
    let owner = ClientMessage::SendInput {
        session_id: "s1".to_owned(),
        data_b64: "eQ==".to_owned(),
        automatic: false,
    };
    let json = serde_json::to_value(&owner).expect("encodes");
    assert!(json.get("automatic").is_none(), "{json}");

    let absent: ClientMessage =
        serde_json::from_str(r#"{"type":"send_input","session_id":"s1","data_b64":"eQ=="}"#)
            .expect("a message without the flag decodes");
    assert!(
        matches!(
            absent,
            ClientMessage::SendInput {
                automatic: false,
                ..
            }
        ),
        "an absent flag is owner input"
    );

    let automatic = ClientMessage::SendInput {
        session_id: "s1".to_owned(),
        data_b64: "eQ==".to_owned(),
        automatic: true,
    };
    let json = serde_json::to_string(&automatic).expect("encodes");
    assert!(json.contains(r#""automatic":true"#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            back,
            ClientMessage::SendInput {
                automatic: true,
                ..
            }
        ),
        "{json}"
    );
}

#[test]
fn remote_status_wire_shape_is_snake_case_tagged() {
    let msg = DaemonMessage::RemoteStatus {
        enabled: false,
        port: 8787,
        state: RemoteState::OtherWindowsUser,
    };
    let value = serde_json::to_value(&msg).expect("serializes");
    assert_eq!(
        value,
        serde_json::json!({
            "type": "remote_status",
            "enabled": false,
            "port": 8787,
            "state": {"kind": "other_windows_user"}
        })
    );
}

#[test]
fn resume_report_round_trips() {
    let wire = r#"{"type":"resume_report","resumed":2,"left_in_recover":1}"#;
    let parsed: DaemonMessage = serde_json::from_str(wire).expect("the message decodes");
    assert_eq!(
        serde_json::to_value(&parsed).expect("it serializes"),
        serde_json::json!({"type": "resume_report", "resumed": 2, "left_in_recover": 1}),
        "the wire shape is the snake_case tag and the two counts"
    );
    assert!(
        matches!(
            parsed,
            DaemonMessage::ResumeReport {
                resumed: 2,
                left_in_recover: 1
            }
        ),
        "the counts arrive as sent"
    );
}

#[test]
fn agent_exited_round_trips() {
    let wire = r#"{"type":"agent_exited","session_id":"s1"}"#;
    let parsed: DaemonMessage = serde_json::from_str(wire).expect("the message decodes");
    assert_eq!(
        serde_json::to_value(&parsed).expect("it serializes"),
        serde_json::json!({"type": "agent_exited", "session_id": "s1"}),
        "the wire shape is the snake_case tag and the session id"
    );
    assert!(
        matches!(&parsed, DaemonMessage::AgentExited { session_id } if session_id == "s1"),
        "the session id arrives as sent"
    );
}

#[test]
fn session_notice_round_trips_each_kind() {
    let cases = [
        (
            SessionNoticeKind::WaitingInMain,
            serde_json::json!({"kind": "waiting_in_main"}),
        ),
        (
            SessionNoticeKind::DraftReturnedToMain {
                agent: "Sleeper A".to_owned(),
            },
            serde_json::json!({"kind": "draft_returned_to_main", "agent": "Sleeper A"}),
        ),
    ];
    for (notice, wire) in cases {
        let msg = DaemonMessage::SessionNotice {
            session_id: "s1".to_owned(),
            notice: notice.clone(),
        };
        let value = serde_json::to_value(&msg).expect("it serializes");
        assert_eq!(
            value,
            serde_json::json!({"type": "session_notice", "session_id": "s1", "notice": wire}),
            "the wire shape of {notice:?}"
        );
        let parsed: DaemonMessage = serde_json::from_value(value).expect("it decodes");
        assert!(
            matches!(&parsed, DaemonMessage::SessionNotice { session_id, notice: got }
                if session_id == "s1" && *got == notice),
            "{notice:?} arrives as sent: {parsed:?}"
        );
    }
}

#[test]
fn session_notice_with_an_unknown_kind_decodes_as_unknown() {
    let wire = r#"{"type":"session_notice","session_id":"s1",
            "notice":{"kind":"future_notice","detail":"x"}}"#;
    let parsed: DaemonMessage = serde_json::from_str(wire).expect("the message still decodes");
    assert!(
        matches!(&parsed, DaemonMessage::SessionNotice { session_id, notice: SessionNoticeKind::Unknown }
            if session_id == "s1"),
        "an unknown kind decodes in place: {parsed:?}"
    );
}

#[test]
fn remote_status_with_an_unknown_state_decodes_as_unknown() {
    let json = r#"{"type":"remote_status","enabled":true,"port":8787,
            "state":{"kind":"future_state","detail":"x"}}"#;
    let parsed: DaemonMessage = serde_json::from_str(json).expect("the message still decodes");
    let DaemonMessage::RemoteStatus { state, .. } = parsed else {
        panic!("expected RemoteStatus");
    };
    assert_eq!(state, RemoteState::Unknown);
}

#[test]
fn configure_remote_round_trips_with_and_without_a_port() {
    for port in [None, Some(9000)] {
        let msg = ClientMessage::ConfigureRemote {
            enabled: true,
            port,
        };
        let json = serde_json::to_string(&msg).expect("serializes");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::ConfigureRemote {
            enabled,
            port: back_port,
        } = back
        else {
            panic!("expected ConfigureRemote from {json}");
        };
        assert!(enabled);
        assert_eq!(back_port, port, "{json}");
    }
    let omitted: ClientMessage =
        serde_json::from_str(r#"{"type":"configure_remote","enabled":false}"#)
            .expect("an omitted port decodes");
    assert!(matches!(
        omitted,
        ClientMessage::ConfigureRemote {
            enabled: false,
            port: None
        }
    ));
}

#[test]
fn welcome_decodes_with_range_field() {
    let new_shape = r#"{"type":"welcome","protocol_version":15,"supported_versions":[16,15]}"#;
    let parsed: DaemonMessage = serde_json::from_str(new_shape).expect("parse new welcome");
    match parsed {
        DaemonMessage::Welcome {
            protocol_version,
            supported_versions,
            ..
        } => {
            assert_eq!(protocol_version, 15);
            assert_eq!(supported_versions, vec![16, 15]);
        }
        _ => panic!("expected Welcome"),
    }
}

#[test]
fn welcome_features_round_trip() {
    let welcome = DaemonMessage::Welcome {
        protocol_version: 23,
        supported_versions: vec![23, 22],
        features: vec![FEATURE_AGENT_COMMANDS.to_owned(), "later".to_owned()],
        daemon_id: None,
        origin: None,
        build_version: None,
    };
    let json = serde_json::to_value(&welcome).expect("encode welcome");
    assert_eq!(
        json["features"],
        serde_json::json!(["agent_commands", "later"])
    );
    let back: DaemonMessage = serde_json::from_value(json).expect("decode welcome");
    assert!(
        matches!(
            &back,
            DaemonMessage::Welcome { protocol_version: 23, features, .. }
                if features == &["agent_commands", "later"]
        ),
        "{back:?}"
    );

    let bare = DaemonMessage::Welcome {
        protocol_version: 23,
        supported_versions: vec![23],
        features: Vec::new(),
        daemon_id: None,
        origin: None,
        build_version: None,
    };
    let json = serde_json::to_value(&bare).expect("encode bare welcome");
    assert!(
        json.get("features").is_none(),
        "an empty list stays off the wire: {json}"
    );
}
