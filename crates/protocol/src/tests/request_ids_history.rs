//! Tests of request ids, session ends, history and recovery.

use super::super::*;
use super::support::{
    IMPORTED_ENTRY_PREFIX, SNAPSHOT_WITHOUT_STATUS_SINCE, assert_round_trip, claude_id,
};

#[test]
fn new_session_round_trips() {
    let wire = r#"{"type":"new_session","target":{"kind":"repo","id":"r1"},"initial_prompt":"/nextup","request_id":"q1"}"#;
    let msg: ClientMessage = serde_json::from_str(wire).expect("the message decodes");
    assert!(
        matches!(
            &msg,
            ClientMessage::NewSession {
                target: ContainerRef::Repo(id),
                initial_prompt: Some(prompt),
                request_id: Some(request),
            } if id == "r1" && prompt == "/nextup" && request == "q1"
        ),
        "{msg:?}"
    );
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(json, wire);
    let bare: ClientMessage =
        serde_json::from_str(r#"{"type":"new_session","target":{"kind":"workspace","id":"w1"}}"#)
            .expect("a message without a prompt or request_id decodes");
    assert!(
        matches!(
            &bare,
            ClientMessage::NewSession {
                target: ContainerRef::Workspace(id),
                initial_prompt: None,
                request_id: None,
            } if id == "w1"
        ),
        "{bare:?}"
    );
    let json = serde_json::to_string(&bare).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"new_session","target":{"kind":"workspace","id":"w1"}}"#
    );
    assert_eq!(FEATURE_NEW_SESSION, "new_session");
}

#[test]
fn preview_spawn_request_id_round_trips() {
    let msg = ClientMessage::PreviewSpawn {
        repo_id: "r1".to_string(),
        branch_name: "feat".to_string(),
        base_branch: Some("main".to_string()),
        use_worktree: true,
        request_id: Some("pv-1".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""request_id":"pv-1""#), "{json}");
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            ClientMessage::PreviewSpawn { request_id: Some(id), .. } if id == "pv-1"
        ),
        "{decoded:?}"
    );
    let ws = ClientMessage::PreviewWorkspaceSpawn {
        workspace_id: "w1".to_string(),
        branch_name: "feat".to_string(),
        base_branch: None,
        request_id: None,
    };
    let unset = serde_json::to_string(&ws).expect("serialize");
    assert!(!unset.contains("request_id"), "{unset}");
    let old: ClientMessage = serde_json::from_str(
        r#"{"type":"preview_workspace_spawn","workspace_id":"w1","branch_name":"feat","base_branch":null}"#,
    )
    .expect("a workspace preview without request_id decodes");
    assert!(
        matches!(
            &old,
            ClientMessage::PreviewWorkspaceSpawn {
                request_id: None,
                ..
            }
        ),
        "{old:?}"
    );
}

#[test]
fn spawn_preview_without_request_id_still_decodes() {
    let preview = r#"{"repo_id":"r1","repo_name":"r1","branch_exists":false,"effective_base":null,"worktree_path":"/wt"}"#;
    let single: DaemonMessage = serde_json::from_str(&format!(
        r#"{{"type":"spawn_preview","repo_id":"r1","branch_name":"feat","preview":{preview}}}"#
    ))
    .expect("a spawn preview without request_id decodes");
    assert!(
        matches!(
            &single,
            DaemonMessage::SpawnPreview {
                request_id: None,
                ..
            }
        ),
        "{single:?}"
    );
    let workspace: DaemonMessage = serde_json::from_str(&format!(
        r#"{{"type":"workspace_spawn_preview","workspace_id":"w1","branch_name":"feat","per_member":[{preview}]}}"#
    ))
    .expect("a workspace spawn preview without request_id decodes");
    assert!(
        matches!(
            &workspace,
            DaemonMessage::WorkspaceSpawnPreview {
                request_id: None,
                ..
            }
        ),
        "{workspace:?}"
    );
    let echoed = DaemonMessage::WorkspaceSpawnPreview {
        workspace_id: "w1".to_string(),
        branch_name: "feat".to_string(),
        per_member: Vec::new(),
        request_id: Some("pv-2".to_string()),
    };
    let json = serde_json::to_string(&echoed).expect("serialize");
    let back: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(&back, DaemonMessage::WorkspaceSpawnPreview { request_id: Some(id), .. } if id == "pv-2"),
        "{back:?}"
    );
}

