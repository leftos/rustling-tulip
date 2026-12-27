//! Tests of older repo and tab entries, viewer and follow tabs, and inbound message decoding.

use chrono::Utc;

use super::super::*;

#[test]
fn repo_entry_decodes_without_last_agent() {
    // Existing state.json files lack `last_agent`; serde default must
    // produce `None` so the daemon can load them after the version bump.
    let legacy = r#"{
            "id": "r1",
            "name": "yaat",
            "path": "X:/dev/yaat",
            "default_branch": "main"
        }"#;
    let repo: RepoEntry = serde_json::from_str(legacy).expect("parse legacy repo");
    assert_eq!(repo.last_agent, None);
    assert!(repo.default_use_worktree, "default_use_worktree default");
    assert!(repo.is_git, "an entry without is_git reads as a git repo");
    assert!(repo.last_spawn_config.is_none());
}

#[test]
fn workspace_entry_decodes_without_last_spawn_config() {
    // Existing state.json workspace entries lack `last_spawn_config`;
    // serde default must produce `None` so legacy state files still load.
    let legacy = r#"{
            "id": "ws1",
            "name": "fullstack",
            "member_repo_ids": ["r1","r2"]
        }"#;
    let ws: WorkspaceEntry = serde_json::from_str(legacy).expect("parse legacy workspace");
    assert!(ws.last_spawn_config.is_none());
    assert!(ws.linked_vscode_workspace.is_none());
    assert!(ws.default_use_worktree);
}

#[test]
fn tab_entry_legacy_grid_field_migrates_to_content_grid() {
    // Old state.json files (pre-PROTOCOL_VERSION 8) wrote `grid` at the
    // top level. The custom Deserialize impl must keep loading those.
    let legacy = r#"{
            "id": "tab-1",
            "name": "Main",
            "grid": {"kind":"pane","pane_id":"p1","session_id":"s1"},
            "created_at": "2024-01-01T00:00:00Z"
        }"#;
    let tab: TabEntry = serde_json::from_str(legacy).expect("parse legacy");
    let TabContent::Grid { grid } = &tab.content else {
        panic!("expected grid variant");
    };
    match grid {
        GridNode::Pane {
            pane_id,
            session_id,
            ..
        } => {
            assert_eq!(pane_id, "p1");
            assert_eq!(session_id.as_deref(), Some("s1"));
        }
        GridNode::Split { .. } => panic!("expected pane"),
    }
}

#[test]
fn tab_entry_modern_content_field_loads_directly() {
    let modern = r#"{
            "id": "tab-2",
            "name": "Modern",
            "content": {"kind":"grid","grid":{"kind":"pane","pane_id":"px","session_id":null}},
            "created_at": "2024-01-01T00:00:00Z"
        }"#;
    let tab: TabEntry = serde_json::from_str(modern).expect("parse modern");
    let TabContent::Grid { grid } = &tab.content else {
        panic!("expected grid variant");
    };
    assert!(matches!(grid, GridNode::Pane { pane_id, .. } if pane_id == "px"));
}

