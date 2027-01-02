//! Tests of Linear messages, chat messages and entries, summaries and prompts.

use chrono::{DateTime, Utc};

use super::super::*;

fn sample_chat_entries() -> Vec<ChatEntry> {
    vec![
        ChatEntry::User {
            id: "u1".to_string(),
            text: "run the tests".to_string(),
            pending: true,
        },
        ChatEntry::Answer {
            id: "a1".to_string(),
            text: "Running them now.".to_string(),
            live: true,
        },
        ChatEntry::Thinking {
            id: "t1".to_string(),
            secs: Some(14),
        },
        ChatEntry::Tool {
            id: "tool1".to_string(),
            name: "Bash".to_string(),
            summary: "cargo nextest run".to_string(),
            input: r#"{"command":"cargo nextest run"}"#.to_string(),
            result: Some(ToolOutcome {
                text: "ok".to_string(),
                is_error: false,
            }),
            parent_id: Some("a1".to_string()),
            tail_paths: Vec::new(),
            kind: ToolKind::Run,
            script: None,
        },
        ChatEntry::System {
            id: "sys1".to_string(),
            text: "Conversation cleared".to_string(),
        },
        ChatEntry::Agent {
            id: "ag1".to_string(),
            from: "yaat-3a".to_string(),
            text: "The fix is on main.".to_string(),
        },
        ChatEntry::Receipt {
            id: "rec1".to_string(),
            question: "Allow Bash?".to_string(),
            answer: "Yes".to_string(),
        },
        ChatEntry::TurnEnd {
            id: "end1".to_string(),
            duration_ms: Some(1200),
        },
    ]
}

fn sample_chat_screen() -> ChatScreen {
    ChatScreen {
        composer: ComposerState::Dialog,
        prompt: Some(ChatPrompt {
            id: "p1".to_string(),
            kind: ChatPromptKind::Permission,
            subject: "Bash".to_string(),
            body: "cargo nextest run".to_string(),
            options: vec![ChatOption {
                number: 1,
                label: "Yes".to_string(),
                description: Some("Allow this command".to_string()),
                selected: true,
            }],
            questions: vec![ChatQuestionTab {
                label: "Command".to_string(),
                answered: false,
                current: true,
            }],
            can_amend: true,
            always_allow_tip: Some("Saved in .claude/settings.json".to_string()),
            multi: true,
            cursor: Some(2),
            adjust: None,
            preview: None,
        }),
    }
}

#[test]
fn linear_context_round_trips() {
    let msg = DaemonMessage::LinearContext {
        team_keys: vec!["RT".to_string(), "LL".to_string()],
        workspace: Some("leftos".to_string()),
        key_configured: true,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"linear_context","team_keys":["RT","LL"],"workspace":"leftos","key_configured":true}"#
    );
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::LinearContext {
            team_keys,
            workspace,
            key_configured,
        } => {
            assert_eq!(team_keys, vec!["RT".to_string(), "LL".to_string()]);
            assert_eq!(workspace.as_deref(), Some("leftos"));
            assert!(key_configured);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"linear_context"}"#;
    match serde_json::from_str::<DaemonMessage>(bare).expect("deserialize") {
        DaemonMessage::LinearContext {
            team_keys,
            workspace,
            key_configured,
        } => {
            assert_eq!(team_keys.len(), 0);
            assert_eq!(workspace, None);
            assert!(!key_configured);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn the_linear_settings_feature_is_linear_settings() {
    assert_eq!(FEATURE_LINEAR_SETTINGS, "linear_settings");
}

#[test]
fn linear_settings_requests_round_trip() {
    let set = ClientMessage::SetLinearKey {
        key: Some(Secret("lin_api_very_secret".to_string())),
        request_id: Some("req-l1".to_string()),
    };
    let debug = format!("{set:?}");
    assert!(!debug.contains("lin_api_very_secret"), "{debug}");
    let json = serde_json::to_string(&set).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"set_linear_key","key":"lin_api_very_secret","request_id":"req-l1"}"#
    );
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::SetLinearKey { key, request_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(key, Some(Secret("lin_api_very_secret".to_string())));
    assert_eq!(request_id.as_deref(), Some("req-l1"));
    let clear: ClientMessage =
        serde_json::from_str(r#"{"type":"set_linear_key"}"#).expect("a clear decodes");
    assert!(matches!(
        clear,
        ClientMessage::SetLinearKey {
            key: None,
            request_id: None
        }
    ));

    let enabled = ClientMessage::SetLinearEnabled {
        enabled: false,
        request_id: Some("req-l2".to_string()),
    };
    let json = serde_json::to_string(&enabled).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"set_linear_enabled","enabled":false,"request_id":"req-l2"}"#
    );
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(
        back,
        ClientMessage::SetLinearEnabled { enabled: false, request_id: Some(id) } if id == "req-l2"
    ));

    let test = ClientMessage::TestLinear {
        request_id: Some("req-l3".to_string()),
    };
    let json = serde_json::to_string(&test).expect("serialize");
    assert_eq!(json, r#"{"type":"test_linear","request_id":"req-l3"}"#);
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(
        back,
        ClientMessage::TestLinear { request_id: Some(id) } if id == "req-l3"
    ));
}

