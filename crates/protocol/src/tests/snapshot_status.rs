//! Tests of status labels, error codes, pending input, subagents and session roles.

use chrono::Utc;

use super::super::*;
use super::support::SNAPSHOT_WITHOUT_STATUS_SINCE;

/// The fixture snapshot with `status`, every lifecycle flag off and no
/// background work.
fn labelled(status: SessionStatus) -> SessionSnapshot {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    SessionSnapshot { status, ..snapshot }
}

#[test]
fn status_label_inactive_wins_over_everything() {
    let snapshot = SessionSnapshot {
        is_inactive: true,
        is_abandoned: true,
        is_orphan: true,
        ..labelled(SessionStatus::Working)
    };
    assert_eq!(status_label(&snapshot), StatusLabel::Inactive);
}

#[test]
fn status_label_abandoned_over_orphan() {
    let snapshot = SessionSnapshot {
        is_abandoned: true,
        is_orphan: true,
        ..labelled(SessionStatus::Working)
    };
    assert_eq!(status_label(&snapshot), StatusLabel::Abandoned);
}

#[test]
fn status_label_orphan_over_status() {
    let snapshot = SessionSnapshot {
        is_orphan: true,
        ..labelled(SessionStatus::Idle)
    };
    assert_eq!(status_label(&snapshot), StatusLabel::Orphan);
}

#[test]
fn status_label_spawning_is_starting() {
    assert_eq!(
        status_label(&labelled(SessionStatus::Spawning)),
        StatusLabel::Starting
    );
}

#[test]
fn status_label_awaiting_input() {
    assert_eq!(
        status_label(&labelled(SessionStatus::AwaitingInput)),
        StatusLabel::AwaitingInput
    );
}

#[test]
fn status_label_working() {
    for background in [false, true] {
        let snapshot = SessionSnapshot {
            background,
            ..labelled(SessionStatus::Working)
        };
        assert_eq!(
            status_label(&snapshot),
            StatusLabel::Working,
            "background {background}"
        );
    }
}

#[test]
fn status_label_idle_with_background_work() {
    let snapshot = SessionSnapshot {
        background: true,
        ..labelled(SessionStatus::Idle)
    };
    assert_eq!(status_label(&snapshot), StatusLabel::Background);
}

#[test]
fn status_label_idle() {
    assert_eq!(
        status_label(&labelled(SessionStatus::Idle)),
        StatusLabel::Idle
    );
}

#[test]
fn status_label_error() {
    assert_eq!(
        status_label(&labelled(SessionStatus::Error)),
        StatusLabel::Error
    );
}

#[test]
fn status_label_stopped_with_and_without_exit_code() {
    for exit_code in [Some(0), Some(3), None] {
        let snapshot = SessionSnapshot {
            exit_code,
            ..labelled(SessionStatus::Stopped)
        };
        assert_eq!(
            status_label(&snapshot),
            StatusLabel::Stopped,
            "exit {exit_code:?}"
        );
    }
}