#[test]
fn load_scrollback_request_id_is_optional_and_round_trips() {
    let old: ClientMessage =
        serde_json::from_str(r#"{"type":"load_scrollback","session_id":"s1"}"#)
            .expect("a message without request_id decodes");
    assert!(
        matches!(
            &old,
            ClientMessage::LoadScrollback { session_id, request_id: None } if session_id == "s1"
        ),
        "{old:?}"
    );
    let unset = serde_json::to_string(&old).expect("serialize");
    assert!(!unset.contains("request_id"), "{unset}");
    let msg = ClientMessage::LoadScrollback {
        session_id: "s1".to_string(),
        request_id: Some("req-5".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""request_id":"req-5""#), "{json}");
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            ClientMessage::LoadScrollback { session_id, request_id: Some(id) }
                if session_id == "s1" && id == "req-5"
        ),
        "{decoded:?}"
    );
}

#[test]
fn scrollback_request_id_is_optional_and_round_trips() {
    let old: DaemonMessage = serde_json::from_str(
        r#"{"type":"scrollback","session_id":"s1","data_b64":"","truncated":false}"#,
    )
    .expect("a reply without request_id decodes");
    assert!(
        matches!(
            &old,
            DaemonMessage::Scrollback {
                request_id: None,
                ..
            }
        ),
        "{old:?}"
    );
    let unset = serde_json::to_string(&old).expect("serialize");
    assert!(!unset.contains("request_id"), "{unset}");
    let msg = DaemonMessage::Scrollback {
        session_id: "s1".to_string(),
        data_b64: "aGk=".to_string(),
        truncated: true,
        request_id: Some("req-6".to_string()),
        forwarder_restarted: false,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""request_id":"req-6""#), "{json}");
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            DaemonMessage::Scrollback { session_id, data_b64, truncated: true, request_id: Some(id), .. }
                if session_id == "s1" && data_b64 == "aGk=" && id == "req-6"
        ),
        "{decoded:?}"
    );
}

#[test]
fn scrollback_forwarder_restarted_is_omitted_when_false_and_round_trips() {
    let missing: DaemonMessage = serde_json::from_str(
        r#"{"type":"scrollback","session_id":"s1","data_b64":"","truncated":false,"request_id":"r"}"#,
    )
    .expect("a reply without forwarder_restarted decodes");
    assert!(
        matches!(
            &missing,
            DaemonMessage::Scrollback {
                forwarder_restarted: false,
                ..
            }
        ),
        "{missing:?}"
    );
    let unset = serde_json::to_string(&missing).expect("serialize");
    assert!(!unset.contains("forwarder_restarted"), "{unset}");

    let msg = DaemonMessage::Scrollback {
        session_id: "s1".to_string(),
        data_b64: String::new(),
        truncated: false,
        request_id: Some("r".to_string()),
        forwarder_restarted: true,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""forwarder_restarted":true"#), "{json}");
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            DaemonMessage::Scrollback {
                forwarder_restarted: true,
                ..
            }
        ),
        "{decoded:?}"
    );
}

#[test]
fn checkout_confirm_request_id_is_optional_and_round_trips() {
    let old: DaemonMessage = serde_json::from_str(
        r#"{"type":"checkout_confirm_required","repo_id":"r1","branch":"b","dirty_count":2}"#,
    )
    .expect("a prompt without request_id decodes");
    assert!(
        matches!(
            &old,
            DaemonMessage::CheckoutConfirmRequired {
                dirty_count: 2,
                request_id: None,
                ..
            }
        ),
        "{old:?}"
    );
    let unset = serde_json::to_string(&old).expect("serialize");
    assert!(!unset.contains("request_id"), "{unset}");
    let msg = DaemonMessage::CheckoutConfirmRequired {
        repo_id: "r1".to_string(),
        branch: "b".to_string(),
        dirty_count: 3,
        request_id: Some("req-7".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""request_id":"req-7""#), "{json}");
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            DaemonMessage::CheckoutConfirmRequired { repo_id, branch, dirty_count: 3, request_id: Some(id) }
                if repo_id == "r1" && branch == "b" && id == "req-7"
        ),
        "{decoded:?}"
    );
}