#[test]
fn a_viewer_tab_round_trips() {
    let tab = TabEntry {
        id: "tab-v".to_string(),
        name: "a.md".to_string(),
        content: TabContent::Viewer {
            path: "C:\\notes\\a.md".to_string(),
        },
        created_at: Utc::now(),
        picked_layout: None,
    };
    let json = serde_json::to_string(&tab).expect("serialize");
    assert!(json.contains(r#""kind":"viewer""#), "{json}");
    let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, tab);
    assert!(back.grid().is_none(), "a viewer tab has no grid");
    assert!(back.grid_mut().is_none(), "a viewer tab has no grid");

    let open = ClientMessage::OpenViewerTab {
        id: "open-1".to_string(),
        path: "C:\\notes\\a.md".to_string(),
    };
    let json = serde_json::to_string(&open).expect("serialize");
    assert!(json.contains(r#""type":"open_viewer_tab""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::OpenViewerTab { id, path } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");
    assert_eq!(path, "C:\\notes\\a.md");

    let opened = DaemonMessage::ViewerTabOpened {
        id: "open-1".to_string(),
        tab_id: "tab-v".to_string(),
    };
    let json = serde_json::to_string(&opened).expect("serialize");
    assert!(json.contains(r#""type":"viewer_tab_opened""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::ViewerTabOpened { id, tab_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");
    assert_eq!(tab_id, "tab-v");
}

fn file_source() -> FollowSource {
    FollowSource::File {
        session_id: "s1".to_string(),
        path: "logs/build.log".to_string(),
    }
}

#[test]
fn a_follow_tab_round_trips_with_and_without_a_host() {
    for host in [None, Some("ssh:devbox".to_string())] {
        let tab = TabEntry {
            id: "tab-f".to_string(),
            name: "build.log".to_string(),
            content: TabContent::Follow {
                source: file_source(),
                host: host.clone(),
            },
            created_at: Utc::now(),
            picked_layout: None,
        };
        let json = serde_json::to_string(&tab).expect("serialize");
        assert!(json.contains(r#""kind":"follow""#), "{json}");
        assert!(json.contains(r#""source":{"kind":"file""#), "{json}");
        assert_eq!(json.contains(r#""host""#), host.is_some(), "{json}");
        let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(back, tab);
        assert!(back.grid().is_none(), "a follow tab has no grid");
        assert!(back.grid_mut().is_none(), "a follow tab has no grid");
    }
}

#[test]
fn a_follow_source_this_build_does_not_know_decodes_as_unknown() {
    let json = r#"{"type":"tab_updated","tab":{"id":"tab-f","name":"gate","content":{"kind":"follow","source":{"kind":"gate_run","run_id":"r1"},"host":"ssh:devbox"},"created_at":"2026-01-01T00:00:00Z"}}"#;
    let msg: DaemonMessage = serde_json::from_str(json).expect("the message still decodes");
    let DaemonMessage::TabUpdated { tab } = msg else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(
        tab.content,
        TabContent::Follow {
            source: FollowSource::Unknown,
            host: Some("ssh:devbox".to_string()),
        }
    );
}

#[test]
fn a_gate_log_follow_source_round_trips() {
    let started: chrono::DateTime<Utc> = "2026-10-01T11:00:00.5Z".parse().expect("a moment");
    let source = FollowSource::GateLog { pid: 4242, started };
    let json = serde_json::to_string(&source).expect("serialize");
    assert!(json.contains(r#""kind":"gate_log""#), "{json}");
    assert!(json.contains(r#""pid":4242"#), "{json}");
    let back: FollowSource = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, source);
    let tab = TabEntry {
        id: "tab-g".to_string(),
        name: "cargo nextest run".to_string(),
        content: TabContent::Follow { source, host: None },
        created_at: Utc::now(),
        picked_layout: None,
    };
    let json = serde_json::to_string(&tab).expect("serialize");
    assert!(json.contains(r#""source":{"kind":"gate_log""#), "{json}");
    let back: TabEntry = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, tab);
}

#[test]
fn open_follow_tab_and_follow_tab_opened_round_trip() {
    let open = ClientMessage::OpenFollowTab {
        id: "open-f".to_string(),
        source: file_source(),
        host: Some("ssh:devbox".to_string()),
        name: Some("cargo nextest run".to_string()),
    };
    let json = serde_json::to_string(&open).expect("serialize");
    assert!(json.contains(r#""type":"open_follow_tab""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::OpenFollowTab {
        id,
        source,
        host,
        name,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-f");
    assert_eq!(source, file_source());
    assert_eq!(host.as_deref(), Some("ssh:devbox"));
    assert_eq!(name.as_deref(), Some("cargo nextest run"));

    let opened = DaemonMessage::FollowTabOpened {
        id: "open-f".to_string(),
        tab_id: "tab-f".to_string(),
    };
    let json = serde_json::to_string(&opened).expect("serialize");
    assert!(json.contains(r#""type":"follow_tab_opened""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::FollowTabOpened { id, tab_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-f");
    assert_eq!(tab_id, "tab-f");
}

#[test]
fn an_open_follow_tab_without_a_name_decodes_and_leaves_it_out() {
    let json = r#"{"type":"open_follow_tab","id":"open-g","source":{"kind":"gate_log","pid":4242,"started":"2026-10-01T11:00:00.5Z"}}"#;
    let msg: ClientMessage = serde_json::from_str(json).expect("an older client's open decodes");
    let ClientMessage::OpenFollowTab { host, name, .. } = &msg else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(*host, None);
    assert_eq!(*name, None);
    let back = serde_json::to_string(&msg).expect("serialize");
    assert!(!back.contains("name"), "no name, no field: {back}");
}

#[test]
fn tab_entry_missing_both_fields_errors() {
    let bad = r#"{"id":"x","name":"x","created_at":"2024-01-01T00:00:00Z"}"#;
    let res: Result<TabEntry, _> = serde_json::from_str(bad);
    assert!(res.is_err());
}

#[test]
fn hello_decodes_with_scalar_only() {
    // A v15-era client predates `protocol_versions`. Its Hello carries
    // only the scalar; `#[serde(default)]` on the new vec keeps the
    // message decodable by post-Phase-A daemons.
    let legacy = r#"{
            "type": "hello",
            "protocol_version": 15,
            "auth_token": "abc"
        }"#;
    let parsed: ClientMessage = serde_json::from_str(legacy).expect("parse legacy hello");
    match parsed {
        ClientMessage::Hello {
            protocol_version,
            protocol_versions,
            auth_token,
            ..
        } => {
            assert_eq!(protocol_version, 15);
            assert_eq!(protocol_versions, Vec::<u32>::new());
            assert_eq!(auth_token, "abc");
        }
        _ => panic!("expected Hello"),
    }
}

#[test]
fn hello_decodes_with_range_field() {
    let new_shape = r#"{
            "type": "hello",
            "protocol_version": 16,
            "protocol_versions": [16, 15],
            "auth_token": "abc"
        }"#;
    let parsed: ClientMessage = serde_json::from_str(new_shape).expect("parse new hello");
    match parsed {
        ClientMessage::Hello {
            protocol_version,
            protocol_versions,
            ..
        } => {
            assert_eq!(protocol_version, 16);
            assert_eq!(protocol_versions, vec![16, 15]);
        }
        _ => panic!("expected Hello"),
    }
}

#[test]
fn welcome_decodes_with_scalar_only() {
    // A v15-era daemon sends Welcome without `supported_versions`. The
    // new client still decodes it via `#[serde(default)]`.
    let legacy = r#"{"type":"welcome","protocol_version":15}"#;
    let parsed: DaemonMessage = serde_json::from_str(legacy).expect("parse legacy welcome");
    match parsed {
        DaemonMessage::Welcome {
            protocol_version,
            supported_versions,
            ..
        } => {
            assert_eq!(protocol_version, 15);
            assert_eq!(supported_versions, Vec::<u32>::new());
        }
        _ => panic!("expected Welcome"),
    }
}

#[test]
fn inbound_client_message_known_passes_through() {
    let json = r#"{"type":"list_repos"}"#;
    let parsed = InboundClientMessage::from_json_str(json).expect("parse");
    let InboundClientMessage::Known(ClientMessage::ListRepos) = parsed else {
        panic!("expected Known(ListRepos), got {parsed:?}");
    };
}

#[test]
fn inbound_client_message_unknown_tag_captures_payload() {
    // A future v(N+1) message type that the current daemon has never
    // seen. The wrapper preserves the type_tag and the raw JSON so
    // diagnostics can log what got ignored.
    let json = r#"{"type":"future_only_message","new_field":42}"#;
    let parsed = InboundClientMessage::from_json_str(json).expect("parse");
    let InboundClientMessage::Unknown { type_tag, raw } = parsed else {
        panic!("expected Unknown, got {parsed:?}");
    };
    assert_eq!(type_tag, "future_only_message");
    assert_eq!(
        raw.get("new_field").and_then(serde_json::Value::as_i64),
        Some(42)
    );
}

#[test]
fn inbound_client_message_missing_type_field_captures_marker() {
    let json = r#"{"some_field":"value"}"#;
    let parsed = InboundClientMessage::from_json_str(json).expect("parse");
    let InboundClientMessage::Unknown { type_tag, .. } = parsed else {
        panic!("expected Unknown");
    };
    assert_eq!(type_tag, "<missing-type>");
}

#[test]
fn inbound_client_message_invalid_json_errors() {
    let res = InboundClientMessage::from_json_str("not json");
    assert!(res.is_err());
}

#[test]
fn inbound_daemon_message_unknown_tag_captures_payload() {
    let json = r#"{"type":"future_only_broadcast","detail":"hi"}"#;
    let parsed = InboundDaemonMessage::from_json_str(json).expect("parse");
    let InboundDaemonMessage::Unknown { type_tag, .. } = parsed else {
        panic!("expected Unknown");
    };
    assert_eq!(type_tag, "future_only_broadcast");
}