#[test]
fn linear_status_and_test_round_trip() {
    let status = DaemonMessage::LinearStatus {
        enabled: true,
        key: LinearKeyState::Environment,
        workspace_name: Some("Acme".to_string()),
        team_keys: vec!["RT".to_string()],
        last_error: Some("Linear answered HTTP 500".to_string()),
        key_saved: true,
    };
    let json = serde_json::to_string(&status).expect("serialize");
    assert!(json.contains(r#""type":"linear_status""#), "{json}");
    assert!(json.contains(r#""key":"environment""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::LinearStatus {
        enabled,
        key,
        workspace_name,
        team_keys,
        last_error,
        key_saved,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert!(enabled);
    assert_eq!(key, LinearKeyState::Environment);
    assert_eq!(workspace_name.as_deref(), Some("Acme"));
    assert_eq!(team_keys, vec!["RT".to_string()]);
    assert_eq!(last_error.as_deref(), Some("Linear answered HTTP 500"));
    assert!(key_saved);

    let reply = DaemonMessage::LinearTest {
        workspace_name: None,
        team_keys: Vec::new(),
        error: Some("Linear refused the API key".to_string()),
        request_id: Some("req-l4".to_string()),
    };
    let json = serde_json::to_string(&reply).expect("serialize");
    assert!(json.contains(r#""type":"linear_test""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::LinearTest {
        workspace_name,
        team_keys,
        error,
        request_id,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(workspace_name, None);
    assert_eq!(team_keys, Vec::<String>::new());
    assert_eq!(error.as_deref(), Some("Linear refused the API key"));
    assert_eq!(request_id.as_deref(), Some("req-l4"));
}

#[test]
fn a_bare_linear_status_decodes_with_the_defaults() {
    let bare = r#"{"type":"linear_status","enabled":false,"key":"stored"}"#;
    let DaemonMessage::LinearStatus {
        enabled,
        key,
        workspace_name,
        team_keys,
        last_error,
        key_saved,
    } = serde_json::from_str::<DaemonMessage>(bare).expect("deserialize")
    else {
        panic!("decoded as another message: {bare}");
    };
    assert!(!enabled);
    assert_eq!(key, LinearKeyState::Stored);
    assert_eq!(workspace_name, None);
    assert_eq!(team_keys, Vec::<String>::new());
    assert_eq!(last_error, None);
    assert!(!key_saved, "an older daemon's status reads as no saved key");
}

#[test]
fn an_unknown_linear_key_state_decodes_as_unknown() {
    let state: LinearKeyState =
        serde_json::from_str(r#""later""#).expect("an unknown state decodes");
    assert_eq!(state, LinearKeyState::Unknown);
}

#[test]
fn get_linear_issues_round_trips() {
    let msg = ClientMessage::GetLinearIssues {
        identifiers: vec!["RT-134".to_string(), "RT-116".to_string()],
        request_id: Some("req-linear".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"get_linear_issues","identifiers":["RT-134","RT-116"],"request_id":"req-linear"}"#
    );
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::GetLinearIssues {
            identifiers,
            request_id,
        } => {
            assert_eq!(
                identifiers,
                vec!["RT-134".to_string(), "RT-116".to_string()]
            );
            assert_eq!(request_id.as_deref(), Some("req-linear"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let bare = r#"{"type":"get_linear_issues","identifiers":["RT-1"]}"#;
    match serde_json::from_str::<ClientMessage>(bare).expect("deserialize") {
        ClientMessage::GetLinearIssues { request_id, .. } => assert_eq!(request_id, None),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn linear_issues_round_trip_with_every_field_and_with_only_the_required_ones() {
    let fetched_at = "2026-11-18T09:30:00Z"
        .parse::<DateTime<Utc>>()
        .expect("a valid time");
    let updated_at = "2026-11-17T12:00:00Z"
        .parse::<DateTime<Utc>>()
        .expect("a valid time");
    let msg = DaemonMessage::LinearIssues {
        issues: vec![
            LinearIssue {
                identifier: "RT-134".to_string(),
                title: "Linear protocol messages".to_string(),
                url: "https://linear.app/leftos/issue/RT-134/linear-protocol-messages".to_string(),
                state: Some(LinearState {
                    name: "In Progress".to_string(),
                    kind: LinearStateKind::Started,
                    color: "#f2c94c".to_string(),
                }),
                priority: 2,
                priority_label: "High".to_string(),
                project: Some("Linear links".to_string()),
                releases: vec!["v0.9.0-alpha".to_string()],
                assignee: Some("Sam".to_string()),
                updated_at: Some(updated_at),
                completed_at: None,
                fetched_at,
                stale: false,
            },
            LinearIssue {
                identifier: "RT-1".to_string(),
                title: "Bare issue".to_string(),
                url: "https://linear.app/leftos/issue/RT-1".to_string(),
                state: None,
                priority: 0,
                priority_label: String::new(),
                project: None,
                releases: Vec::new(),
                assignee: None,
                updated_at: None,
                completed_at: None,
                fetched_at,
                stale: false,
            },
        ],
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r##"{"type":"linear_issues","issues":[{"identifier":"RT-134","title":"Linear protocol messages","url":"https://linear.app/leftos/issue/RT-134/linear-protocol-messages","state":{"name":"In Progress","kind":"started","color":"#f2c94c"},"priority":2,"priority_label":"High","project":"Linear links","releases":["v0.9.0-alpha"],"assignee":"Sam","updated_at":"2026-11-17T12:00:00Z","fetched_at":"2026-11-18T09:30:00Z","stale":false},{"identifier":"RT-1","title":"Bare issue","url":"https://linear.app/leftos/issue/RT-1","priority":0,"priority_label":"","releases":[],"fetched_at":"2026-11-18T09:30:00Z","stale":false}]}"##
    );
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::LinearIssues { issues } => {
            assert_eq!(issues.len(), 2);
            let full = &issues[0];
            assert_eq!(full.identifier, "RT-134");
            assert_eq!(full.priority, 2);
            assert_eq!(full.priority_label, "High");
            assert_eq!(full.project.as_deref(), Some("Linear links"));
            assert_eq!(full.releases, vec!["v0.9.0-alpha".to_string()]);
            assert_eq!(full.assignee.as_deref(), Some("Sam"));
            let state = full.state.as_ref().expect("state");
            assert_eq!(state.name, "In Progress");
            assert_eq!(state.kind, LinearStateKind::Started);
            assert_eq!(state.color, "#f2c94c");
            assert_eq!(full.updated_at, Some(updated_at));
            assert_eq!(full.fetched_at, fetched_at);
            assert!(!full.stale);
            let bare = &issues[1];
            assert_eq!(bare.state, None);
            assert_eq!(bare.priority, 0);
            assert_eq!(bare.priority_label, "");
            assert_eq!(bare.project, None);
            assert_eq!(bare.releases.len(), 0);
            assert_eq!(bare.assignee, None);
            assert_eq!(bare.updated_at, None);
            assert_eq!(bare.fetched_at, fetched_at);
            assert!(!bare.stale);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_linear_issue_without_completed_at_still_reads() {
    let completed_at = "2026-11-17T12:30:00Z"
        .parse::<DateTime<Utc>>()
        .expect("a valid time");
    let issue = LinearIssue {
        identifier: "RT-7".to_string(),
        title: "Done issue".to_string(),
        url: "https://linear.app/leftos/issue/RT-7".to_string(),
        state: None,
        priority: 0,
        priority_label: String::new(),
        project: None,
        releases: Vec::new(),
        assignee: None,
        updated_at: None,
        completed_at: Some(completed_at),
        fetched_at: completed_at,
        stale: false,
    };
    let json = serde_json::to_string(&issue).expect("serialize");
    assert!(
        json.contains(r#""completed_at":"2026-11-17T12:30:00Z""#),
        "{json}"
    );
    let back: LinearIssue = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, issue);

    let old = r#"{"identifier":"RT-7","title":"Done issue","url":"https://linear.app/leftos/issue/RT-7","fetched_at":"2026-11-17T12:30:00Z"}"#;
    let read: LinearIssue = serde_json::from_str(old).expect("an older copy reads");
    assert_eq!(read.completed_at, None);
    let without = serde_json::to_string(&LinearIssue {
        completed_at: None,
        ..issue
    })
    .expect("serialize");
    assert!(!without.contains("completed_at"), "{without}");
}

#[test]
fn a_linear_state_of_an_unknown_type_still_decodes() {
    let json = r##"{"type":"linear_issues","issues":[{"identifier":"RT-1","title":"x","url":"https://linear.app/leftos/issue/RT-1","state":{"name":"Paused","kind":"paused","color":"#999999"},"fetched_at":"2026-11-18T09:30:00Z"}]}"##;
    match serde_json::from_str::<DaemonMessage>(json).expect("deserialize") {
        DaemonMessage::LinearIssues { issues } => {
            assert_eq!(issues.len(), 1);
            let state = issues[0].state.as_ref().expect("state");
            assert_eq!(state.kind, LinearStateKind::Unknown);
            assert_eq!(state.name, "Paused");
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_message_round_trips() {
    let msg = DaemonMessage::Chat {
        session_id: "s1".to_string(),
        entries: sample_chat_entries(),
        hidden: 3,
        screen: sample_chat_screen(),
        request_id: Some("req-chat".to_string()),
        catching_up: false,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat""#));
    assert!(json.contains(r#""request_id":"req-chat""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::Chat {
            session_id,
            entries,
            hidden,
            screen,
            request_id,
            ..
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(entries, sample_chat_entries());
            assert_eq!(hidden, 3);
            assert_eq!(screen, sample_chat_screen());
            assert_eq!(request_id.as_deref(), Some("req-chat"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_append_message_round_trips() {
    let entries = sample_chat_entries();
    let msg = DaemonMessage::ChatAppend {
        session_id: "s1".to_string(),
        entries: entries.clone(),
        removed: vec!["live:m1".to_string()],
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_append""#));
    assert!(json.contains(r#""removed":["live:m1"]"#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ChatAppend {
            session_id,
            entries: decoded,
            removed,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(decoded, entries);
            assert_eq!(removed, vec!["live:m1".to_string()]);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_chat_append_without_removed_decodes() {
    let json = r#"{"type":"chat_append","session_id":"s1","entries":[
            {"kind":"system","id":"sys1","text":"Conversation cleared"}]}"#;
    match serde_json::from_str::<DaemonMessage>(json).expect("an older append decodes") {
        DaemonMessage::ChatAppend {
            entries, removed, ..
        } => {
            assert_eq!(entries.len(), 1);
            assert_eq!(removed, Vec::<String>::new());
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_screen_changed_message_round_trips() {
    let screen = sample_chat_screen();
    let msg = DaemonMessage::ChatScreenChanged {
        session_id: "s1".to_string(),
        screen: screen.clone(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_screen_changed""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ChatScreenChanged {
            session_id,
            screen: decoded,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(decoded, screen);
            let prompt = decoded.prompt.expect("the prompt survives");
            assert!(prompt.multi);
            assert_eq!(prompt.cursor, Some(2));
            assert!(prompt.questions[0].current);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

fn sample_stretch_lines() -> Vec<StretchLine> {
    let at = |text: &str| text.parse::<DateTime<Utc>>().expect("a valid time");
    vec![
        StretchLine {
            id: "u-1".to_string(),
            from_entry: "u-1".to_string(),
            to_entry: "t-2".to_string(),
            started_at: Some(at("2026-10-30T10:00:00Z")),
            ended_at: Some(at("2026-10-30T10:04:00Z")),
            text: "Fix the login bug (4m, 1 tool)".to_string(),
            source: SummarySource::Template,
        },
        StretchLine {
            id: "u-1#1".to_string(),
            from_entry: "a-3".to_string(),
            to_entry: "a-3".to_string(),
            started_at: None,
            ended_at: None,
            text: "Done".to_string(),
            source: SummarySource::Model,
        },
    ]
}

#[test]
fn a_stretch_line_round_trips_and_leaves_out_unknown_times() {
    let lines = sample_stretch_lines();
    for line in &lines {
        let json = serde_json::to_string(line).expect("serialize");
        assert_eq!(
            json.contains("started_at"),
            line.started_at.is_some(),
            "{json}"
        );
        let decoded: StretchLine = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(&decoded, line);
    }
    let json = serde_json::to_string(&lines[0]).expect("serialize");
    assert!(json.contains(r#""source":"template""#), "{json}");
    assert!(json.contains(r#""from_entry":"u-1""#), "{json}");
}

#[test]
fn load_summary_message_round_trips() {
    let msg = ClientMessage::LoadSummary {
        session_id: "s1".to_string(),
        request_id: Some("req-summary".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"load_summary""#));
    assert!(json.contains(r#""request_id":"req-summary""#));
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::LoadSummary {
            session_id,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(request_id.as_deref(), Some("req-summary"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn unload_summary_message_round_trips() {
    let msg = ClientMessage::UnloadSummary {
        session_id: "s1".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(json, r#"{"type":"unload_summary","session_id":"s1"}"#);
    match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
        ClientMessage::UnloadSummary { session_id } => assert_eq!(session_id, "s1"),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn summary_message_round_trips() {
    let msg = DaemonMessage::Summary {
        session_id: "s1".to_string(),
        lines: sample_stretch_lines(),
        request_id: Some("req-summary".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"summary""#));
    assert!(json.contains(r#""request_id":"req-summary""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::Summary {
            session_id,
            lines,
            request_id,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(lines, sample_stretch_lines());
            assert_eq!(request_id.as_deref(), Some("req-summary"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn summary_append_message_round_trips() {
    let msg = DaemonMessage::SummaryAppend {
        session_id: "s1".to_string(),
        lines: sample_stretch_lines(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"summary_append""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::SummaryAppend { session_id, lines } => {
            assert_eq!(session_id, "s1");
            assert_eq!(lines, sample_stretch_lines());
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn chat_model_message_round_trips() {
    let msg = DaemonMessage::ChatModel {
        session_id: "s1".to_string(),
        model: Some("model-7".to_string()),
        label: Some("Model 7".to_string()),
        effort: Some("high".to_string()),
        switch_command: Some("/model".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_model""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ChatModel {
            session_id,
            model,
            label,
            effort,
            switch_command,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(model.as_deref(), Some("model-7"));
            assert_eq!(label.as_deref(), Some("Model 7"));
            assert_eq!(effort.as_deref(), Some("high"));
            assert_eq!(switch_command.as_deref(), Some("/model"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
    let cleared = DaemonMessage::ChatModel {
        session_id: "s1".to_string(),
        model: None,
        label: None,
        effort: None,
        switch_command: None,
    };
    let json = serde_json::to_string(&cleared).expect("serialize");
    assert_eq!(json, r#"{"type":"chat_model","session_id":"s1"}"#);
    assert!(matches!(
        serde_json::from_str::<DaemonMessage>(&json).expect("deserialize"),
        DaemonMessage::ChatModel {
            model: None,
            label: None,
            switch_command: None,
            ..
        }
    ));
    assert_eq!(FEATURE_CHAT_MODEL, "chat_model");
}

#[test]
fn chat_work_message_round_trips() {
    let since = "2026-10-30T12:00:00Z"
        .parse::<DateTime<Utc>>()
        .expect("a valid time");
    let subagents = vec![
        WorkSubagent {
            id: "a1".to_string(),
            description: "Explore the map".to_string(),
            agent_type: Some("Explore".to_string()),
            since: Some(since),
            from_screen: false,
        },
        WorkSubagent {
            id: String::new(),
            description: String::new(),
            agent_type: None,
            since: None,
            from_screen: true,
        },
    ];
    let shells = vec![WorkShell {
        id: "b1".to_string(),
        description: "Run tests".to_string(),
        command: Some("cargo test".to_string()),
        since: Some(since),
        from_screen: false,
    }];
    let msg = DaemonMessage::ChatWork {
        session_id: "s1".to_string(),
        subagents: subagents.clone(),
        shells: shells.clone(),
        wakeup_at: Some(since),
        compacting_since: Some(since - chrono::TimeDelta::seconds(12)),
        activity: Some("Build both repos".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"chat_work""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::ChatWork {
            session_id,
            subagents: read_subagents,
            shells: read_shells,
            wakeup_at,
            compacting_since,
            activity,
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(activity.as_deref(), Some("Build both repos"));
            assert_eq!(
                compacting_since,
                Some(since - chrono::TimeDelta::seconds(12))
            );
            assert_eq!(read_subagents, subagents);
            assert_eq!(read_shells, shells);
            assert_eq!(wakeup_at, Some(since));
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_chat_work_without_a_compaction_leaves_the_field_out_and_decodes_to_none() {
    let msg = DaemonMessage::ChatWork {
        session_id: "s1".to_string(),
        subagents: Vec::new(),
        shells: Vec::new(),
        wakeup_at: None,
        compacting_since: None,
        activity: None,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(!json.contains("compacting_since"), "{json}");
    assert!(!json.contains("activity"), "{json}");
    let older = r#"{"type":"chat_work","session_id":"s1","subagents":[],"shells":[]}"#;
    match serde_json::from_str::<DaemonMessage>(older).expect("an older daemon's strip decodes") {
        DaemonMessage::ChatWork {
            compacting_since,
            activity,
            ..
        } => {
            assert_eq!(compacting_since, None);
            assert_eq!(activity, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn a_chat_prompt_without_multi_cursor_or_current_decodes() {
    let json = r#"{"id":"p1","kind":"question","subject":"Pick","body":"",
            "questions":[{"label":"Next fn","answered":true}]}"#;
    let prompt: ChatPrompt = serde_json::from_str(json).expect("an older prompt decodes");
    assert!(!prompt.multi);
    assert_eq!(prompt.cursor, None);
    assert!(!prompt.questions[0].current);
}

#[test]
fn an_agent_entry_round_trips_as_kind_agent() {
    let entry = ChatEntry::Agent {
        id: "ag1".to_string(),
        from: "yaat-3a".to_string(),
        text: "The fix is on main.".to_string(),
    };
    let json = serde_json::to_string(&entry).expect("serialize");
    assert_eq!(
        json,
        r#"{"kind":"agent","id":"ag1","from":"yaat-3a","text":"The fix is on main."}"#
    );
    let decoded: ChatEntry = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, entry);
}

#[test]
fn chat_entry_round_trips_every_variant() {
    for entry in sample_chat_entries() {
        let json = serde_json::to_string(&entry).expect("serialize");
        let decoded: ChatEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, entry, "{json}");
    }
    // Unset optionals stay off the wire and decode back to `None`.
    for entry in [
        ChatEntry::Thinking {
            id: "t2".to_string(),
            secs: None,
        },
        ChatEntry::Tool {
            id: "tool2".to_string(),
            name: "Read".to_string(),
            summary: "README.md".to_string(),
            input: String::new(),
            result: None,
            parent_id: None,
            tail_paths: Vec::new(),
            kind: ToolKind::Read,
            script: None,
        },
        ChatEntry::TurnEnd {
            id: "end2".to_string(),
            duration_ms: None,
        },
    ] {
        let json = serde_json::to_string(&entry).expect("serialize");
        let decoded: ChatEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, entry, "{json}");
    }
}

#[test]
fn chat_entry_unknown_kind_decodes_to_unknown() {
    let entry: ChatEntry =
        serde_json::from_str(r#"{"kind":"hologram","id":"x1"}"#).expect("decode");
    assert_eq!(entry, ChatEntry::Unknown);

    // An unknown row inside a message leaves the message decodable.
    let json = r#"{"type":"chat_append","session_id":"s1","entries":[
            {"kind":"hologram","id":"x1"},
            {"kind":"system","id":"sys2","text":"Conversation cleared"}]}"#;
    match serde_json::from_str::<DaemonMessage>(json).expect("decode message") {
        DaemonMessage::ChatAppend {
            session_id,
            entries,
            ..
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0], ChatEntry::Unknown);
            assert_eq!(
                entries[1],
                ChatEntry::System {
                    id: "sys2".to_string(),
                    text: "Conversation cleared".to_string(),
                }
            );
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn composer_state_unknown_decodes_to_unknown() {
    let state: ComposerState = serde_json::from_str(r#"{"state":"teleporting"}"#).expect("decode");
    assert_eq!(state, ComposerState::Unknown);
    let known: ComposerState = serde_json::from_str(r#"{"state":"working"}"#).expect("decode");
    assert_eq!(known, ComposerState::Working);
    let overlay: ComposerState =
        serde_json::from_str(r#"{"state":"overlay","name":"help"}"#).expect("decode");
    assert_eq!(
        overlay,
        ComposerState::Overlay {
            name: "help".to_string()
        }
    );
}

#[test]
fn composer_state_suggestion_round_trips() {
    let state = ComposerState::Suggestion {
        text: "write todo.py".to_string(),
    };
    let json = serde_json::to_string(&state).expect("encode");
    assert_eq!(json, r#"{"state":"suggestion","text":"write todo.py"}"#);
    let back: ComposerState = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, state);
}

#[test]
fn chat_prompt_kind_unknown_decodes_to_unknown() {
    let kind: ChatPromptKind = serde_json::from_str(r#""telepathy""#).expect("decode");
    assert_eq!(kind, ChatPromptKind::Unknown);
    let known: ChatPromptKind = serde_json::from_str(r#""heads_up""#).expect("decode");
    assert_eq!(known, ChatPromptKind::HeadsUp);
    let picker: ChatPromptKind = serde_json::from_str(r#""model_picker""#).expect("decode");
    assert_eq!(picker, ChatPromptKind::ModelPicker);
    let confirm: ChatPromptKind = serde_json::from_str(r#""confirm""#).expect("decode");
    assert_eq!(confirm, ChatPromptKind::Confirm);
    assert_eq!(
        serde_json::to_string(&ChatPromptKind::ModelPicker).expect("encode"),
        r#""model_picker""#
    );
}

#[test]
fn an_overlay_prompt_kind_round_trips() {
    let json = serde_json::to_string(&ChatPromptKind::Overlay).expect("encode");
    assert_eq!(json, r#""overlay""#);
    let kind: ChatPromptKind = serde_json::from_str(&json).expect("decode");
    assert_eq!(kind, ChatPromptKind::Overlay);
}

#[test]
fn chat_prompt_kind_mcp_server_round_trips() {
    let json = serde_json::to_string(&ChatPromptKind::McpServer).expect("encode");
    assert_eq!(json, r#""mcp_server""#);
    let kind: ChatPromptKind = serde_json::from_str(&json).expect("decode");
    assert_eq!(kind, ChatPromptKind::McpServer);
}

#[test]
fn chat_answer_kind_unknown_decodes_to_unknown() {
    let answer: ChatAnswerKind = serde_json::from_str(r#"{"kind":"bribe"}"#).expect("decode");
    assert_eq!(answer, ChatAnswerKind::Unknown);
    let known: ChatAnswerKind =
        serde_json::from_str(r#"{"kind":"option","number":3}"#).expect("decode");
    assert_eq!(known, ChatAnswerKind::Option { number: 3 });
}

#[test]
fn chat_answer_kind_reveal_round_trips() {
    let json = serde_json::to_string(&ChatAnswerKind::Reveal).expect("encode");
    assert_eq!(json, r#"{"kind":"reveal"}"#);
    let back: ChatAnswerKind = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, ChatAnswerKind::Reveal);
}

#[test]
fn chat_answer_kind_adjust_round_trips() {
    let raise = ChatAnswerKind::Adjust { raise: true };
    let json = serde_json::to_string(&raise).expect("encode");
    assert_eq!(json, r#"{"kind":"adjust","raise":true}"#);
    let back: ChatAnswerKind = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, raise);
    let lower: ChatAnswerKind =
        serde_json::from_str(r#"{"kind":"adjust","raise":false}"#).expect("decode");
    assert_eq!(lower, ChatAnswerKind::Adjust { raise: false });
}

#[test]
fn chat_prompt_adjust_round_trips_and_defaults_to_none() {
    let mut prompt = ChatPrompt {
        id: "p1".to_owned(),
        kind: ChatPromptKind::ModelPicker,
        subject: "Select model".to_owned(),
        body: String::new(),
        options: Vec::new(),
        questions: Vec::new(),
        can_amend: false,
        always_allow_tip: None,
        multi: false,
        cursor: None,
        adjust: None,
        preview: None,
    };
    let bare = serde_json::to_string(&prompt).expect("encode");
    assert!(!bare.contains("adjust"), "{bare}");
    let back: ChatPrompt = serde_json::from_str(&bare).expect("decode");
    assert_eq!(back.adjust, None);
    prompt.adjust = Some("High effort".to_owned());
    let json = serde_json::to_string(&prompt).expect("encode");
    assert!(json.contains(r#""adjust":"High effort""#), "{json}");
    let back: ChatPrompt = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, prompt);
}

#[test]
fn chat_prompt_preview_round_trips_and_defaults_to_none() {
    let mut prompt = ChatPrompt {
        id: "p1".to_owned(),
        kind: ChatPromptKind::Question,
        subject: "Which layout?".to_owned(),
        body: String::new(),
        options: Vec::new(),
        questions: Vec::new(),
        can_amend: false,
        always_allow_tip: None,
        multi: false,
        cursor: Some(1),
        adjust: None,
        preview: None,
    };
    let bare = serde_json::to_string(&prompt).expect("encode");
    assert!(!bare.contains("preview"), "{bare}");
    let back: ChatPrompt = serde_json::from_str(&bare).expect("decode");
    assert_eq!(back.preview, None);
    prompt.preview = Some("+--+\n| A |\n+--+".to_owned());
    let json = serde_json::to_string(&prompt).expect("encode");
    assert!(json.contains(r#""preview":"+--+\n| A |\n+--+""#), "{json}");
    let back: ChatPrompt = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, prompt);
    prompt.preview = Some(String::new());
    let json = serde_json::to_string(&prompt).expect("encode");
    assert!(json.contains(r#""preview":"""#), "{json}");
    let back: ChatPrompt = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, prompt);
}

#[test]
fn chat_message_decodes_with_defaults() {
    let json = r#"{"type":"chat","session_id":"s1","screen":{"composer":{"state":"ready"}}}"#;
    match serde_json::from_str::<DaemonMessage>(json).expect("decode") {
        DaemonMessage::Chat {
            session_id,
            entries,
            hidden,
            screen,
            request_id,
            ..
        } => {
            assert_eq!(session_id, "s1");
            assert_eq!(entries, Vec::<ChatEntry>::new());
            assert_eq!(hidden, 0);
            assert_eq!(screen.composer, ComposerState::Ready);
            assert_eq!(screen.prompt, None);
            assert_eq!(request_id, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    // The prompt's vecs and flags default too, so a card is readable with
    // only its text.
    let bare_prompt = r#"{"type":"chat","session_id":"s1","screen":{
            "composer":{"state":"dialog"},
            "prompt":{"id":"p1","kind":"question","subject":"Which dir?","body":""}}}"#;
    match serde_json::from_str::<DaemonMessage>(bare_prompt).expect("decode") {
        DaemonMessage::Chat { screen, .. } => {
            let prompt = screen.prompt.expect("prompt");
            assert_eq!(prompt.kind, ChatPromptKind::Question);
            assert_eq!(prompt.options, Vec::<ChatOption>::new());
            assert_eq!(prompt.questions, Vec::<ChatQuestionTab>::new());
            assert!(!prompt.can_amend);
            assert_eq!(prompt.always_allow_tip, None);
        }
        other => panic!("unexpected variant: {other:?}"),
    }
}

/// A member as every release before the start sha wrote it.
const MEMBER_WITHOUT_START_SHA: &str =
    r#"{"repo_id":"r1","repo_name":"App","branch":"main","worktree_path":"X:\\wt\\app"}"#;

#[test]
fn session_member_without_start_sha_parses_as_none() {
    let member: SessionMember =
        serde_json::from_str(MEMBER_WITHOUT_START_SHA).expect("an older member parses");
    assert_eq!(member.worktree_path, r"X:\wt\app");
    assert_eq!(member.start_sha, None);
}

#[test]
fn session_member_skips_a_none_start_sha() {
    let mut member: SessionMember =
        serde_json::from_str(MEMBER_WITHOUT_START_SHA).expect("an older member parses");
    let bare = serde_json::to_string(&member).expect("serialize the member");
    assert!(!bare.contains("start_sha"), "absent when none: {bare}");

    member.start_sha = Some("0123abcd".to_owned());
    let value = serde_json::to_value(&member).expect("serialize the member");
    assert_eq!(value["start_sha"], "0123abcd");
    let back: SessionMember = serde_json::from_value(value).expect("parse it back");
    assert_eq!(back, member);
}
