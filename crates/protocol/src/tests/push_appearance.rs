//! Tests of session history items, retired messages, device pairing, push, secrets and
//! appearance.

use chrono::{DateTime, Utc};

use super::super::*;

#[test]
fn session_history_item_shell_resume_defaults_to_false() {
    let json = serde_json::json!({
        "entry": {
            "session_id": "s1", "label": "label", "kind": "single",
            "mode": "interactive", "agent": "claude", "members": [],
            "ended_at": "2026-09-28T09:00:00Z",
            "end": {"type": "stopped_by_user"}, "source": "record"
        },
        "candidates": [],
        "folder_is_git_repo": false
    });
    let item: SessionHistoryItem =
        serde_json::from_value(json).expect("an item from before the field decodes");
    assert!(!item.shell_resume, "no key means the shell cannot resume");
}

#[test]
fn retired_lan_variants_still_decode() {
    for json in [
        r#"{"type":"configure_lan","enabled":true,"port":8787}"#,
        r#"{"type":"start_pairing"}"#,
        r#"{"type":"cancel_pairing"}"#,
    ] {
        let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        let decoded =
            InboundClientMessage::from_json_str(json).expect("a retired client message decodes");
        let InboundClientMessage::Known(msg) = decoded else {
            panic!("{json} decodes as a known message");
        };
        assert_eq!(
            serde_json::to_value(&msg).expect("serializes"),
            value,
            "{json} round-trips"
        );
    }
    for json in [
        r#"{"type":"lan_status","enabled":false,"port":8787,"fingerprint":null,"addresses":[]}"#,
        r#"{"type":"pairing_started","code":"123456","ttl_secs":120}"#,
        r#"{"type":"pairing_ended","reason":"cancelled"}"#,
    ] {
        let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        let msg: DaemonMessage =
            serde_json::from_str(json).expect("a retired daemon message decodes");
        assert_eq!(
            serde_json::to_value(&msg).expect("serializes"),
            value,
            "{json} round-trips"
        );
    }
}

#[test]
fn device_pair_messages_round_trip() {
    let client_messages = [
        ClientMessage::DevicePairRequest,
        ClientMessage::DevicePairCancel,
        ClientMessage::DevicePairRedeem {
            request_id: "r1".to_owned(),
            code: Secret("123456".to_owned()),
        },
        ClientMessage::ListPendingDevices,
        ClientMessage::ApproveDevice {
            request_id: "r1".to_owned(),
        },
        ClientMessage::DenyDevice {
            request_id: "r1".to_owned(),
        },
        ClientMessage::MintDevicePairCode,
        ClientMessage::ListDevices,
        ClientMessage::RevokeDevice {
            device_id: "d1".to_owned(),
        },
        ClientMessage::ForgetDevice {
            device_id: "d1".to_owned(),
        },
    ];
    for msg in client_messages {
        let json = serde_json::to_string(&msg).expect("serializes");
        let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
        let InboundClientMessage::Known(back) = decoded else {
            panic!("{json} decodes as a known message");
        };
        assert_eq!(
            serde_json::to_value(&back).expect("serializes"),
            serde_json::to_value(&msg).expect("serializes"),
            "{json} round-trips"
        );
    }

    for json in [
        r#"{"type":"device_pair_pending","request_id":"r1","expires_in_secs":300}"#,
        r#"{"type":"device_pair_decided","request_id":"r1","outcome":"approved"}"#,
        r#"{"type":"device_token","device_id":"d1","token":"tok"}"#,
        r#"{"type":"device_pair_failed","reason":"no"}"#,
        r#"{"type":"pending_devices","requests":[{"request_id":"r1","name":"phone","login":"o@example.com","asked_at":"2026-10-23T10:00:00Z","approved":false}]}"#,
        r#"{"type":"device_pair_code","request_id":null,"code":"123456","expires_in_secs":120}"#,
        r#"{"type":"devices","devices":[{"device_id":"d1","name":"phone","login":"o@example.com","created_at":"2026-10-23T10:00:00Z","last_seen":null,"revoked":false,"connected":2}]}"#,
    ] {
        let value: serde_json::Value = serde_json::from_str(json).expect("valid JSON");
        let msg: DaemonMessage = serde_json::from_str(json).expect("a device message decodes");
        assert_eq!(
            serde_json::to_value(&msg).expect("serializes"),
            value,
            "{json} round-trips"
        );
    }
}