#[test]
fn session_snapshot_status_seq_round_trips() {
    let mut snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    snapshot.status_seq = 7;
    let json = serde_json::to_string(&snapshot).expect("serialize");
    assert!(json.contains(r#""status_seq":7"#), "{json}");
    let decoded: SessionSnapshot = serde_json::from_str(&json).expect("decode");
    assert_eq!(decoded.status_seq, 7);
}

#[test]
fn error_without_code_decodes_and_omits_it() {
    let old: DaemonMessage =
        serde_json::from_str(r#"{"type":"error","message":"boom"}"#).expect("old error");
    assert!(
        matches!(&old, DaemonMessage::Error { code: None, .. }),
        "{old:?}"
    );
    let json = serde_json::to_string(&old).expect("serialize");
    assert!(!json.contains("code"), "{json}");
}

#[test]
fn error_with_code_round_trips() {
    let error = DaemonMessage::Error {
        message: "unknown session: s1".to_owned(),
        request_id: Some("req-4".to_owned()),
        code: Some(error_codes::NOT_FOUND.to_owned()),
    };
    let json = serde_json::to_string(&error).expect("serialize");
    assert!(json.contains(r#""code":"not_found""#), "{json}");
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("decode");
    assert!(
        matches!(
            &decoded,
            DaemonMessage::Error { code: Some(code), request_id: Some(id), .. }
                if code == "not_found" && id == "req-4"
        ),
        "{decoded:?}"
    );
}

fn inbound(json: &str) -> InboundClientMessage {
    InboundClientMessage::from_json_str(json).expect("valid JSON")
}

#[test]
fn inbound_request_id_reads_a_top_level_string_only() {
    assert_eq!(
        inbound(r#"{"type":"future_thing","request_id":"r1"}"#).request_id(),
        Some("r1")
    );
    assert_eq!(
        inbound(r#"{"type":"future_thing","request_id":7}"#).request_id(),
        None
    );
    assert_eq!(inbound(r#"{"type":"future_thing"}"#).request_id(), None);
    assert_eq!(
        inbound(r#"{"type":"future_thing","body":{"request_id":"r1"}}"#).request_id(),
        None
    );
    assert_eq!(inbound(r#"{"type":"list_repos"}"#).request_id(), None);
}

#[test]
fn inbound_names_known_type_tells_a_bad_field_from_an_unknown_type() {
    assert!(!inbound(r#"{"type":"future_thing","request_id":"r1"}"#).names_known_type());
    assert!(
        inbound(r#"{"type":"stop_session","session_id":7,"request_id":"r1"}"#).names_known_type()
    );
    assert!(!inbound(r#"{"request_id":"r1"}"#).names_known_type());
    assert!(!inbound(r#"{"type":"list_repos"}"#).names_known_type());
}

#[test]
fn a_pending_question_without_option_descriptions_decodes_with_none() {
    let question: PendingQuestion = serde_json::from_str(
        r#"{"question":"Which branch?","header":"","options":["main","dev"],"multi_select":false}"#,
    )
    .expect("a question from a daemon that predates descriptions");
    assert_eq!(question.option_descriptions, Vec::<String>::new());
    assert_eq!(question.options, ["main", "dev"]);
}

#[test]
fn a_pending_question_without_preview_reads_false() {
    // The JSON a daemon before previews sends.
    let question: PendingQuestion = serde_json::from_str(
        r#"{"question":"Which branch?","header":"","options":["main","dev"],"multi_select":false}"#,
    )
    .expect("a question from a daemon that predates previews");
    assert!(!question.preview);
}

#[test]
fn pending_input_round_trips() {
    let cases = vec![
        PendingInput::Question {
            questions: vec![
                PendingQuestion {
                    question: "Do you prefer tea or coffee?".to_owned(),
                    header: "Drink".to_owned(),
                    options: vec!["Tea".to_owned(), "Coffee".to_owned()],
                    option_descriptions: vec!["Hot leaves.".to_owned(), String::new()],
                    multi_select: true,
                    preview: false,
                },
                PendingQuestion {
                    question: "Which editor?".to_owned(),
                    header: String::new(),
                    options: Vec::new(),
                    option_descriptions: Vec::new(),
                    multi_select: false,
                    preview: false,
                },
            ],
        },
        PendingInput::Permission {
            tool_name: "Bash".to_owned(),
            summary: "echo hi > out.txt".to_owned(),
        },
        PendingInput::PlanApproval {
            plan: Some("1. Print toasty".to_owned()),
        },
        PendingInput::PlanApproval { plan: None },
        PendingInput::Other {
            message: "linear: which issue?".to_owned(),
        },
        PendingInput::Unknown,
    ];
    for original in cases {
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: PendingInput = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(original, decoded, "{json}");
    }

    let kinds = [
        (
            PendingInput::Question {
                questions: Vec::new(),
            },
            "question",
        ),
        (
            PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: String::new(),
            },
            "permission",
        ),
        (PendingInput::PlanApproval { plan: None }, "plan_approval"),
        (
            PendingInput::Other {
                message: String::new(),
            },
            "other",
        ),
    ];
    for (input, kind) in kinds {
        let json = serde_json::to_value(&input).expect("encode");
        assert_eq!(json["kind"].as_str(), Some(kind), "{json}");
    }
}

#[test]
fn unknown_pending_kind_decodes_as_unknown() {
    let unknown: PendingInput = serde_json::from_str(r#"{"kind":"future_thing","x":1}"#)
        .expect("an unknown kind decodes to Unknown");
    assert_eq!(unknown, PendingInput::Unknown);

    // A kind from a newer daemon must not fail the containing snapshot.
    let json = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(
        r#""agent":"claude""#,
        r#""agent":"claude","pending_input":{"kind":"future_thing","x":1}"#,
    );
    let snapshot: SessionSnapshot = serde_json::from_str(&json).expect("decodes");
    assert_eq!(snapshot.pending_input, Some(PendingInput::Unknown));
}

#[test]
fn snapshot_without_pending_input_decodes() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert_eq!(
        snapshot.pending_input, None,
        "a snapshot from before the field reads as None"
    );
}

#[test]
fn snapshot_without_background_decodes() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert!(
        !snapshot.background,
        "a snapshot from before the field reads as no background work"
    );
    let json = serde_json::to_value(SessionSnapshot {
        background: true,
        ..snapshot
    })
    .expect("encode");
    assert_eq!(json.get("background"), Some(&serde_json::json!(true)));
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert!(back.background, "the flag round-trips");
}

#[test]
fn a_session_snapshot_without_turn_unconfirmed_reads_false() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert!(
        !snapshot.turn_unconfirmed,
        "a snapshot from before the field reads as a confirmed turn"
    );
    let json = serde_json::to_value(SessionSnapshot {
        turn_unconfirmed: true,
        ..snapshot
    })
    .expect("encode");
    assert_eq!(json.get("turn_unconfirmed"), Some(&serde_json::json!(true)));
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert!(back.turn_unconfirmed, "the flag round-trips");
}

/// A subagent snapshot with its id, depth and state set and nothing else.
fn listed_subagent(agent_id: &str, depth: u8) -> SubagentSnapshot {
    SubagentSnapshot {
        agent_id: agent_id.to_owned(),
        parent_agent_id: None,
        depth,
        agent_type: None,
        description: None,
        model: None,
        effort: None,
        state: AgentState::Running,
        end_status: None,
        started_at: None,
        finished_at: None,
    }
}

#[test]
fn a_full_subagent_snapshot_round_trips() {
    let subagent = SubagentSnapshot {
        agent_id: "a1b2".to_owned(),
        parent_agent_id: Some("a0".to_owned()),
        depth: 2,
        agent_type: Some("Explore".to_owned()),
        description: Some("Map the gate".to_owned()),
        model: Some("opus".to_owned()),
        effort: Some("high".to_owned()),
        state: AgentState::Running,
        end_status: Some("completed".to_owned()),
        started_at: Some(Utc::now()),
        finished_at: Some(Utc::now()),
    };
    let json = serde_json::to_value(&subagent).expect("encode");
    for field in [
        "agent_id",
        "parent_agent_id",
        "depth",
        "agent_type",
        "description",
        "model",
        "effort",
        "state",
        "end_status",
        "started_at",
        "finished_at",
    ] {
        assert!(json.get(field).is_some(), "{field} is on the wire: {json}");
    }
    assert_eq!(json.get("state"), Some(&serde_json::json!("running")));
    let back: SubagentSnapshot = serde_json::from_value(json).expect("decode");
    assert_eq!(back, subagent, "every field round-trips");
}

#[test]
fn a_session_snapshot_without_subagents_decodes_with_an_empty_list() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert!(
        snapshot.subagents.is_empty(),
        "a snapshot from before the field lists no subagents"
    );
}

#[test]
fn an_empty_subagent_list_is_left_out_of_a_session_snapshot() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    let json = serde_json::to_value(SessionSnapshot {
        subagents: Vec::new(),
        ..snapshot
    })
    .expect("encode");
    assert!(json.get("subagents").is_none(), "{json}");

    let listed = vec![listed_subagent("a1", 1), listed_subagent("a2", 2)];
    let json = serde_json::to_value(SessionSnapshot {
        subagents: listed.clone(),
        ..labelled(SessionStatus::Working)
    })
    .expect("encode");
    assert_eq!(
        json.get("subagents")
            .and_then(|list| list.as_array().map(Vec::len)),
        Some(2),
        "{json}"
    );
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert_eq!(back.subagents, listed, "tree order round-trips");
}

#[test]
fn an_empty_resumed_from_stays_off_the_wire_and_a_list_round_trips() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert!(
        snapshot.resumed_from.is_empty(),
        "a snapshot without the field reads as no predecessor"
    );
    let json = serde_json::to_value(&snapshot).expect("encode");
    assert!(json.get("resumed_from").is_none(), "{json}");

    let lineage = vec!["older".to_owned(), "newer".to_owned()];
    let json = serde_json::to_value(SessionSnapshot {
        resumed_from: lineage.clone(),
        ..snapshot
    })
    .expect("encode");
    assert_eq!(
        json.get("resumed_from"),
        Some(&serde_json::json!(["older", "newer"]))
    );
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert_eq!(back.resumed_from, lineage, "oldest first");
}

#[test]
fn snapshot_without_role_reads_as_normal() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    assert_eq!(
        snapshot.role,
        SessionRole::Normal,
        "a snapshot from before the field is an ordinary session"
    );
}

#[test]
fn an_account_login_role_round_trips() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("an older snapshot decodes");
    let json = serde_json::to_value(SessionSnapshot {
        role: SessionRole::AccountLogin,
        ..snapshot
    })
    .expect("encode");
    assert_eq!(json.get("role"), Some(&serde_json::json!("account_login")));
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert_eq!(back.role, SessionRole::AccountLogin, "the role round-trips");
}

#[test]
fn an_unknown_role_still_decodes_the_snapshot() {
    let json = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(
        r#""agent":"claude""#,
        r#""agent":"claude","role":"some_future_role""#,
    );
    let snapshot: SessionSnapshot = serde_json::from_str(&json).expect("decodes");
    assert_eq!(
        snapshot.role,
        SessionRole::Unknown,
        "a role from a newer daemon does not fail the snapshot"
    );
}

#[test]
fn secret_env_keys_defaults_empty_and_is_not_serialized_when_empty() {
    // A client that predates the field sends no `secret_env_keys`.
    let req: SpawnRequest = serde_json::from_str(
        r#"{"label":null,"target":{"kind":"single","repo_id":"r1","branch_name":"main","base_branch":null,"use_worktree":false},"mode":"interactive","initial_prompt":null,"dangerously_skip_permissions":false,"agent":{"agent":"claude","options":{}}}"#,
    )
    .expect("a request without secret_env_keys decodes");
    assert!(req.secret_env_keys.is_empty(), "{req:?}");

    let json = serde_json::to_value(&req).expect("encode");
    assert!(
        json.get("secret_env_keys").is_none(),
        "an empty list stays off the wire: {json}"
    );

    // A non-empty one round-trips.
    let req = SpawnRequest {
        secret_env_keys: vec!["GH_PAT".to_owned()],
        ..req
    };
    let json = serde_json::to_string(&req).expect("encode");
    assert!(json.contains(r#""secret_env_keys":["GH_PAT"]"#), "{json}");
}

#[test]
fn extra_args_defaults_empty_and_is_not_serialized_when_empty() {
    // A client that predates the field sends no `extra_args`.
    let req: SpawnRequest = serde_json::from_str(
        r#"{"label":null,"target":{"kind":"single","repo_id":"r1","branch_name":"main","base_branch":null,"use_worktree":false},"mode":"interactive","initial_prompt":null,"dangerously_skip_permissions":false,"agent":{"agent":"claude","options":{}}}"#,
    )
    .expect("a request without extra_args decodes");
    assert!(req.extra_args.is_empty(), "{req:?}");

    let json = serde_json::to_value(&req).expect("encode");
    assert!(
        json.get("extra_args").is_none(),
        "an empty list stays off the wire: {json}"
    );

    // A non-empty one round-trips.
    let req = SpawnRequest {
        extra_args: vec!["--debug".to_owned(), "a b".to_owned()],
        ..req
    };
    let json = serde_json::to_string(&req).expect("encode");
    assert!(json.contains(r#""extra_args":["--debug","a b"]"#), "{json}");

    // A config saved without the field reads as no arguments, and an
    // empty list stays out of what it writes.
    let config: SpawnConfig = serde_json::from_str(
        r#"{"target":{"kind":"single","repo_id":"r1","branch_name":"main","base_branch":null,"use_worktree":false},"mode":"interactive","dangerously_skip_permissions":false,"agent":null,"extra_env":[]}"#,
    )
    .expect("a config without extra_args decodes");
    assert!(config.extra_args.is_empty(), "{config:?}");
    let json = serde_json::to_value(&config).expect("encode");
    assert!(json.get("extra_args").is_none(), "{json}");
}