#[test]
fn failure_replies_carry_an_optional_request_id() {
    let old: DaemonMessage =
        serde_json::from_str(r#"{"type":"error","message":"boom"}"#).expect("old error");
    assert!(
        matches!(&old, DaemonMessage::Error { message, request_id: None, .. } if message == "boom"),
        "{old:?}"
    );
    let json = serde_json::to_string(&old).expect("serialize");
    assert!(!json.contains("request_id"), "{json}");
    let old: DaemonMessage =
        serde_json::from_str(r#"{"type":"action_failed","title":"t","detail":"d","hint":null}"#)
            .expect("old action_failed");
    assert!(
        matches!(
            &old,
            DaemonMessage::ActionFailed {
                request_id: None,
                ..
            }
        ),
        "{old:?}"
    );

    for msg in [
        DaemonMessage::Error {
            message: "boom".to_string(),
            request_id: Some("req-4".to_string()),
            code: None,
        },
        DaemonMessage::ActionFailed {
            title: "t".to_string(),
            detail: "d".to_string(),
            hint: None,
            request_id: Some("req-4".to_string()),
        },
    ] {
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""request_id":"req-4""#), "{json}");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                DaemonMessage::Error { request_id: Some(id), .. }
                    | DaemonMessage::ActionFailed { request_id: Some(id), .. } if id == "req-4"
            ),
            "{decoded:?}"
        );
    }
}

