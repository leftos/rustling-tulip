//! Tests of tab layout requests, pane moves and follows, host layouts, host sessions, updates
//! and uploads.

use super::super::*;
use super::support::sample_tab;

/// The tab-layout requests, each carrying `request_id`.
fn tab_layout_requests(request_id: Option<&str>) -> [ClientMessage; 12] {
    let request_id = request_id.map(str::to_owned);
    [
        ClientMessage::SplitPane {
            tab_id: "t1".to_owned(),
            pane_id: "p1".to_owned(),
            direction: SplitDirection::Vertical,
            place: SplitPlace::Second,
            touch: false,
            new_session_id: None,
            host: None,
            follow: None,
            request_id: request_id.clone(),
        },
        ClientMessage::CreateTab {
            name: None,
            initial_session_id: Some("s1".to_owned()),
            host: None,
            follow: None,
            request_id: request_id.clone(),
        },
        ClientMessage::ForgetHostSessions {
            host: "ssh:devbox".to_owned(),
            session_ids: vec!["s1".to_owned()],
            all: false,
            request_id: request_id.clone(),
        },
        ClientMessage::RebindHostSessions {
            host: "ssh:devbox".to_owned(),
            rebinds: vec![HostRebind {
                old_id: "s1".to_owned(),
                new_id: "s2".to_owned(),
            }],
            request_id: request_id.clone(),
        },
        ClientMessage::RehostPanes {
            from: "ssh:devbox".to_owned(),
            to: Some("tailnet:laptop".to_owned()),
            session_ids: vec!["s1".to_owned()],
            request_id: request_id.clone(),
        },
        ClientMessage::UnbindHostPanes {
            host: Some("ssh:devbox".to_owned()),
            request_id: request_id.clone(),
        },
        ClientMessage::BindHostSessions {
            host: Some("ssh:devbox".to_owned()),
            session_ids: vec!["s1".to_owned()],
            arrangement: HostArrangement::Auto {
                layout: RearrangeLayout::Grid {
                    cols: 0,
                    aspect: None,
                },
                max_per_tab: Some(4),
            },
            request_id: request_id.clone(),
        },
        ClientMessage::MergeTabs {
            tab_ids: vec!["t1".to_owned(), "t2".to_owned()],
            name: None,
            layout: MergeLayout::TileVertical,
            request_id: request_id.clone(),
        },
        ClientMessage::MovePane {
            src_tab_id: "t1".to_owned(),
            src_pane_id: "p1".to_owned(),
            dst_tab_id: "t2".to_owned(),
            dst_pane_id: "p2".to_owned(),
            edge: PaneDropEdge::Replace,
            touch: false,
            request_id: request_id.clone(),
        },
        ClientMessage::SwapPanes {
            src_tab_id: "t1".to_owned(),
            src_pane_id: "p1".to_owned(),
            dst_tab_id: "t2".to_owned(),
            dst_pane_id: "p2".to_owned(),
            request_id: request_id.clone(),
        },
        ClientMessage::ReorderTabs {
            ordered_ids: vec!["t2".to_owned(), "t1".to_owned()],
            request_id: request_id.clone(),
        },
        ClientMessage::ExtractToNewTab {
            source_tab_id: "t1".to_owned(),
            pane_ids: vec!["p1".to_owned()],
            name: None,
            layout: None,
            request_id,
        },
    ]
}

fn tab_layout_request_id(msg: &ClientMessage) -> Option<&str> {
    match msg {
        ClientMessage::SplitPane { request_id, .. }
        | ClientMessage::CreateTab { request_id, .. }
        | ClientMessage::MergeTabs { request_id, .. }
        | ClientMessage::MovePane { request_id, .. }
        | ClientMessage::SwapPanes { request_id, .. }
        | ClientMessage::ReorderTabs { request_id, .. }
        | ClientMessage::ExtractToNewTab { request_id, .. }
        | ClientMessage::ForgetHostSessions { request_id, .. }
        | ClientMessage::RebindHostSessions { request_id, .. }
        | ClientMessage::RehostPanes { request_id, .. }
        | ClientMessage::UnbindHostPanes { request_id, .. }
        | ClientMessage::BindHostSessions { request_id, .. } => request_id.as_deref(),
        other => panic!("not a tab-layout request: {other:?}"),
    }
}