#[test]
fn an_unknown_push_kind_decodes_as_unknown() {
    let json = r#"{"type":"register_push","registration":{"kind":"carrier_pigeon","token":"x"},"needs_you":true,"finished":false,"request_id":"r"}"#;
    let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
    let InboundClientMessage::Known(ClientMessage::RegisterPush {
        registration,
        needs_you,
        finished,
        hold_at_desk,
        finished_grace_secs: _,
        request_id,
    }) = decoded
    else {
        panic!("{json} decodes as RegisterPush");
    };
    assert_eq!(registration, PushRegistration::Unknown);
    assert!(needs_you);
    assert!(!finished);
    assert!(hold_at_desk, "a registration without the switch is held");
    assert_eq!(request_id, "r");
}

#[test]
fn push_status_omits_a_missing_endpoint() {
    let msg = DaemonMessage::PushStatus {
        vapid_public_key: "BKey".to_owned(),
        endpoint: None,
        device_token: None,
        needs_you: true,
        finished: true,
        hold_at_desk: true,
        finished_grace_secs: None,
        request_id: Some("r1".to_owned()),
    };
    let value = serde_json::to_value(&msg).expect("serializes");
    assert_eq!(value["type"], "push_status");
    assert!(value.get("endpoint").is_none(), "{value}");
    let back: DaemonMessage = serde_json::from_value(value.clone()).expect("decodes");
    assert_eq!(serde_json::to_value(&back).expect("serializes"), value);
}