#[test]
fn session_updated_request_id_is_optional_and_round_trips() {
    let session = serde_json::json!({
        "id": "s1",
        "label": "s1",
        "kind": "single",
        "members": [],
        "status": "idle",
        "mode": "interactive",
        "started_at": "2026-01-01T00:00:00Z",
        "exit_code": null,
        "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
        "recent_actions": [],
        "agent": "claude",
    });
    let old = serde_json::json!({ "type": "session_updated", "session": session });
    let decoded: DaemonMessage = serde_json::from_value(old).expect("broadcast shape decodes");
    assert!(
        matches!(
            decoded,
            DaemonMessage::SessionUpdated {
                request_id: None,
                ..
            }
        ),
        "{decoded:?}"
    );
    let json = serde_json::to_string(&decoded).expect("serialize");
    assert!(!json.contains("request_id"), "{json}");

    let reply = serde_json::json!({
        "type": "session_updated",
        "session": session,
        "request_id": "req-3",
    });
    let decoded: DaemonMessage = serde_json::from_value(reply).expect("reply decodes");
    let json = serde_json::to_string(&decoded).expect("serialize");
    assert!(json.contains(r#""request_id":"req-3""#), "{json}");
    match decoded {
        DaemonMessage::SessionUpdated {
            session,
            request_id,
        } => {
            assert_eq!(session.id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-3"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn handshake_without_supported_versions_falls_back_to_scalar() {
    let json = r#"{"protocol_version":22,"port":40123,"auth_token":"t","pid":7}"#;
    let handshake: DaemonHandshake =
        serde_json::from_str(json).expect("decode a handshake without supported_versions");
    assert_eq!(handshake.supported_versions, Vec::<u32>::new());
    assert_eq!(handshake.supported(), vec![22]);
}

#[test]
fn handshake_supported_versions_round_trip() {
    let handshake = DaemonHandshake {
        protocol_version: 23,
        port: 40123,
        auth_token: "t".to_owned(),
        pid: 7,
        supported_versions: vec![23],
        build_version: String::new(),
    };
    let json = serde_json::to_string(&handshake).expect("encode handshake");
    let decoded: DaemonHandshake = serde_json::from_str(&json).expect("decode handshake");
    assert_eq!(decoded.supported_versions, vec![23]);
    assert_eq!(decoded.supported(), vec![23]);
    assert_eq!(decoded.protocol_version, 23);
}

#[test]
fn file_snapshot_unavailable_is_optional_and_absorbs_unknown_kinds() {
    let plain: DaemonMessage = serde_json::from_str(
        r#"{"type":"file_snapshot","id":"g1","repo_id":"r1","path":"a.txt","against":null,"old":"a\n","new":"b\n","language":"plaintext"}"#,
    )
    .expect("a snapshot without unavailable decodes");
    assert!(
        matches!(
            &plain,
            DaemonMessage::FileSnapshot { old, new, unavailable: None, .. }
                if old == "a\n" && new == "b\n"
        ),
        "{plain:?}"
    );
    let json = serde_json::to_string(&plain).expect("serialize");
    assert!(!json.contains("unavailable"), "{json}");

    for reason in [
        SnapshotUnavailable::Binary,
        SnapshotUnavailable::TooLarge {
            bytes: 3 * 1024 * 1024,
            limit: 2 * 1024 * 1024,
        },
    ] {
        let message = DaemonMessage::FileSnapshot {
            id: "g1".to_string(),
            repo_id: "r1".to_string(),
            path: "a.bin".to_string(),
            against: Some("HEAD".to_string()),
            old: String::new(),
            new: String::new(),
            language: "plaintext".to_string(),
            unavailable: Some(reason.clone()),
            worktree_path: None,
        };
        let json = serde_json::to_string(&message).expect("serialize");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(
                &decoded,
                DaemonMessage::FileSnapshot { unavailable: Some(got), .. } if got == &reason
            ),
            "{decoded:?}"
        );
    }

    // The wire shape the clients read.
    let oversized: DaemonMessage = serde_json::from_str(
        r#"{"type":"file_snapshot","id":"g1","repo_id":"r1","path":"a.bin","against":null,"old":"","new":"","language":"plaintext","unavailable":{"kind":"too_large","bytes":3145728,"limit":2097152}}"#,
    )
    .expect("decode a too_large reason");
    assert!(
        matches!(
            &oversized,
            DaemonMessage::FileSnapshot {
                unavailable: Some(SnapshotUnavailable::TooLarge {
                    bytes: 3_145_728,
                    limit: 2_097_152,
                }),
                ..
            }
        ),
        "{oversized:?}"
    );

    // A reason from a newer daemon must not break the containing message,
    // whether or not it carries fields this build has never heard of.
    for reason in [
        r#"{"kind":"moon_phase"}"#,
        r#"{"kind":"lfs","oid":"x","n":3}"#,
    ] {
        let json = format!(
            r#"{{"type":"file_snapshot","id":"g1","repo_id":"r1","path":"a.bin","against":null,"old":"","new":"","language":"plaintext","unavailable":{reason}}}"#
        );
        let unknown: DaemonMessage = serde_json::from_str(&json).expect("decode an unknown reason");
        assert!(
            matches!(
                &unknown,
                DaemonMessage::FileSnapshot {
                    unavailable: Some(SnapshotUnavailable::Unknown),
                    ..
                }
            ),
            "{unknown:?}"
        );
    }
}

#[test]
fn session_end_round_trips() {
    for end in [
        SessionEnd::Exited { code: -1 },
        SessionEnd::Exited { code: 3 },
        SessionEnd::StoppedByUser,
        SessionEnd::TracerLost,
        SessionEnd::DaemonShutdown,
    ] {
        let json = serde_json::to_string(&end).expect("encode");
        let back: SessionEnd = serde_json::from_str(&json).expect("decode");
        assert_eq!(back, end, "{json}");
    }
    assert_eq!(
        serde_json::to_string(&SessionEnd::Exited { code: 3 }).expect("encode"),
        r#"{"type":"exited","code":3}"#
    );
    assert!(SessionEnd::TracerLost.is_unexpected());
    assert!(!SessionEnd::Exited { code: -1 }.is_unexpected());
    assert!(!SessionEnd::StoppedByUser.is_unexpected());
    assert!(!SessionEnd::DaemonShutdown.is_unexpected());
}

#[test]
fn unknown_session_end_is_unknown() {
    let end: SessionEnd =
        serde_json::from_str(r#"{"type":"eaten_by_grue"}"#).expect("decode unknown end");
    assert_eq!(end, SessionEnd::Unknown);
    assert!(!end.is_unexpected());
}

#[test]
fn unknown_history_source_is_unknown() {
    let source: HistorySource =
        serde_json::from_str(r#""carrier_pigeon""#).expect("decode unknown source");
    assert_eq!(source, HistorySource::Unknown);
    assert_eq!(
        serde_json::from_str::<HistorySource>(r#""tracer_log""#).expect("decode"),
        HistorySource::TracerLog
    );
}

#[test]
fn minimal_history_entry_decodes() {
    let json = r#"{
            "session_id": "s1",
            "label": "repo:main",
            "kind": "single",
            "mode": "interactive",
            "agent": "claude",
            "members": [],
            "ended_at": "2026-09-27T10:00:00Z",
            "end": {"type": "tracer_lost"},
            "source": "record"
        }"#;
    let entry: HistoryEntry = serde_json::from_str(json).expect("decode minimal entry");
    assert_eq!(entry.session_id, "s1");
    assert_eq!(entry.end, SessionEnd::TracerLost);
    assert_eq!(entry.source, HistorySource::Record);
    assert_eq!(entry.spawn_config, None);
    assert_eq!(entry.started_at, None);
    assert_eq!(entry.conversation_id, None);
    assert_eq!(entry.agent, Some(claude_id()));
    assert_eq!(entry.recovered_at, None);
}

#[test]
fn list_session_history_matches_the_wire_contract() {
    let msg: ClientMessage =
        assert_round_trip(r#"{"type":"list_session_history","request_id":"r1"}"#);
    assert!(matches!(
        msg,
        ClientMessage::ListSessionHistory { request_id: Some(ref id) } if id == "r1"
    ));
}

#[test]
fn list_presets_round_trips_its_request_id() {
    let msg: ClientMessage = assert_round_trip(
        r#"{"type":"list_presets","target":{"kind":"repo","repo_id":"r1"},"request_id":"p1"}"#,
    );
    assert!(matches!(
        msg,
        ClientMessage::ListPresets { request_id: Some(ref id), .. } if id == "p1"
    ));
}

#[test]
fn list_presets_without_a_request_id_decodes() {
    let msg: ClientMessage =
        serde_json::from_str(r#"{"type":"list_presets","target":{"kind":"repo","repo_id":"r1"}}"#)
            .expect("decode");
    assert!(matches!(
        msg,
        ClientMessage::ListPresets {
            request_id: None,
            ..
        }
    ));
    assert_round_trip::<ClientMessage>(
        r#"{"type":"list_presets","target":{"kind":"repo","repo_id":"r1"},"request_id":null}"#,
    );
}

#[test]
fn presets_round_trips_its_request_id() {
    let msg: DaemonMessage = assert_round_trip(
        r#"{"type":"presets","target":{"kind":"repo","repo_id":"r1"},"entries":[],"request_id":"p1"}"#,
    );
    assert!(matches!(
        msg,
        DaemonMessage::Presets { request_id: Some(ref id), .. } if id == "p1"
    ));
}

#[test]
fn presets_without_a_request_id_decodes() {
    let msg: DaemonMessage = serde_json::from_str(
        r#"{"type":"presets","target":{"kind":"repo","repo_id":"r1"},"entries":[]}"#,
    )
    .expect("decode");
    assert!(matches!(
        msg,
        DaemonMessage::Presets {
            request_id: None,
            ..
        }
    ));
    assert_round_trip::<DaemonMessage>(
        r#"{"type":"presets","target":{"kind":"repo","repo_id":"r1"},"entries":[],"request_id":null}"#,
    );
}

const SESSION_HISTORY_JSON: &str = r#"{"type":"session_history","request_id":"r1","items":[
      {"entry":{"session_id":"f6216fc2-54b1-497c-a257-7c297f7d9859","label":"yaat:main","kind":"workspace","mode":"interactive","agent":"claude",
                "spawn_config":{"target":{"kind":"workspace","workspace_id":"ws1","branch_name":"main","base_branch":null,
                                          "use_worktree":false,"worktree_reuse":"reuse","existing_worktrees":[]},
                                "mode":"interactive","dangerously_skip_permissions":true,
                                "agent":{"agent":"claude","options":{"permission_mode":null}},"extra_env":[]},
                "members":[{"repo_id":"repo-yaat","repo_name":"yaat","branch":"main","worktree_path":"D:\\yaat"}],
                "workspace_id":"ws1",
                "primary_cwd":"D:\\yaat","current_cwd":null,"program_name":"claude",
                "started_at":"2026-09-27T11:09:41Z","ended_at":"2026-09-27T18:29:06Z",
                "end":{"type":"tracer_lost"},"conversation_id":null,"source":"tracer_log","recovered_at":null,
                "end_time_known":true,"import_rev":1},
       "candidates":[{"id":"85573bb1-c581-489e-baaa-94d5a384744c","last_active":"2026-09-27T18:27:37Z","title":"Fix the …"}],
       "folder_is_git_repo":true,"folder_repo_id":"repo-yaat","shell_resume":false}
    ]}"#;

#[test]
fn session_history_matches_the_wire_contract() {
    let msg: DaemonMessage = assert_round_trip(SESSION_HISTORY_JSON);
    let DaemonMessage::SessionHistory { request_id, items } = msg else {
        panic!("decoded as another message");
    };
    assert_eq!(request_id.as_deref(), Some("r1"));
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.entry.end, SessionEnd::TracerLost);
    assert_eq!(item.entry.source, HistorySource::TracerLog);
    assert_eq!(
        item.candidates[0].id,
        "85573bb1-c581-489e-baaa-94d5a384744c"
    );
    assert_eq!(item.candidates[0].title.as_deref(), Some("Fix the …"));
    assert!(item.folder_is_git_repo);
    assert_eq!(item.folder_repo_id.as_deref(), Some("repo-yaat"));
    assert!(!item.shell_resume, "this entry's shell cannot resume it");
}

#[test]
fn history_entry_defaults_end_time_known_and_import_rev_when_absent() {
    let json = format!("{IMPORTED_ENTRY_PREFIX}}}");
    let entry: HistoryEntry = serde_json::from_str(&json).expect("decode");
    assert!(entry.end_time_known, "absent end_time_known means true");
    assert_eq!(entry.import_rev, 0);
    let encoded = serde_json::to_value(&entry).expect("encode");
    assert_eq!(encoded["end_time_known"], serde_json::json!(true));
    assert_eq!(encoded["import_rev"], serde_json::json!(0));
    let again: HistoryEntry = serde_json::from_value(encoded).expect("decode again");
    assert_eq!(again, entry);
}

#[test]
fn history_entry_round_trips_end_time_known_and_import_rev() {
    let json = format!(r#"{IMPORTED_ENTRY_PREFIX},"end_time_known":false,"import_rev":1}}"#);
    let entry: HistoryEntry = assert_round_trip(&json);
    assert!(!entry.end_time_known);
    assert_eq!(entry.import_rev, 1);
}

#[test]
fn session_history_broadcast_carries_a_null_request_id() {
    let json = serde_json::to_value(DaemonMessage::SessionHistory {
        request_id: None,
        items: Vec::new(),
    })
    .expect("encode");
    assert_eq!(
        json,
        serde_json::json!({"type": "session_history", "request_id": null, "items": []})
    );
}

#[test]
fn recover_sessions_matches_the_wire_contract() {
    let json = r#"{"type":"recover_sessions","request_id":"r2","items":[
          {"history_id":"h1","conversation_id":null,"how":{"type":"agent"}},
          {"history_id":"h2","conversation_id":"85573bb1","how":{"type":"register_repo_then_agent","path":"D:\\foo"}},
          {"history_id":"h3","conversation_id":"85573bb1","how":{"type":"shell_resume"}},
          {"history_id":"h4","conversation_id":null,"how":{"type":"shell"}}
        ]}"#;
    let msg: ClientMessage = assert_round_trip(json);
    let ClientMessage::RecoverSessions { request_id, items } = msg else {
        panic!("decoded as another message");
    };
    assert_eq!(request_id.as_deref(), Some("r2"));
    let hows: Vec<RecoverAs> = items.into_iter().map(|item| item.how).collect();
    assert_eq!(
        hows,
        [
            RecoverAs::Agent,
            RecoverAs::RegisterRepoThenAgent {
                path: r"D:\foo".to_owned()
            },
            RecoverAs::ShellResume,
            RecoverAs::Shell,
        ]
    );
}

#[test]
fn unknown_recovery_kind_decodes_as_unknown() {
    let item: RecoverItem = serde_json::from_str(
        r#"{"history_id":"h1","conversation_id":null,"how":{"type":"teleport","to":"mars"}}"#,
    )
    .expect("decode");
    assert_eq!(item.how, RecoverAs::Unknown);
}

#[test]
fn recover_result_matches_the_wire_contract() {
    let json = r#"{"type":"recover_result","request_id":"r2","results":[
          {"history_id":"h1","session_id":"new-1","error":null},
          {"history_id":"h2","session_id":null,"error":"worktree D:\\x could not be recreated: gone"}
        ]}"#;
    let msg: DaemonMessage = assert_round_trip(json);
    let DaemonMessage::RecoverResult {
        request_id,
        results,
    } = msg
    else {
        panic!("decoded as another message");
    };
    assert_eq!(request_id.as_deref(), Some("r2"));
    assert_eq!(results[0].session_id.as_deref(), Some("new-1"));
    assert_eq!(results[1].session_id, None);
    assert!(results[1].error.is_some());
}

#[test]
fn inbound_parser_knows_session_history() {
    let parsed = InboundDaemonMessage::from_json_str(SESSION_HISTORY_JSON).expect("parse");
    let InboundDaemonMessage::Known(msg) = parsed else {
        panic!("session_history parsed as unknown");
    };
    assert!(matches!(*msg, DaemonMessage::SessionHistory { .. }));
}

#[test]
fn resume_conversation_and_add_dirs_default_when_absent() {
    let req: SpawnRequest = serde_json::from_str(
        r#"{"label":null,"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"interactive",
                "initial_prompt":null,"dangerously_skip_permissions":false,
                "agent":{"agent":"claude","options":{}}}"#,
    )
    .expect("decode a request from an older client");
    assert_eq!(req.resume_conversation, None);
    assert_eq!(
        req.target,
        SpawnTarget::Standalone {
            cwd: Some(r"D:\x".to_owned()),
            add_dirs: Vec::new()
        }
    );
    let json = serde_json::to_value(&req).expect("encode");
    assert!(json.get("resume_conversation").is_none(), "{json}");
}

#[test]
fn session_snapshot_status_since_round_trips() {
    let json = r#"{"id":"s1","label":"repo","kind":"single","members":[],"status":"awaiting_input","status_since":"2026-01-02T03:04:05Z","mode":"interactive","started_at":"2026-01-01T00:00:00Z","exit_code":null,"metrics":{"input_tokens":0,"output_tokens":0,"cost_usd":0.0,"last_activity_at":null},"recent_actions":[],"agent":"claude"}"#;
    let snapshot: SessionSnapshot = serde_json::from_str(json).expect("a stamped snapshot decodes");
    let stamp = snapshot.status_since.expect("the stamp decodes");
    assert_eq!(stamp.to_rfc3339(), "2026-01-02T03:04:05+00:00");
    let encoded = serde_json::to_string(&snapshot).expect("encodes");
    let back: SessionSnapshot = serde_json::from_str(&encoded).expect("round-trips");
    assert_eq!(back, snapshot, "the stamp survives a round trip");
}

#[test]
fn session_snapshot_round_trips_the_busy_exclusion() {
    let mut snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("a snapshot decodes");
    snapshot.busy_excluded = true;
    let encoded = serde_json::to_string(&snapshot).expect("encodes");
    assert!(encoded.contains(r#""busy_excluded":true"#), "{encoded}");
    let back: SessionSnapshot = serde_json::from_str(&encoded).expect("round-trips");
    assert!(back.busy_excluded, "the flag survives a round trip");
}

#[test]
fn set_session_busy_excluded_round_trips() {
    let decoded: ClientMessage = assert_round_trip(
        r#"{"type":"set_session_busy_excluded","session_id":"s1","excluded":true}"#,
    );
    assert!(
        matches!(
            &decoded,
            ClientMessage::SetSessionBusyExcluded { session_id, excluded: true } if session_id == "s1"
        ),
        "{decoded:?}"
    );
}

#[test]
fn duplicate_session_without_carry_decodes_false() {
    let old: ClientMessage =
        serde_json::from_str(r#"{"type":"duplicate_session","session_id":"s1"}"#)
            .expect("a message without carry_busy_excluded decodes");
    assert!(
        matches!(
            &old,
            ClientMessage::DuplicateSession {
                carry_busy_excluded: false,
                ..
            }
        ),
        "{old:?}"
    );
    let carried: ClientMessage = serde_json::from_str(
        r#"{"type":"duplicate_session","session_id":"s1","carry_busy_excluded":true}"#,
    )
    .expect("a message with carry_busy_excluded decodes");
    assert!(
        matches!(
            &carried,
            ClientMessage::DuplicateSession {
                carry_busy_excluded: true,
                ..
            }
        ),
        "{carried:?}"
    );
}

#[test]
fn duplicate_session_same_checkout_round_trips_and_defaults_false() {
    let msg = ClientMessage::DuplicateSession {
        session_id: "s1".to_string(),
        request_id: None,
        carry_busy_excluded: true,
        same_checkout: true,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""same_checkout":true"#), "{json}");
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            ClientMessage::DuplicateSession {
                same_checkout: true,
                ..
            }
        ),
        "{decoded:?}"
    );
    let old: ClientMessage =
        serde_json::from_str(r#"{"type":"duplicate_session","session_id":"s1"}"#)
            .expect("a message without same_checkout decodes");
    assert!(
        matches!(
            &old,
            ClientMessage::DuplicateSession {
                same_checkout: false,
                ..
            }
        ),
        "{old:?}"
    );
}

#[test]
fn history_entry_without_the_busy_flag_decodes_false() {
    let old = format!("{IMPORTED_ENTRY_PREFIX}}}");
    let entry: HistoryEntry = serde_json::from_str(&old).expect("decode an older entry");
    assert!(!entry.busy_excluded);
    let encoded = serde_json::to_value(&entry).expect("encode");
    assert!(encoded.get("busy_excluded").is_none(), "{encoded}");

    let json = format!(
        r#"{IMPORTED_ENTRY_PREFIX},"end_time_known":true,"import_rev":0,"busy_excluded":true}}"#
    );
    let entry: HistoryEntry = assert_round_trip(&json);
    assert!(entry.busy_excluded);
}

#[test]
fn session_snapshot_without_status_since_decodes() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert_eq!(snapshot.status_since, None, "an absent stamp reads as None");
    assert_eq!(snapshot.status_seq, 0, "an absent sequence reads as 0");
}

#[test]
fn session_snapshot_without_status_label_decodes() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert_eq!(snapshot.status_label, StatusLabel::Unknown);
    let json = serde_json::to_value(SessionSnapshot {
        status_label: StatusLabel::AwaitingInput,
        ..snapshot
    })
    .expect("encode");
    assert_eq!(
        json.get("status_label"),
        Some(&serde_json::json!("awaiting_input"))
    );
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert_eq!(
        back.status_label,
        StatusLabel::AwaitingInput,
        "the label round-trips"
    );
}

#[test]
fn an_unknown_status_label_decodes_as_unknown() {
    let json = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(
        r#""agent":"claude""#,
        r#""agent":"claude","status_label":"some_future_label""#,
    );
    let snapshot: SessionSnapshot = serde_json::from_str(&json).expect("decodes");
    assert_eq!(snapshot.status_label, StatusLabel::Unknown);
}
