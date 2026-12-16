//! Tests of loading and following transcripts, sending, answering, drafts, search and tool
//! results.

use super::super::*;

#[test]
fn load_chat_message_round_trips() {
    let msg = ClientMessage::LoadChat {
        session_id: "s1".to_string(),
        request_id: Some("req-chat".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"load_chat""#));
    assert!(json.contains(r#""request_id":"req-chat""#));
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-chat"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn unload_chat_message_round_trips() {
    let msg = ClientMessage::UnloadChat {
        session_id: "s1".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(json, r#"{"type":"unload_chat","session_id":"s1"}"#);
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::UnloadChat { session_id } => assert_eq!(session_id, "s1"),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn follow_transcript_message_round_trips() {
    let msg = ClientMessage::FollowTranscript {
        source: TranscriptSource::DispatchRun {
            run_id: "r1".to_string(),
        },
        request_id: Some("q1".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"follow_transcript""#), "{json}");
    assert!(json.contains(r#""kind":"dispatch_run""#), "{json}");
    assert!(json.contains(r#""run_id":"r1""#), "{json}");
    assert!(json.contains(r#""request_id":"q1""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::FollowTranscript { source, request_id } => {
            assert_eq!(
                source,
                TranscriptSource::DispatchRun {
                    run_id: "r1".to_string()
                }
            );
            assert_eq!(request_id.as_deref(), Some("q1"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn unfollow_transcript_message_round_trips() {
    let msg = ClientMessage::UnfollowTranscript {
        source: TranscriptSource::DispatchRun {
            run_id: "r1".to_string(),
        },
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"unfollow_transcript","source":{"kind":"dispatch_run","run_id":"r1"}}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::UnfollowTranscript { source } => {
            assert_eq!(
                source,
                TranscriptSource::DispatchRun {
                    run_id: "r1".to_string()
                }
            );
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn transcript_messages_round_trip() {
    let entries = vec![ChatEntry::Answer {
        id: "a1".to_string(),
        text: "Running them now.".to_string(),
        live: true,
    }];
    let backfill = DaemonMessage::Transcript {
        source: TranscriptSource::DispatchRun {
            run_id: "r1".to_string(),
        },
        entries: entries.clone(),
        hidden: 3,
        request_id: None,
    };
    let json = serde_json::to_string(&backfill).expect("serialize");
    assert!(json.contains(r#""type":"transcript""#), "{json}");
    assert!(!json.contains("request_id"), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::Transcript {
            source,
            entries: decoded,
            hidden,
            request_id,
        } => {
            assert_eq!(
                source,
                TranscriptSource::DispatchRun {
                    run_id: "r1".to_string()
                }
            );
            assert_eq!(decoded, entries);
            assert_eq!(hidden, 3);
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let append = DaemonMessage::TranscriptAppend {
        source: TranscriptSource::DispatchRun {
            run_id: "r1".to_string(),
        },
        entries: entries.clone(),
        ended: true,
    };
    let json = serde_json::to_string(&append).expect("serialize");
    assert!(json.contains(r#""type":"transcript_append""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::TranscriptAppend {
            source,
            entries: decoded,
            ended,
        } => {
            assert_eq!(
                source,
                TranscriptSource::DispatchRun {
                    run_id: "r1".to_string()
                }
            );
            assert_eq!(decoded, entries);
            assert!(ended);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn transcript_source_subagent_round_trips() {
    let source = TranscriptSource::Subagent {
        session_id: "s1".to_string(),
        agent_id: "a1b2".to_string(),
    };
    let json = serde_json::to_string(&source).expect("serializes");
    assert_eq!(
        json,
        r#"{"kind":"subagent","session_id":"s1","agent_id":"a1b2"}"#
    );
    let back: TranscriptSource = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, source);
}

#[test]
fn run_subagent_transcript_source_round_trips() {
    let source = TranscriptSource::RunSubagent {
        run_id: "r1".to_string(),
        agent_id: "a1".to_string(),
    };
    let json = serde_json::to_string(&source).expect("serializes");
    assert_eq!(
        json,
        r#"{"kind":"run_subagent","run_id":"r1","agent_id":"a1"}"#
    );
    let back: TranscriptSource = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, source);
}

#[test]
fn an_unknown_transcript_source_decodes_as_unknown() {
    let msg: ClientMessage = serde_json::from_str(
        r#"{"type":"unfollow_transcript","source":{"kind":"hologram","agent_id":"a"}}"#,
    )
    .expect("an unknown source decodes in place");
    assert!(matches!(
        msg,
        ClientMessage::UnfollowTranscript {
            source: TranscriptSource::Unknown
        }
    ));
}

#[test]
fn chat_send_message_round_trips() {
    let msg = ClientMessage::ChatSend {
        session_id: "s1".to_string(),
        text: "and the clippy gate too".to_string(),
        request_id: Some("req-send".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_send""#));
    assert!(json.contains(r#""request_id":"req-send""#));
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ChatSend {
            session_id,
            text,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(text, "and the clippy gate too");
            assert_eq!(request_id.as_deref(), Some("req-send"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_answer_message_round_trips() {
    for answer in [
        ChatAnswerKind::Option { number: 2 },
        ChatAnswerKind::Toggle { number: 1 },
        ChatAnswerKind::Submit,
        ChatAnswerKind::TypeSomething {
            text: "none of these".to_string(),
        },
        ChatAnswerKind::AllowWithText {
            text: "only this once".to_string(),
        },
        ChatAnswerKind::DenyWithText {
            text: "use the staging dir".to_string(),
        },
        ChatAnswerKind::Back,
        ChatAnswerKind::Skip,
        ChatAnswerKind::Reveal,
    ] {
        let msg = ClientMessage::ChatAnswer {
            session_id: "s1".to_string(),
            prompt_id: "p1".to_string(),
            answer: answer.clone(),
            request_id: Some("req-answer".to_string()),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"chat_answer""#));
        assert!(json.contains(r#""request_id":"req-answer""#));
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::ChatAnswer {
                session_id,
                prompt_id,
                answer: decoded,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(prompt_id, "p1");
                assert_eq!(decoded, answer, "{json}");
                assert_eq!(request_id.as_deref(), Some("req-answer"));
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }
}

#[test]
fn chat_pull_and_send_draft_messages_round_trip() {
    let pull = ClientMessage::ChatPullDraft {
        session_id: "s1".to_string(),
        request_id: Some("req-pull".to_string()),
    };
    let json = serde_json::to_string(&pull).expect("serialize");
    assert!(json.contains(r#""type":"chat_pull_draft""#), "{json}");
    assert!(json.contains(r#""request_id":"req-pull""#), "{json}");
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ChatPullDraft {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-pull"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let send = ClientMessage::ChatSendDraft {
        session_id: "s1".to_string(),
        request_id: None,
    };
    let json = serde_json::to_string(&send).expect("serialize");
    assert_eq!(json, r#"{"type":"chat_send_draft","session_id":"s1"}"#);
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ChatSendDraft {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_clear_draft_message_round_trips() {
    let clear = ClientMessage::ChatClearDraft {
        session_id: "s1".to_string(),
        request_id: Some("req-clear".to_string()),
    };
    let json = serde_json::to_string(&clear).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"chat_clear_draft","session_id":"s1","request_id":"req-clear"}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ChatClearDraft {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-clear"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"chat_clear_draft","session_id":"s1"}"#;
    match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
        ClientMessage::ChatClearDraft { request_id, .. } => assert_eq!(request_id, None),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_sent_message_round_trips() {
    let msg = DaemonMessage::ChatSent {
        session_id: "s1".to_string(),
        request_id: "req-send".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_sent""#), "{json}");
    assert!(json.contains(r#""request_id":"req-send""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ChatSent {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id, "req-send");
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_draft_message_round_trips() {
    let msg = DaemonMessage::ChatDraft {
        session_id: "s1".to_string(),
        request_id: Some("req-pull".to_string()),
        text: "add a done command\nthen a list command".to_string(),
        cleared: true,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_draft""#), "{json}");
    assert!(json.contains(r#""request_id":"req-pull""#), "{json}");
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ChatDraft {
            session_id,
            request_id,
            text,
            cleared,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-pull"));
            assert_eq!(text, "add a done command\nthen a list command");
            assert!(cleared);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"chat_draft","session_id":"s1","text":"hi","cleared":false}"#;
    match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
        DaemonMessage::ChatDraft {
            request_id,
            cleared,
            ..
        } => {
            assert_eq!(request_id, None);
            assert!(!cleared);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn search_files_message_round_trips() {
    let msg = ClientMessage::SearchFiles {
        session_id: "s1".to_string(),
        query: "lib".to_string(),
        limit: Some(5),
        request_id: Some("req-files".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"search_files","session_id":"s1","query":"lib","limit":5,"request_id":"req-files"}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::SearchFiles {
            session_id,
            query,
            limit,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(query, "lib");
            assert_eq!(limit, Some(5));
            assert_eq!(request_id.as_deref(), Some("req-files"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"search_files","session_id":"s1","query":""}"#;
    match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
        ClientMessage::SearchFiles {
            query,
            limit,
            request_id,
            ..
        } => {
            assert_eq!(query, "");
            assert_eq!(limit, None);
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn file_matches_message_round_trips() {
    let msg = DaemonMessage::FileMatches {
        session_id: "s1".to_string(),
        matches: vec![FileMatch {
            path: "src/lib.rs".to_string(),
            reference: "@src/lib.rs".to_string(),
        }],
        truncated: true,
        request_id: Some("req-files".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"file_matches","session_id":"s1","matches":[{"path":"src/lib.rs","reference":"@src/lib.rs"}],"truncated":true,"request_id":"req-files"}"#
    );
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::FileMatches {
            session_id,
            matches,
            truncated,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].path, "src/lib.rs");
            assert_eq!(matches[0].reference, "@src/lib.rs");
            assert!(truncated);
            assert_eq!(request_id.as_deref(), Some("req-files"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"file_matches","session_id":"s1"}"#;
    match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
        DaemonMessage::FileMatches {
            matches,
            truncated,
            request_id,
            ..
        } => {
            assert_eq!(matches.len(), 0);
            assert!(!truncated);
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn list_catalog_round_trips() {
    let msg = ClientMessage::ListCatalog {
        session_id: "s1".to_string(),
        request_id: Some("req-cat".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"list_catalog","session_id":"s1","request_id":"req-cat"}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::ListCatalog {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-cat"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"list_catalog","session_id":"s1"}"#;
    match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
        ClientMessage::ListCatalog { request_id, .. } => assert_eq!(request_id, None),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn catalog_round_trips_with_and_without_a_description() {
    let msg = DaemonMessage::Catalog {
        session_id: "s1".to_string(),
        entries: vec![
            CatalogEntry {
                name: "compact".to_string(),
                kind: CatalogEntryKind::Command,
                description: Some("Compress the conversation.".to_string()),
                source: CatalogEntrySource::BuiltIn,
                opens_terminal: false,
            },
            CatalogEntry {
                name: "deploy".to_string(),
                kind: CatalogEntryKind::Skill,
                description: None,
                source: CatalogEntrySource::Project,
                opens_terminal: true,
            },
        ],
        request_id: Some("req-cat".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"catalog","session_id":"s1","entries":[{"name":"compact","kind":"command","description":"Compress the conversation.","source":"built_in","opens_terminal":false},{"name":"deploy","kind":"skill","source":"project","opens_terminal":true}],"request_id":"req-cat"}"#
    );
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::Catalog {
            session_id,
            entries,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(entries.len(), 2);
            assert_eq!(
                entries[0].description.as_deref(),
                Some("Compress the conversation.")
            );
            assert_eq!(entries[0].source, CatalogEntrySource::BuiltIn);
            assert_eq!(entries[1].kind, CatalogEntryKind::Skill);
            assert_eq!(entries[1].description, None);
            assert!(entries[1].opens_terminal);
            assert_eq!(request_id.as_deref(), Some("req-cat"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"catalog","session_id":"s1"}"#;
    match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
        DaemonMessage::Catalog {
            entries,
            request_id,
            ..
        } => {
            assert_eq!(entries.len(), 0);
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn get_tool_result_and_tool_result_round_trip() {
    let msg = ClientMessage::GetToolResult {
        session_id: "s1".to_string(),
        tool_id: "toolu_1".to_string(),
        request_id: Some("req-tr".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"get_tool_result","session_id":"s1","tool_id":"toolu_1","request_id":"req-tr"}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::GetToolResult {
            session_id,
            tool_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(tool_id, "toolu_1");
            assert_eq!(request_id.as_deref(), Some("req-tr"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"get_tool_result","session_id":"s1","tool_id":"toolu_1"}"#;
    match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
        ClientMessage::GetToolResult { request_id, .. } => assert_eq!(request_id, None),
        other => panic!("unexpected variant: {other:?}"),
    }

    let reply = DaemonMessage::ToolResult {
        session_id: "s1".to_string(),
        tool_id: "toolu_1".to_string(),
        text: Some("the whole result".to_string()),
        truncated: true,
        request_id: Some("req-tr".to_string()),
    };
    let json = serde_json::to_string(&reply).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"tool_result","session_id":"s1","tool_id":"toolu_1","text":"the whole result","truncated":true,"request_id":"req-tr"}"#
    );
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ToolResult {
            session_id,
            tool_id,
            text,
            truncated,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(tool_id, "toolu_1");
            assert_eq!(text.as_deref(), Some("the whole result"));
            assert!(truncated);
            assert_eq!(request_id.as_deref(), Some("req-tr"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_tool_result_without_text_or_truncated_decodes() {
    let bare = r#"{"type":"tool_result","session_id":"s1","tool_id":"toolu_1"}"#;
    match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
        DaemonMessage::ToolResult {
            session_id,
            tool_id,
            text,
            truncated,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(tool_id, "toolu_1");
            assert_eq!(text, None);
            assert!(!truncated);
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_catalog_entry_of_an_unknown_kind_or_source_still_decodes() {
    let json = r#"{"type":"catalog","session_id":"s1","entries":[{"name":"x","kind":"macro","source":"plugin"},{"name":"y","kind":"command","source":"user","opens_terminal":true}]}"#;
    match serde_json::from_str::<DaemonMessage>(json).expect("deserialize") {
        DaemonMessage::Catalog { entries, .. } => {
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].kind, CatalogEntryKind::Unknown);
            assert_eq!(entries[0].source, CatalogEntrySource::Unknown);
            assert!(!entries[0].opens_terminal);
            assert_eq!(entries[1].kind, CatalogEntryKind::Command);
            assert_eq!(entries[1].source, CatalogEntrySource::User);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}