#[test]
fn tab_layout_request_id_is_optional_and_round_trips() {
    for msg in tab_layout_requests(None) {
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(!json.contains("request_id"), "None is omitted: {json}");
        let back: ClientMessage =
            serde_json::from_str(&json).expect("a request without request_id decodes");
        assert_eq!(tab_layout_request_id(&back), None, "{json}");
    }
    for msg in tab_layout_requests(Some("req-9")) {
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""request_id":"req-9""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(tab_layout_request_id(&back), Some("req-9"), "{json}");
    }
    let old: ClientMessage =
        serde_json::from_str(r#"{"type":"create_tab","name":null,"initial_session_id":null}"#)
            .expect("an older client's create_tab decodes");
    assert_eq!(tab_layout_request_id(&old), None);
}

#[test]
fn move_pane_touch_flag_is_optional_and_defaults_false() {
    let decoded: ClientMessage = serde_json::from_str(
        r#"{"type":"move_pane","src_tab_id":"t1","src_pane_id":"p1","dst_tab_id":"t2","dst_pane_id":"p2","edge":"right"}"#,
    )
    .expect("a move without touch decodes");
    assert!(matches!(
        decoded,
        ClientMessage::MovePane { touch: false, .. }
    ));

    let mut msg = ClientMessage::MovePane {
        src_tab_id: "t1".to_owned(),
        src_pane_id: "p1".to_owned(),
        dst_tab_id: "t2".to_owned(),
        dst_pane_id: "p2".to_owned(),
        edge: PaneDropEdge::Right,
        touch: true,
        request_id: None,
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""touch":true"#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(back, ClientMessage::MovePane { touch: true, .. }));

    let ClientMessage::MovePane { touch, .. } = &mut msg else {
        panic!("built a move_pane");
    };
    *touch = false;
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(!json.contains("touch"), "false is omitted: {json}");
}

#[test]
fn grid_node_pane_host_defaults_to_none_and_round_trips() {
    let node: GridNode =
        serde_json::from_str(r#"{"kind":"pane","pane_id":"p1","session_id":"s1"}"#)
            .expect("a pane without host decodes");
    assert!(
        matches!(&node, GridNode::Pane { host: None, .. }),
        "{node:?}"
    );
    let json = serde_json::to_string(&node).expect("serializes");
    assert!(!json.contains("host"), "None is omitted: {json}");

    let foreign = GridNode::Pane {
        pane_id: "p2".to_owned(),
        session_id: Some("s2".to_owned()),
        host: Some("ssh:devbox".to_owned()),
        follow: None,
    };
    let json = serde_json::to_string(&foreign).expect("serializes");
    assert!(json.contains(r#""host":"ssh:devbox""#), "{json}");
    let back: GridNode = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, foreign);
}

#[test]
fn pane_follow_round_trips_and_absent_follow_is_omitted() {
    let following = GridNode::Pane {
        pane_id: "p1".to_owned(),
        session_id: None,
        host: None,
        follow: Some(PaneFollow::DispatchRun {
            run_id: "run-1".to_owned(),
        }),
    };
    let json = serde_json::to_string(&following).expect("serializes");
    assert!(
        json.contains(r#""follow":{"kind":"dispatch_run","run_id":"run-1"}"#),
        "{json}"
    );
    let back: GridNode = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, following);

    let plain = GridNode::Pane {
        pane_id: "p2".to_owned(),
        session_id: Some("s2".to_owned()),
        host: None,
        follow: None,
    };
    let json = serde_json::to_string(&plain).expect("serializes");
    assert!(!json.contains("follow"), "None is omitted: {json}");
}

#[test]
fn unknown_pane_follow_kind_decodes_as_unknown() {
    let node: GridNode = serde_json::from_str(
        r#"{"kind":"pane","pane_id":"p1","follow":{"kind":"hologram","id":"x"}}"#,
    )
    .expect("a pane with an unknown follow kind still decodes");
    let GridNode::Pane {
        pane_id, follow, ..
    } = node
    else {
        panic!("a pane decodes as a pane");
    };
    assert_eq!(pane_id, "p1");
    assert_eq!(follow, Some(PaneFollow::Unknown));
    assert_eq!(
        serde_json::to_string(&PaneFollow::Unknown).expect("an unknown follow serializes"),
        r#"{"kind":"unknown"}"#,
        "an unknown follow is written back by its kind alone, losing a newer follow's fields"
    );
}

#[test]
fn run_subagent_pane_follow_round_trips() {
    let follow = PaneFollow::RunSubagent {
        run_id: "r1".to_owned(),
        agent_id: "a1".to_owned(),
    };
    let json = serde_json::to_string(&follow).expect("serializes");
    assert_eq!(
        json,
        r#"{"kind":"run_subagent","run_id":"r1","agent_id":"a1"}"#
    );
    let back: PaneFollow = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, follow);
}

#[test]
fn pane_follow_subagent_round_trips() {
    let follow = PaneFollow::Subagent {
        session_id: "s1".to_owned(),
        agent_id: "a1b2".to_owned(),
    };
    let json = serde_json::to_string(&follow).expect("serializes");
    assert_eq!(
        json,
        r#"{"kind":"subagent","session_id":"s1","agent_id":"a1b2"}"#
    );
    let back: PaneFollow = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, follow);
}

#[test]
fn create_tab_split_and_replace_default_follow_to_none() {
    let messages = [
        r#"{"type":"create_tab","name":null,"initial_session_id":"s1"}"#,
        r#"{"type":"split_pane","tab_id":"t","pane_id":"p","direction":"horizontal","place":"second","new_session_id":null}"#,
        r#"{"type":"replace_pane_session","tab_id":"t","pane_id":"p","session_id":"s1"}"#,
    ];
    for json in messages {
        let msg: ClientMessage = serde_json::from_str(json).expect(json);
        let follow = match msg {
            ClientMessage::CreateTab { follow, .. }
            | ClientMessage::SplitPane { follow, .. }
            | ClientMessage::ReplacePaneSession { follow, .. } => follow,
            other => panic!("unexpected message {other:?}"),
        };
        assert_eq!(follow, None, "{json}");
    }
}

/// `CreateTab`, `SplitPane` and `ReplacePaneSession`, each naming `host`.
fn host_tab_requests(host: Option<&str>) -> [ClientMessage; 3] {
    let host = host.map(str::to_owned);
    [
        ClientMessage::CreateTab {
            name: None,
            initial_session_id: Some("s1".to_owned()),
            host: host.clone(),
            request_id: None,
            follow: None,
        },
        ClientMessage::SplitPane {
            tab_id: "t1".to_owned(),
            pane_id: "p1".to_owned(),
            direction: SplitDirection::Vertical,
            place: SplitPlace::Second,
            touch: false,
            new_session_id: Some("s2".to_owned()),
            host: host.clone(),
            request_id: None,
            follow: None,
        },
        ClientMessage::ReplacePaneSession {
            tab_id: "t1".to_owned(),
            pane_id: "p1".to_owned(),
            session_id: Some("s3".to_owned()),
            host,
            follow: None,
        },
    ]
}

fn tab_request_host(msg: &ClientMessage) -> Option<&str> {
    match msg {
        ClientMessage::CreateTab { host, .. }
        | ClientMessage::SplitPane { host, .. }
        | ClientMessage::ReplacePaneSession { host, .. } => host.as_deref(),
        other => panic!("not a host-carrying tab request: {other:?}"),
    }
}

#[test]
fn create_tab_split_and_replace_carry_an_optional_host() {
    for msg in host_tab_requests(None) {
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(!json.contains("host"), "None is omitted: {json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("decodes without host");
        assert_eq!(tab_request_host(&back), None, "{json}");
    }
    for msg in host_tab_requests(Some("tailnet:laptop")) {
        let json = serde_json::to_string(&msg).expect("serializes");
        assert!(json.contains(r#""host":"tailnet:laptop""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert_eq!(tab_request_host(&back), Some("tailnet:laptop"), "{json}");
    }
}

#[test]
fn diff_tab_host_round_trips() {
    let local: TabContent =
        serde_json::from_str(r#"{"kind":"diff","repo_id":"r1","path":"a.rs","against":null}"#)
            .expect("a diff tab without host decodes");
    assert!(
        matches!(&local, TabContent::Diff { host: None, .. }),
        "{local:?}"
    );
    let json = serde_json::to_string(&local).expect("serializes");
    assert!(!json.contains("host"), "None is omitted: {json}");

    let foreign = TabContent::Diff {
        repo_id: "r1".to_owned(),
        path: "a.rs".to_owned(),
        against: None,
        worktree_path: None,
        host: Some("ssh:devbox".to_owned()),
    };
    let json = serde_json::to_string(&foreign).expect("serializes");
    assert!(json.contains(r#""host":"ssh:devbox""#), "{json}");
    let back: TabContent = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, foreign);

    let open = ClientMessage::OpenDiffTab {
        id: "req-1".to_owned(),
        repo_id: "r1".to_owned(),
        path: "a.rs".to_owned(),
        against: None,
        worktree_path: None,
        host: Some("ssh:devbox".to_owned()),
    };
    let json = serde_json::to_string(&open).expect("serializes");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(&back, ClientMessage::OpenDiffTab { host: Some(h), .. } if h == "ssh:devbox"),
        "{json}"
    );
    let old: ClientMessage = serde_json::from_str(
        r#"{"type":"open_diff_tab","id":"req-2","repo_id":"r1","path":"a.rs","against":null}"#,
    )
    .expect("an open_diff_tab without host decodes");
    assert!(matches!(old, ClientMessage::OpenDiffTab { host: None, .. }));
}

#[test]
fn forget_host_sessions_round_trips_and_all_defaults_false() {
    let decoded: ClientMessage = serde_json::from_str(
        r#"{"type":"forget_host_sessions","host":"ssh:devbox","session_ids":["s1","s2"]}"#,
    )
    .expect("a forget without all or request_id decodes");
    assert!(
        matches!(
            &decoded,
            ClientMessage::ForgetHostSessions { host, session_ids, all: false, request_id: None }
                if host == "ssh:devbox" && session_ids == &["s1", "s2"]
        ),
        "{decoded:?}"
    );

    let msg = ClientMessage::ForgetHostSessions {
        host: "tailnet:laptop".to_owned(),
        session_ids: Vec::new(),
        all: true,
        request_id: Some("req-4".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"forget_host_sessions""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::ForgetHostSessions { host, session_ids, all: true, request_id: Some(id) }
                if host == "tailnet:laptop" && session_ids.is_empty() && id == "req-4"
        ),
        "{json}"
    );
}

#[test]
fn unbind_host_panes_round_trips() {
    let msg = ClientMessage::UnbindHostPanes {
        host: None,
        request_id: None,
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert_eq!(json, r#"{"type":"unbind_host_panes","host":null}"#);
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            back,
            ClientMessage::UnbindHostPanes {
                host: None,
                request_id: None
            }
        ),
        "{json}"
    );

    let msg = ClientMessage::UnbindHostPanes {
        host: Some("ssh:devbox".to_owned()),
        request_id: Some("req-1".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            back,
            ClientMessage::UnbindHostPanes { host: Some(ref host), request_id: Some(ref id) }
                if host == "ssh:devbox" && id == "req-1"
        ),
        "{json}"
    );
}

#[test]
fn bind_host_sessions_round_trips_both_arrangements() {
    let auto_arrangement = HostArrangement::Auto {
        layout: RearrangeLayout::Grid {
            cols: 0,
            aspect: Some(1.6),
        },
        max_per_tab: Some(4),
    };
    let msg = ClientMessage::BindHostSessions {
        host: None,
        session_ids: vec!["s1".to_owned(), "s2".to_owned()],
        arrangement: auto_arrangement.clone(),
        request_id: Some("req-2".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""arrangement":{"kind":"auto","#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    match back {
        ClientMessage::BindHostSessions {
            host,
            session_ids,
            arrangement,
            request_id,
        } => {
            assert_eq!(host, None);
            assert_eq!(session_ids, ["s1", "s2"]);
            assert_eq!(arrangement, auto_arrangement);
            assert_eq!(request_id.as_deref(), Some("req-2"));
        }
        other => panic!("decoded as another message: {other:?}"),
    }

    let follow_arrangement = HostArrangement::Follow {
        tabs: vec![sample_tab()],
    };
    let msg = ClientMessage::BindHostSessions {
        host: Some("ssh:devbox".to_owned()),
        session_ids: vec!["s1".to_owned()],
        arrangement: follow_arrangement.clone(),
        request_id: None,
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(!json.contains("request_id"), "None is omitted: {json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    match back {
        ClientMessage::BindHostSessions {
            host,
            session_ids,
            arrangement,
            request_id,
        } => {
            assert_eq!(host.as_deref(), Some("ssh:devbox"));
            assert_eq!(session_ids, ["s1"]);
            assert_eq!(arrangement, follow_arrangement);
            assert_eq!(request_id, None);
        }
        other => panic!("decoded as another message: {other:?}"),
    }
}

#[test]
fn an_unknown_host_arrangement_decodes_as_unknown() {
    let decoded: HostArrangement =
        serde_json::from_str(r#"{"kind":"mirror","x":1}"#).expect("decodes");
    assert_eq!(decoded, HostArrangement::Unknown);
}

#[test]
fn auto_arrangement_max_per_tab_defaults_to_none() {
    let decoded: HostArrangement =
        serde_json::from_str(r#"{"kind":"auto","layout":{"kind":"balanced"}}"#)
            .expect("an auto arrangement without max_per_tab decodes");
    assert!(
        matches!(
            decoded,
            HostArrangement::Auto {
                layout: RearrangeLayout::Balanced,
                max_per_tab: None
            }
        ),
        "{decoded:?}"
    );
}

#[test]
fn list_host_layouts_and_reply_round_trip() {
    let ask = ClientMessage::ListHostLayouts {
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_string(&ask).expect("serializes");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    match back {
        ClientMessage::ListHostLayouts { request_id } => {
            assert_eq!(request_id.as_deref(), Some("r1"));
        }
        other => panic!("decoded as another message: {other:?}"),
    }

    let reply = DaemonMessage::HostLayouts {
        host_name: Some("box".to_owned()),
        layouts: vec![HostLayout {
            client_id: "c1".to_owned(),
            name: Some("box".to_owned()),
            tabs: Vec::new(),
        }],
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_string(&reply).expect("serializes");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    match back {
        DaemonMessage::HostLayouts {
            host_name,
            layouts,
            request_id,
        } => {
            assert_eq!(host_name.as_deref(), Some("box"));
            assert_eq!(
                layouts,
                vec![HostLayout {
                    client_id: "c1".to_owned(),
                    name: Some("box".to_owned()),
                    tabs: Vec::new(),
                }]
            );
            assert_eq!(request_id.as_deref(), Some("r1"));
        }
        other => panic!("decoded as another message: {other:?}"),
    }
}

#[test]
fn a_host_layout_without_names_round_trips() {
    let reply = DaemonMessage::HostLayouts {
        host_name: None,
        layouts: vec![HostLayout {
            client_id: "c1".to_owned(),
            name: None,
            tabs: Vec::new(),
        }],
        request_id: None,
    };
    let json = serde_json::to_string(&reply).expect("serializes");
    assert!(json.contains(r#""host_name":null"#), "{json}");
    assert!(json.contains(r#""name":null"#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    match back {
        DaemonMessage::HostLayouts {
            host_name,
            layouts,
            request_id,
        } => {
            assert_eq!(host_name, None);
            assert_eq!(
                layouts,
                vec![HostLayout {
                    client_id: "c1".to_owned(),
                    name: None,
                    tabs: Vec::new(),
                }]
            );
            assert_eq!(request_id, None);
        }
        other => panic!("decoded as another message: {other:?}"),
    }
}

#[test]
fn feature_host_layouts_is_its_wire_name() {
    assert_eq!(FEATURE_HOST_LAYOUTS, "host_layouts");
}

#[test]
fn upload_file_round_trips() {
    let msg = ClientMessage::UploadFile {
        request_id: "req-1".to_owned(),
        session_id: "s1".to_owned(),
        name: "shot.png".to_owned(),
        data_b64: "aGk=".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"upload_file""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::UploadFile { request_id, session_id, name, data_b64 }
                if request_id == "req-1"
                    && session_id == "s1"
                    && name == "shot.png"
                    && data_b64 == "aGk="
        ),
        "{json}"
    );
}

#[test]
fn remote_update_round_trips() {
    let msg = ClientMessage::RemoteUpdate {
        request_id: "req-1".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"remote_update""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::RemoteUpdate { request_id } if request_id == "req-1"
        ),
        "{json}"
    );
}

#[test]
fn update_connected_clients_round_trips() {
    let msg = ClientMessage::UpdateConnectedClients {
        request_id: Some("req-1".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(
        json.contains(r#""type":"update_connected_clients""#),
        "{json}"
    );
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::UpdateConnectedClients { request_id: Some(id) } if id == "req-1"
        ),
        "{json}"
    );
}

#[test]
fn connected_clients_notified_round_trips() {
    let msg = DaemonMessage::ConnectedClientsNotified {
        request_id: Some("req-1".to_owned()),
        native: 2,
        phones: 1,
        too_old: 3,
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(
        json.contains(r#""type":"connected_clients_notified""#),
        "{json}"
    );
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::ConnectedClientsNotified {
                request_id: Some(id),
                native: 2,
                phones: 1,
                too_old: 3,
            } if id == "req-1"
        ),
        "{json}"
    );
}

#[test]
fn update_yourself_round_trips() {
    let msg = DaemonMessage::UpdateYourself {
        update_id: "client-update-1".to_owned(),
        requested_by: crate::THIS_PC_REQUESTER.to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"update_yourself""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::UpdateYourself { update_id, requested_by }
                if update_id == "client-update-1"
                    && requested_by == crate::THIS_PC_REQUESTER
        ),
        "{json}"
    );
}

#[test]
fn reload_app_round_trips() {
    let msg = DaemonMessage::ReloadApp;
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"reload_app""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(back, DaemonMessage::ReloadApp), "{json}");
}

#[test]
fn remote_update_started_round_trips() {
    let msg = DaemonMessage::RemoteUpdateStarted {
        request_id: "req-1".to_owned(),
        version: "0.9.0".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"remote_update_started""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::RemoteUpdateStarted { request_id, version }
                if request_id == "req-1" && version == "0.9.0"
        ),
        "{json}"
    );
}

#[test]
fn host_update_result_round_trips() {
    let msg = DaemonMessage::HostUpdateResult {
        from: Some("0.8.0".to_owned()),
        to: "0.9.0".to_owned(),
        ok: true,
        message: "Updated to 0.9.0.".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"host_update_result""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::HostUpdateResult { from, to, ok, message }
                if from.as_deref() == Some("0.8.0")
                    && to == "0.9.0"
                    && *ok
                    && message == "Updated to 0.9.0."
        ),
        "{json}"
    );

    let first_install =
        r#"{"type":"host_update_result","to":"0.9.0","ok":false,"message":"Failed."}"#;
    let back: DaemonMessage = serde_json::from_str(first_install).expect("decodes without from");
    assert!(
        matches!(
            &back,
            DaemonMessage::HostUpdateResult { from: None, to, ok: false, message }
                if to == "0.9.0" && message == "Failed."
        ),
        "{back:?}"
    );
}

#[test]
fn cancel_host_update_round_trips() {
    let msg = ClientMessage::CancelHostUpdate {
        update_id: "hu-1".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"cancel_host_update""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::CancelHostUpdate { update_id } if update_id == "hu-1"
        ),
        "{json}"
    );
}

#[test]
fn host_update_scheduled_round_trips() {
    let msg = DaemonMessage::HostUpdateScheduled {
        update_id: "hu-1".to_owned(),
        requested_by: "phone.example.ts.net".to_owned(),
        version: "0.9.0".to_owned(),
        seconds: 10,
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"host_update_scheduled""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::HostUpdateScheduled { update_id, requested_by, version, seconds }
                if update_id == "hu-1"
                    && requested_by == "phone.example.ts.net"
                    && version == "0.9.0"
                    && *seconds == 10
        ),
        "{json}"
    );
}

#[test]
fn host_update_launched_round_trips() {
    let msg = DaemonMessage::HostUpdateLaunched {
        update_id: "hu-1".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"host_update_launched""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::HostUpdateLaunched { update_id } if update_id == "hu-1"
        ),
        "{json}"
    );
}

#[test]
fn host_update_canceled_round_trips() {
    let msg = DaemonMessage::HostUpdateCanceled {
        update_id: "hu-1".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"host_update_canceled""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::HostUpdateCanceled { update_id } if update_id == "hu-1"
        ),
        "{json}"
    );
}

#[test]
fn file_uploaded_round_trips() {
    let msg = DaemonMessage::FileUploaded {
        request_id: "req-1".to_owned(),
        session_id: "s1".to_owned(),
        path: r"C:\work\.tmp\rt-uploads\shot.png".to_owned(),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"file_uploaded""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            DaemonMessage::FileUploaded { request_id, session_id, path }
                if request_id == "req-1"
                    && session_id == "s1"
                    && path == r"C:\work\.tmp\rt-uploads\shot.png"
        ),
        "{json}"
    );
}

#[test]
fn rebind_host_sessions_round_trips() {
    let decoded: ClientMessage = serde_json::from_str(
        r#"{"type":"rebind_host_sessions","host":"ssh:devbox","rebinds":[{"old_id":"a","new_id":"b"}]}"#,
    )
    .expect("a rebind without request_id decodes");
    let rebind = HostRebind {
        old_id: "a".to_owned(),
        new_id: "b".to_owned(),
    };
    assert!(
        matches!(
            &decoded,
            ClientMessage::RebindHostSessions { host, rebinds, request_id: None }
                if host == "ssh:devbox" && rebinds == std::slice::from_ref(&rebind)
        ),
        "{decoded:?}"
    );

    let msg = ClientMessage::RebindHostSessions {
        host: "tailnet:laptop".to_owned(),
        rebinds: vec![rebind.clone()],
        request_id: Some("req-5".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"rebind_host_sessions""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::RebindHostSessions { host, rebinds, request_id: Some(id) }
                if host == "tailnet:laptop" && rebinds == std::slice::from_ref(&rebind) && id == "req-5"
        ),
        "{json}"
    );
}

#[test]
fn rehost_panes_round_trips_with_and_without_to() {
    let decoded: ClientMessage = serde_json::from_str(
        r#"{"type":"rehost_panes","from":"ssh:devbox","to":"tailnet:laptop","session_ids":["s1","s2"]}"#,
    )
    .expect("a rehost decodes");
    assert!(
        matches!(
            &decoded,
            ClientMessage::RehostPanes { from, to: Some(to), session_ids, request_id: None }
                if from == "ssh:devbox" && to == "tailnet:laptop" && session_ids == &["s1", "s2"]
        ),
        "{decoded:?}"
    );

    let msg = ClientMessage::RehostPanes {
        from: "ssh:devbox".to_owned(),
        to: None,
        session_ids: vec!["s1".to_owned()],
        request_id: Some("req-6".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""type":"rehost_panes""#), "{json}");
    assert!(!json.contains(r#""to""#), "None is omitted: {json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(
            &back,
            ClientMessage::RehostPanes { from, to: None, request_id: Some(id), .. }
                if from == "ssh:devbox" && id == "req-6"
        ),
        "{json}"
    );
}