#[test]
fn report_presence_round_trips() {
    let msg = ClientMessage::ReportPresence { active: true };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"report_presence""#), "{json}");
    assert!(json.contains(r#""active":true"#), "{json}");
    let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
    let InboundClientMessage::Known(back) = decoded else {
        panic!("{json} decodes as a known message");
    };
    assert_eq!(
        serde_json::to_value(&back).expect("serializes"),
        serde_json::to_value(&msg).expect("serializes"),
    );
    assert_eq!(FEATURE_CLIENT_PRESENCE, "client_presence");
}

#[test]
fn register_push_without_hold_at_desk_reads_true() {
    let json = r#"{"type":"register_push","registration":{"kind":"apns","token":"a1b2c3d4e5f6","environment":"production","p256dh":"BPubKey","auth":"authsecret"},"needs_you":true,"finished":false,"request_id":"r1"}"#;
    let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
    let InboundClientMessage::Known(ClientMessage::RegisterPush { hold_at_desk, .. }) = decoded
    else {
        panic!("{json} decodes as RegisterPush");
    };
    assert!(hold_at_desk, "a phone that sends no switch is held");
}

#[test]
fn register_push_without_finished_grace_reads_none() {
    let json = r#"{"type":"register_push","registration":{"kind":"apns","token":"a1b2c3d4e5f6","environment":"production","p256dh":"BPubKey","auth":"authsecret"},"needs_you":true,"finished":true,"request_id":"r1"}"#;
    let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
    let InboundClientMessage::Known(ClientMessage::RegisterPush {
        finished_grace_secs,
        ..
    }) = decoded
    else {
        panic!("{json} decodes as RegisterPush");
    };
    assert_eq!(
        finished_grace_secs, None,
        "a phone that sends no grace takes the daemon's default"
    );
}

#[test]
fn register_push_round_trips_finished_grace() {
    let msg = ClientMessage::RegisterPush {
        registration: PushRegistration::Apns {
            token: Secret("a1b2c3d4e5f6".to_owned()),
            environment: ApnsEnvironment::Production,
            p256dh: "BPubKey".to_owned(),
            auth: Secret("authsecret".to_owned()),
        },
        needs_you: true,
        finished: true,
        hold_at_desk: true,
        finished_grace_secs: Some(20),
        request_id: "r1".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""finished_grace_secs":20"#), "{json}");
    let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
    let InboundClientMessage::Known(back) = decoded else {
        panic!("{json} decodes as a known message");
    };
    assert_eq!(
        serde_json::to_value(&back).expect("serializes"),
        serde_json::to_value(&msg).expect("serializes"),
    );

    let status = |finished_grace_secs| DaemonMessage::PushStatus {
        vapid_public_key: "BKey".to_owned(),
        endpoint: None,
        device_token: None,
        needs_you: true,
        finished: true,
        hold_at_desk: true,
        finished_grace_secs,
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_string(&status(Some(20))).expect("serializes");
    assert!(json.contains(r#""finished_grace_secs":20"#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert!(
        matches!(
            back,
            DaemonMessage::PushStatus {
                finished_grace_secs: Some(20),
                ..
            }
        ),
        "{back:?}"
    );
    let json = serde_json::to_string(&status(None)).expect("serializes");
    assert!(!json.contains("finished_grace_secs"), "{json}");
}

#[test]
fn push_status_round_trips_hold_at_desk() {
    let msg = DaemonMessage::PushStatus {
        vapid_public_key: "BKey".to_owned(),
        endpoint: None,
        device_token: None,
        needs_you: true,
        finished: false,
        hold_at_desk: false,
        finished_grace_secs: None,
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""hold_at_desk":false"#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("decodes");
    assert_eq!(
        serde_json::to_value(&back).expect("serializes"),
        serde_json::to_value(&msg).expect("serializes"),
    );
    let without: DaemonMessage = serde_json::from_str(
        r#"{"type":"push_status","vapid_public_key":"BKey","needs_you":true,"finished":false}"#,
    )
    .expect("a status without the switch decodes");
    assert!(
        matches!(
            without,
            DaemonMessage::PushStatus {
                hold_at_desk: true,
                ..
            }
        ),
        "{without:?}"
    );
}

#[test]
fn apns_push_registration_round_trips() {
    let msg = ClientMessage::RegisterPush {
        registration: PushRegistration::Apns {
            token: Secret("a1b2c3d4e5f6".to_owned()),
            environment: ApnsEnvironment::Sandbox,
            p256dh: "BPubKey".to_owned(),
            auth: Secret("authsecret".to_owned()),
        },
        needs_you: true,
        finished: false,
        hold_at_desk: true,
        finished_grace_secs: None,
        request_id: "r1".to_owned(),
    };
    let wire: serde_json::Value = serde_json::to_value(&msg).expect("serializes");
    assert_eq!(wire["registration"]["kind"], "apns");
    assert_eq!(wire["registration"]["environment"], "sandbox");
    assert_eq!(wire["registration"]["token"], "a1b2c3d4e5f6");
    assert_eq!(wire["registration"]["auth"], "authsecret");
    let json = serde_json::to_string(&msg).expect("serializes");
    let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
    let InboundClientMessage::Known(back) = decoded else {
        panic!("{json} decodes as a known message");
    };
    assert_eq!(
        serde_json::to_value(&back).expect("serializes"),
        serde_json::to_value(&msg).expect("serializes"),
    );
    let printed = format!("{msg:?}");
    assert!(!printed.contains("a1b2c3d4e5f6"), "{printed}");
    assert!(!printed.contains("authsecret"), "{printed}");
}

#[test]
fn fcm_push_registration_round_trips() {
    let msg = ClientMessage::RegisterPush {
        registration: PushRegistration::Fcm {
            token: Secret("fcmtok123".to_owned()),
            p256dh: "BPubKey".to_owned(),
            auth: Secret("authsecret".to_owned()),
        },
        needs_you: true,
        finished: false,
        hold_at_desk: true,
        finished_grace_secs: None,
        request_id: "r1".to_owned(),
    };
    let wire: serde_json::Value = serde_json::to_value(&msg).expect("serializes");
    assert_eq!(wire["registration"]["kind"], "fcm");
    assert_eq!(wire["registration"]["token"], "fcmtok123");
    assert_eq!(wire["registration"]["auth"], "authsecret");
    let json = serde_json::to_string(&msg).expect("serializes");
    let decoded = InboundClientMessage::from_json_str(&json).expect("decodes");
    let InboundClientMessage::Known(back) = decoded else {
        panic!("{json} decodes as a known message");
    };
    assert_eq!(
        serde_json::to_value(&back).expect("serializes"),
        serde_json::to_value(&msg).expect("serializes"),
    );
    let printed = format!("{msg:?}");
    assert!(!printed.contains("fcmtok123"), "{printed}");
    assert!(!printed.contains("authsecret"), "{printed}");
}

#[test]
fn an_unknown_apns_environment_decodes_as_unknown_push() {
    let json = r#"{"type":"register_push","registration":{"kind":"apns","token":"a1b2c3d4e5f6","environment":"staging","p256dh":"BPubKey","auth":"authsecret"},"needs_you":true,"finished":false,"request_id":"r"}"#;
    let decoded = InboundClientMessage::from_json_str(json).expect("decodes");
    let InboundClientMessage::Known(ClientMessage::RegisterPush {
        registration: PushRegistration::Apns { environment, .. },
        ..
    }) = decoded
    else {
        panic!("{json} decodes as an apns registration");
    };
    assert_eq!(environment, ApnsEnvironment::Unknown);
}

#[test]
fn push_notice_round_trips() {
    let notice = PushNotice {
        v: PUSH_NOTICE_VERSION,
        kind: PushNoticeKind::NeedsYou,
        title: "rustling-tulip".to_owned(),
        body: "fix the push wire".to_owned(),
        session_id: "s1".to_owned(),
        host: Some("host.tailnet.ts.net".to_owned()),
        badge: 3,
        waited_since: None,
        waiting: None,
        as_of: None,
    };
    let json = serde_json::to_string(&notice).expect("serializes");
    assert!(json.contains(r#""kind":"needs_you""#), "{json}");
    let back: PushNotice = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, notice);
    let value = serde_json::to_value(&notice).expect("serializes");
    assert_eq!(value["host"], "host.tailnet.ts.net");
    let no_host = PushNotice {
        host: None,
        ..notice.clone()
    };
    let value = serde_json::to_value(&no_host).expect("serializes");
    assert!(value.get("host").is_none(), "{value}");
    let back: PushNotice = serde_json::from_value(value).expect("decodes");
    assert_eq!(back, no_host);
}

#[test]
fn a_cleared_push_notice_round_trips() {
    let notice = PushNotice {
        v: PUSH_NOTICE_VERSION,
        kind: PushNoticeKind::Cleared,
        title: String::new(),
        body: String::new(),
        session_id: "s1".to_owned(),
        host: Some("host.tailnet.ts.net".to_owned()),
        badge: 2,
        waited_since: None,
        waiting: None,
        as_of: None,
    };
    let json = serde_json::to_string(&notice).expect("serializes");
    assert!(json.contains(r#""kind":"cleared""#), "{json}");
    let back: PushNotice = serde_json::from_str(&json).expect("decodes");
    assert_eq!(back, notice);
}

#[test]
fn push_notice_waited_since_round_trips_on_needs_you_and_cleared() {
    let since: DateTime<Utc> = "2026-11-14T12:00:00Z".parse().expect("a timestamp");
    for kind in [PushNoticeKind::NeedsYou, PushNoticeKind::Cleared] {
        let without = PushNotice {
            v: PUSH_NOTICE_VERSION,
            kind,
            title: String::new(),
            body: String::new(),
            session_id: "s1".to_owned(),
            host: None,
            badge: 1,
            waited_since: None,
            waiting: None,
            as_of: None,
        };
        let value = serde_json::to_value(&without).expect("serializes");
        assert!(value.get("waited_since").is_none(), "{value}");
        let back: PushNotice = serde_json::from_value(value).expect("decodes");
        assert_eq!(back, without);

        let with = PushNotice {
            waited_since: Some(since),
            ..without
        };
        let value = serde_json::to_value(&with).expect("serializes");
        assert_eq!(value["waited_since"], "2026-11-14T12:00:00Z");
        let back: PushNotice = serde_json::from_value(value).expect("decodes");
        assert_eq!(back, with);
    }
}

#[test]
fn push_notice_waiting_and_as_of_round_trip_with_and_without() {
    let as_of: DateTime<Utc> = "2026-11-14T12:07:00.123456789Z"
        .parse()
        .expect("a timestamp");
    let without = PushNotice {
        v: PUSH_NOTICE_VERSION,
        kind: PushNoticeKind::Cleared,
        title: String::new(),
        body: String::new(),
        session_id: "s1".to_owned(),
        host: Some("host.tailnet.ts.net".to_owned()),
        badge: 1,
        waited_since: None,
        waiting: None,
        as_of: None,
    };
    let value = serde_json::to_value(&without).expect("serializes");
    assert!(value.get("waiting").is_none(), "{value}");
    assert!(value.get("as_of").is_none(), "{value}");
    let back: PushNotice = serde_json::from_value(value).expect("decodes");
    assert_eq!(back, without);

    let with = PushNotice {
        waiting: Some(vec!["s2".to_owned(), "s3".to_owned()]),
        as_of: Some(as_of),
        ..without
    };
    let value = serde_json::to_value(&with).expect("serializes");
    assert_eq!(value["waiting"], serde_json::json!(["s2", "s3"]));
    assert_eq!(value["as_of"], "2026-11-14T12:07:00.123456789Z");
    let back: PushNotice = serde_json::from_value(value).expect("decodes");
    assert_eq!(back, with, "as_of keeps its nanoseconds");

    let empty = PushNotice {
        waiting: Some(Vec::new()),
        ..with
    };
    let value = serde_json::to_value(&empty).expect("serializes");
    assert_eq!(
        value["waiting"],
        serde_json::json!([]),
        "an empty list is sent"
    );
    let back: PushNotice = serde_json::from_value(value).expect("decodes");
    assert_eq!(back, empty);
}

#[test]
fn a_push_notice_without_waited_since_still_decodes() {
    let json =
        r#"{"v":1,"kind":"needs_you","title":"Needs you","body":"b","session_id":"s1","badge":1}"#;
    let notice: PushNotice = serde_json::from_str(json).expect("decodes");
    assert_eq!(notice.kind, PushNoticeKind::NeedsYou);
    assert_eq!(notice.waited_since, None);
}

#[test]
fn an_unknown_push_notice_kind_decodes_as_unknown() {
    let json = r#"{"v":1,"kind":"stopped","title":"t","body":"b","session_id":"s1","badge":0}"#;
    let notice: PushNotice = serde_json::from_str(json).expect("decodes");
    assert_eq!(notice.kind, PushNoticeKind::Unknown);
    assert_eq!(notice.host, None, "a notice without a host has none");
}

#[test]
fn push_status_without_device_token_decodes() {
    let without: DaemonMessage = serde_json::from_str(
        r#"{"type":"push_status","vapid_public_key":"BKey","needs_you":true,"finished":false}"#,
    )
    .expect("a status without a device token decodes");
    let DaemonMessage::PushStatus { device_token, .. } = without else {
        panic!("want PushStatus");
    };
    assert_eq!(device_token, None);
    let msg = DaemonMessage::PushStatus {
        vapid_public_key: "BKey".to_owned(),
        endpoint: None,
        device_token: Some(Secret("tok123".to_owned())),
        needs_you: true,
        finished: false,
        hold_at_desk: true,
        finished_grace_secs: None,
        request_id: None,
    };
    let value = serde_json::to_value(&msg).expect("serializes");
    assert_eq!(value["device_token"], "tok123");
    let printed = format!("{msg:?}");
    assert!(!printed.contains("tok123"), "{printed}");
}

#[test]
fn device_info_connected_defaults_to_zero() {
    let info: DeviceInfo = serde_json::from_str(
        r#"{"device_id":"d1","name":"phone","login":"o@example.com","created_at":"2026-10-23T10:00:00Z","last_seen":null,"revoked":true}"#,
    )
    .expect("a device without the count decodes");
    assert_eq!(info.connected, 0);
    assert!(info.revoked);
    assert_eq!(FEATURE_DEVICE_BLOCK, "device_block");
}

#[test]
fn an_unknown_device_pair_outcome_decodes_as_unknown() {
    let msg: DaemonMessage = serde_json::from_str(
        r#"{"type":"device_pair_decided","request_id":"r1","outcome":"teleported"}"#,
    )
    .expect("an outcome a newer daemon invented still decodes");
    assert!(
        matches!(
            msg,
            DaemonMessage::DevicePairDecided {
                outcome: DevicePairOutcome::Unknown,
                ..
            }
        ),
        "{msg:?}"
    );
}

#[test]
fn secret_debug_does_not_print_the_value() {
    let redeem = ClientMessage::DevicePairRedeem {
        request_id: "r1".to_owned(),
        code: Secret("246810".to_owned()),
    };
    let printed = format!("{redeem:?}");
    assert!(
        !printed.contains("246810"),
        "the code does not print: {printed}"
    );
    assert!(printed.contains("<redacted>"), "{printed}");

    let token = DaemonMessage::DeviceToken {
        device_id: "d1".to_owned(),
        token: Secret("tok-abcdef".to_owned()),
    };
    let printed = format!("{token:?}");
    assert!(
        !printed.contains("tok-abcdef"),
        "the token does not print: {printed}"
    );
    assert!(printed.contains("<redacted>"), "{printed}");
}

#[test]
fn secret_serializes_as_a_bare_string() {
    let json = r#"{"type":"device_pair_redeem","request_id":"r","code":"123456"}"#;
    let decoded: ClientMessage = serde_json::from_str(json).expect("a bare code string decodes");
    let ClientMessage::DevicePairRedeem { request_id, code } = decoded else {
        panic!("{json} decodes as a redeem");
    };
    assert_eq!(request_id, "r");
    assert_eq!(code.0, "123456", "the code survives the wire unchanged");
    assert_eq!(
        serde_json::to_string(&ClientMessage::DevicePairRedeem { request_id, code })
            .expect("serializes"),
        json,
        "and re-encodes as the same bare string"
    );
}

#[test]
fn a_workspace_entry_defaults_to_not_watching_its_file() {
    let entry: WorkspaceEntry =
        serde_json::from_str(r#"{"id":"w1","name":"ws","member_repo_ids":[]}"#)
            .expect("an entry without the field decodes");
    assert!(
        !entry.watch_vscode_workspace,
        "a workspace written before watching existed is not watched"
    );
    let json = serde_json::to_string(&entry).expect("serializes");
    let back: WorkspaceEntry = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, entry);

    let watched = WorkspaceEntry {
        watch_vscode_workspace: true,
        ..entry
    };
    let json = serde_json::to_string(&watched).expect("serializes");
    let back: WorkspaceEntry = serde_json::from_str(&json).expect("round-trips");
    assert!(back.watch_vscode_workspace, "the flag survives the wire");
}

#[test]
fn appearance_normalizes_colours_and_drops_blanks() {
    let normalized = AppearanceOverrides {
        accent_color: Some(" #ABCDEF ".to_owned()),
        terminal_background_color: Some(String::new()),
        terminal_frame_color: Some("#0a0B0c".to_owned()),
        terminal_font_family: Some("   ".to_owned()),
        terminal_font_size: Some(8),
        terminal_font_bold: Some(true),
        terminal_font_weight: Some(600),
        terminal_frame_width: None,
    }
    .normalized()
    .expect("valid");
    assert_eq!(
        normalized,
        AppearanceOverrides {
            accent_color: Some("#abcdef".to_owned()),
            terminal_frame_color: Some("#0a0b0c".to_owned()),
            terminal_font_size: Some(8),
            terminal_font_bold: Some(true),
            terminal_font_weight: Some(600),
            ..AppearanceOverrides::default()
        },
        "blank colours and families are unset"
    );
    let family = AppearanceOverrides {
        terminal_font_family: Some("  Fira Code ".to_owned()),
        terminal_font_size: Some(32),
        ..AppearanceOverrides::default()
    }
    .normalized()
    .expect("valid");
    assert_eq!(family.terminal_font_family.as_deref(), Some("Fira Code"));
    assert_eq!(family.terminal_font_size, Some(32));
}

#[test]
fn appearance_weight_round_trips_and_an_unoffered_weight_is_unset() {
    let medium = AppearanceOverrides {
        terminal_font_weight: Some(500),
        ..AppearanceOverrides::default()
    };
    let json = serde_json::to_string(&medium).expect("serializes");
    let back: AppearanceOverrides = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, medium);
    assert_eq!(back.normalized().expect("valid"), medium);

    let older: AppearanceOverrides =
        serde_json::from_str(r#"{"terminal_font_bold": true}"#).expect("decodes");
    assert_eq!(
        older.terminal_font_weight, None,
        "a missing weight is unset"
    );
    assert_eq!(older.terminal_font_bold, Some(true));

    for weight in [0, 300, 450, 800, 900] {
        let odd = AppearanceOverrides {
            terminal_font_weight: Some(weight),
            ..AppearanceOverrides::default()
        };
        assert_eq!(
            odd.normalized().expect("valid").terminal_font_weight,
            None,
            "weight {weight}"
        );
    }
    for weight in TERMINAL_FONT_WEIGHTS {
        let offered = AppearanceOverrides {
            terminal_font_weight: Some(weight),
            ..AppearanceOverrides::default()
        };
        assert_eq!(
            offered.normalized().expect("valid").terminal_font_weight,
            Some(weight)
        );
    }
}

#[test]
fn appearance_refuses_bad_hex_and_sizes_out_of_range() {
    for bad in ["blue", "#abc", "abcdef", "#abcdeg", "#abcdef0", "#+bcdef"] {
        let error = AppearanceOverrides {
            accent_color: Some(bad.to_owned()),
            ..AppearanceOverrides::default()
        }
        .normalized();
        assert_eq!(
            error,
            Err(AppearanceError::Color {
                field: "accent color",
                value: bad.to_owned(),
            }),
            "{bad:?} is not #RRGGBB"
        );
    }
    let frame = AppearanceOverrides {
        terminal_frame_color: Some("#12".to_owned()),
        ..AppearanceOverrides::default()
    }
    .normalized()
    .expect_err("not #RRGGBB");
    assert_eq!(
        frame.to_string(),
        "terminal frame color must use #RRGGBB format"
    );
    for size in [7, 33] {
        let error = AppearanceOverrides {
            terminal_font_size: Some(size),
            ..AppearanceOverrides::default()
        }
        .normalized()
        .expect_err("out of range");
        assert_eq!(error, AppearanceError::FontSize(size));
        assert_eq!(
            error.to_string(),
            "terminal font size must be between 8 and 32"
        );
    }
}

#[test]
fn normalized_keeps_a_frame_width_of_zero_or_six() {
    for width in [0, 6] {
        let own = AppearanceOverrides {
            terminal_frame_width: Some(width),
            ..AppearanceOverrides::default()
        };
        assert_eq!(own.normalized().expect("in range"), own, "width {width}");
    }
}

#[test]
fn normalized_refuses_a_frame_width_past_six() {
    let error = AppearanceOverrides {
        terminal_frame_width: Some(7),
        ..AppearanceOverrides::default()
    }
    .normalized();
    assert_eq!(error, Err(AppearanceError::FrameWidth(7)));
    assert_eq!(
        AppearanceError::FrameWidth(7).to_string(),
        "terminal frame width must be between 0 and 6"
    );
}

#[test]
fn appearance_without_a_frame_width_decodes_unset() {
    let older: AppearanceOverrides =
        serde_json::from_str(r##"{"accent_color": "#123456"}"##).expect("decodes");
    assert_eq!(older.terminal_frame_width, None);
    assert_eq!(older.accent_color.as_deref(), Some("#123456"));
}

#[test]
fn appearance_reports_a_bad_colour_before_a_bad_size() {
    let error = AppearanceOverrides {
        accent_color: Some("blue".to_owned()),
        terminal_font_size: Some(40),
        ..AppearanceOverrides::default()
    }
    .normalized()
    .expect_err("both fields are invalid");
    assert_eq!(error.to_string(), "accent color must use #RRGGBB format");
}

#[test]
fn set_session_appearance_request_id_is_optional_and_round_trips() {
    let decoded: ClientMessage = serde_json::from_str(
        r#"{"type":"set_session_appearance","session_id":"s1","appearance":{}}"#,
    )
    .expect("a message without request_id decodes");
    assert!(matches!(
        decoded,
        ClientMessage::SetSessionAppearance {
            request_id: None,
            ..
        }
    ));
    let msg = ClientMessage::SetSessionAppearance {
        session_id: "s1".to_owned(),
        appearance: AppearanceOverrides::default(),
        request_id: Some("req-7".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""request_id":"req-7""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(
        back,
        ClientMessage::SetSessionAppearance { request_id: Some(id), .. } if id == "req-7"
    ));
}
