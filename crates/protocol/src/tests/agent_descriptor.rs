//! Tests of agent selections, descriptors and settings.

use super::super::*;
use super::support::{
    IMPORTED_ENTRY_PREFIX, SNAPSHOT_WITHOUT_STATUS_SINCE, assert_round_trip, claude_id,
    deepseek_selection, option_values, text,
};

#[test]
fn agent_selection_round_trips() {
    let selection = deepseek_selection();
    let json = serde_json::to_value(&selection).expect("encode");
    assert_eq!(
        json,
        serde_json::json!({
            "agent": "claude",
            "options": {"model": null, "provider": "deepseek", "sandbox": true},
        })
    );
    let back: AgentSelection = serde_json::from_value(json).expect("decode");
    assert_eq!(back, selection);
}

#[test]
fn spawn_request_without_an_agent_is_a_plain_shell() {
    let req: SpawnRequest = serde_json::from_str(
        r#"{"label":null,"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"plain_shell",
                "initial_prompt":null,"dangerously_skip_permissions":false}"#,
    )
    .expect("a request naming no agent decodes");
    assert_eq!(req.agent, None);
    let json = serde_json::to_value(&req).expect("encode");
    assert_eq!(json["agent"], serde_json::Value::Null, "{json}");
    let config = SpawnConfig::from_request(&req);
    assert_eq!(config.agent, None);
    assert_eq!(config.to_clone_request().agent, None);

    let agent_req = SpawnRequest {
        agent: Some(deepseek_selection()),
        ..req
    };
    let json = serde_json::to_string(&agent_req).expect("encode");
    let back: SpawnRequest = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, agent_req);
}

fn sample_descriptor() -> AgentDescriptor {
    AgentDescriptor {
        id: claude_id(),
        label: "Claude".to_owned(),
        tag: "claude".to_owned(),
        accent: AccentToken::Claude,
        shift_enter: ShiftEnter::BackslashCr,
        image_paste: ImagePaste::CtrlV,
        caps: AgentCaps {
            headless: true,
            resume: true,
            extra_folders: true,
            shell_resume: true,
            user_hooks: false,
        },
        bypass: None,
        texts: AgentTexts {
            shell_resume_label: "Shell running claude --resume".to_owned(),
            no_conversation: "no conversation found".to_owned(),
        },
        fields: vec![OptionField {
            id: "provider".to_owned(),
            label: "Provider".to_owned(),
            help: None,
            kind: FieldKind::Choice {
                choices: vec![
                    Choice {
                        value: "anthropic".to_owned(),
                        label: "Anthropic".to_owned(),
                    },
                    Choice {
                        value: "deepseek".to_owned(),
                        label: "DeepSeek".to_owned(),
                    },
                ],
                style: ChoiceStyle::Segmented,
            },
            default: text("anthropic"),
            settings: true,
            spawn: SpawnPlacement::Main,
            locked_when_trusted: false,
            when: vec![FieldRule {
                if_field: "sandbox".to_owned(),
                equals: OptionValue::Bool(true),
                then: FieldOverride {
                    hidden: Some(true),
                    placeholder: None,
                    suggestions: None,
                },
            }],
        }],
        chips: vec![ChipRule {
            field: "provider".to_owned(),
            hide_when: text("anthropic"),
            tip: "Runs on DeepSeek".to_owned(),
        }],
        title: TitleRules {
            glyphs: vec![
                CharRange {
                    first: '\u{25D0}',
                    last: '\u{25D3}',
                },
                CharRange {
                    first: '\u{2733}',
                    last: '\u{2733}',
                },
            ],
            placeholder: Some("Claude Code".to_owned()),
        },
        icon: None,
    }
}

/// The sample descriptor with a permission-mode choice field and a bypass choice naming it.
fn bypass_descriptor() -> AgentDescriptor {
    AgentDescriptor {
        fields: vec![OptionField {
            id: "permission_mode".to_owned(),
            label: "Permission mode".to_owned(),
            help: None,
            kind: FieldKind::Choice {
                choices: ["default", "plan", "bypass_permissions"]
                    .map(|value| Choice {
                        value: value.to_owned(),
                        label: value.to_owned(),
                    })
                    .to_vec(),
                style: ChoiceStyle::Dropdown,
            },
            default: OptionValue::Null,
            settings: true,
            spawn: SpawnPlacement::Main,
            locked_when_trusted: false,
            when: Vec::new(),
        }],
        bypass: Some(BypassChoice {
            field: "permission_mode".to_owned(),
            value: "bypass_permissions".to_owned(),
        }),
        ..sample_descriptor()
    }
}

#[test]
fn clear_bypass_removes_only_the_bypass_choice() {
    let descriptor = bypass_descriptor();
    let mut bypass = option_values(&[
        ("permission_mode", text("bypass_permissions")),
        ("model", text("opus")),
    ]);
    assert!(descriptor.clear_bypass(&mut bypass));
    assert_eq!(bypass, option_values(&[("model", text("opus"))]));

    let mut plan = option_values(&[("permission_mode", text("plan"))]);
    assert!(!descriptor.clear_bypass(&mut plan));
    assert_eq!(plan, option_values(&[("permission_mode", text("plan"))]));

    let without = AgentDescriptor {
        bypass: None,
        ..bypass_descriptor()
    };
    let mut held = option_values(&[("permission_mode", text("bypass_permissions"))]);
    assert!(!without.clear_bypass(&mut held));
    assert_eq!(
        held,
        option_values(&[("permission_mode", text("bypass_permissions"))])
    );
}

#[test]
fn fold_trusted_follows_the_saved_flag() {
    let descriptor = bypass_descriptor();
    let bypass = option_values(&[("permission_mode", text("bypass_permissions"))]);
    let plan = option_values(&[("permission_mode", text("plan"))]);
    let selection = |options: &OptionValues| AgentSelection {
        agent: claude_id(),
        options: options.clone(),
    };

    for (start, returns) in [
        (OptionValues::new(), true),
        (plan.clone(), true),
        (bypass.clone(), false),
    ] {
        let mut flag = true;
        let mut sel = selection(&start);
        let changed = fold_trusted(
            &mut flag,
            SessionMode::Interactive,
            Some(&mut sel),
            Some(&descriptor),
        );
        assert_eq!(changed, returns, "{start:?}");
        assert!(flag, "{start:?}");
        assert_eq!(sel.options, bypass, "{start:?}");
    }

    let mut flag = false;
    let mut sel = selection(&plan);
    assert!(!fold_trusted(
        &mut flag,
        SessionMode::Interactive,
        Some(&mut sel),
        Some(&descriptor)
    ));
    assert!(!flag);
    assert_eq!(sel.options, plan);

    let mut flag = false;
    let mut sel = selection(&bypass);
    assert!(fold_trusted(
        &mut flag,
        SessionMode::Headless,
        Some(&mut sel),
        Some(&descriptor)
    ));
    assert!(flag);
    assert_eq!(sel.options, bypass);

    let mut flag = true;
    let mut sel = selection(&plan);
    assert!(fold_trusted(
        &mut flag,
        SessionMode::PlainShell,
        Some(&mut sel),
        Some(&descriptor)
    ));
    assert!(!flag);
    assert_eq!(sel.options, plan);

    let no_bypass = AgentDescriptor {
        bypass: None,
        ..bypass_descriptor()
    };
    for described in [None, Some(&no_bypass)] {
        let mut flag = true;
        let mut sel = selection(&OptionValues::new());
        assert!(fold_trusted(
            &mut flag,
            SessionMode::Interactive,
            Some(&mut sel),
            described
        ));
        assert!(!flag);
    }
}

#[test]
fn a_spawn_request_without_the_trusted_flag_decodes_as_false() {
    let req: SpawnRequest = serde_json::from_str(
        r#"{"label":null,"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"plain_shell",
                "initial_prompt":null}"#,
    )
    .expect("a request without the flag decodes");
    assert!(!req.dangerously_skip_permissions);
    let config: SpawnConfig = serde_json::from_str(
        r#"{"target":{"kind":"standalone","cwd":"D:\\x"},"mode":"interactive","agent":null}"#,
    )
    .expect("a config without the flag decodes");
    assert!(!config.dangerously_skip_permissions);
}

#[test]
fn descriptor_bypass_round_trips_and_is_absent_when_none() {
    let json = serde_json::to_value(sample_descriptor()).expect("encode");
    assert!(json.get("bypass").is_none(), "{json}");
    let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
    assert_eq!(back.bypass, None);

    let descriptor = bypass_descriptor();
    let json = serde_json::to_value(&descriptor).expect("encode");
    assert_eq!(
        json["bypass"],
        serde_json::json!({"field": "permission_mode", "value": "bypass_permissions"})
    );
    let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
    assert_eq!(back, descriptor);
}

#[test]
fn descriptor_without_an_icon_decodes_to_none() {
    let mut json = serde_json::to_value(sample_descriptor()).expect("encode");
    json.as_object_mut().expect("an object").remove("icon");
    let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
    assert_eq!(back.icon, None);
}

#[test]
fn descriptor_with_an_icon_round_trips() {
    let descriptor = AgentDescriptor {
        icon: Some("<svg viewBox=\"0 0 16 16\"></svg>".to_owned()),
        ..sample_descriptor()
    };
    let json = serde_json::to_string(&descriptor).expect("encode");
    let back: AgentDescriptor = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, descriptor);
}

#[test]
fn descriptor_image_paste_defaults_round_trips_and_absorbs_unknowns() {
    let mut json = serde_json::to_value(sample_descriptor()).expect("encode");
    json.as_object_mut()
        .expect("an object")
        .remove("image_paste");
    let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
    assert_eq!(back.image_paste, ImagePaste::CtrlV);

    let descriptor = AgentDescriptor {
        image_paste: ImagePaste::AltV,
        ..sample_descriptor()
    };
    let json = serde_json::to_string(&descriptor).expect("encode");
    assert!(json.contains(r#""image_paste":"alt_v""#), "{json}");
    let back: AgentDescriptor = serde_json::from_str(&json).expect("decode");
    assert_eq!(back, descriptor);

    let unknown: ImagePaste = serde_json::from_str(r#""ctrl_shift_v""#).expect("decode");
    assert_eq!(unknown, ImagePaste::Unknown);
}

#[test]
fn descriptor_without_title_rules_decodes_to_defaults() {
    let mut json = serde_json::to_value(sample_descriptor()).expect("encode");
    json.as_object_mut().expect("an object").remove("title");
    let back: AgentDescriptor = serde_json::from_value(json).expect("decode");
    assert_eq!(back.title, TitleRules::default());
    let partial: TitleRules = serde_json::from_str("{}").expect("decode empty rules");
    assert_eq!(partial, TitleRules::default());
}

#[test]
fn agents_message_round_trips_a_descriptor() {
    let msg = DaemonMessage::Agents {
        agents: vec![sample_descriptor()],
    };
    let json = serde_json::to_value(&msg).expect("encode");
    assert_eq!(json["type"], "agents");
    assert_eq!(json["agents"][0]["id"], "claude");
    assert_eq!(json["agents"][0]["fields"][0]["kind"]["kind"], "choice");
    assert_eq!(
        json["agents"][0]["title"]["glyphs"][0],
        serde_json::json!({ "first": "\u{25D0}", "last": "\u{25D3}" })
    );
    assert_eq!(json["agents"][0]["title"]["placeholder"], "Claude Code");
    let text = serde_json::to_string(&json).expect("encode text");
    let InboundDaemonMessage::Known(back) =
        InboundDaemonMessage::from_json_str(&text).expect("parse")
    else {
        panic!("agents parsed as unknown");
    };
    let DaemonMessage::Agents { agents } = *back else {
        panic!("decoded as another message: {back:?}");
    };
    assert_eq!(agents, vec![sample_descriptor()]);
}

#[test]
fn agent_settings_message_round_trips_a_btreemap_keyed_by_agent_id() {
    let settings = std::collections::BTreeMap::from([
        (
            claude_id(),
            option_values(&[("provider", text("deepseek"))]),
        ),
        (AgentId("aider".to_owned()), OptionValues::new()),
    ]);
    let json = serde_json::to_value(DaemonMessage::AgentSettings {
        settings: settings.clone(),
    })
    .expect("encode");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "agent_settings",
            "settings": {"aider": {}, "claude": {"provider": "deepseek"}},
        })
    );
    let back: DaemonMessage = serde_json::from_value(json).expect("decode");
    let DaemonMessage::AgentSettings { settings: back } = back else {
        panic!("decoded as another message: {back:?}");
    };
    assert_eq!(back, settings);
}

#[test]
fn set_agent_settings_round_trips() {
    let msg: ClientMessage = assert_round_trip(
        r#"{"type":"set_agent_settings","agent":"claude","options":{"permission_mode":"plan","model":null}}"#,
    );
    let ClientMessage::SetAgentSettings {
        agent,
        options,
        request_id,
    } = msg
    else {
        panic!("decoded as another message: {msg:?}");
    };
    assert_eq!(
        request_id, None,
        "a message without a request id decodes to None"
    );
    assert_eq!(agent, claude_id());
    assert_eq!(
        options,
        option_values(&[
            ("permission_mode", text("plan")),
            ("model", OptionValue::Null)
        ])
    );

    let msg: ClientMessage = assert_round_trip(
        r#"{"type":"set_agent_settings","agent":"claude","options":{},"request_id":"r2"}"#,
    );
    assert!(
        matches!(
            &msg,
            ClientMessage::SetAgentSettings { request_id: Some(id), .. } if id == "r2"
        ),
        "the request id round-trips: {msg:?}"
    );
}

#[test]
fn session_snapshot_carries_agent_chips_and_conversation_id() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("decode");
    let chips = vec![
        SessionChip {
            text: "DeepSeek".to_owned(),
            tip: Some("Runs on DeepSeek".to_owned()),
        },
        SessionChip {
            text: "plan".to_owned(),
            tip: None,
        },
    ];
    let json = serde_json::to_value(SessionSnapshot {
        agent_chips: chips.clone(),
        conversation_id: Some("c-1".to_owned()),
        ..snapshot
    })
    .expect("encode");
    assert_eq!(
        json["agent_chips"],
        serde_json::json!([
            {"text": "DeepSeek", "tip": "Runs on DeepSeek"},
            {"text": "plan", "tip": null},
        ])
    );
    assert_eq!(json["conversation_id"], "c-1");
    assert!(json.get("claude_session_id").is_none(), "{json}");
    assert!(json.get("claude_provider").is_none(), "{json}");
    let back: SessionSnapshot = serde_json::from_value(json).expect("decode");
    assert_eq!(back.agent_chips, chips);
    assert_eq!(back.conversation_id.as_deref(), Some("c-1"));
    assert_eq!(back.agent, Some(claude_id()));
}

#[test]
fn session_snapshot_defaults_agent_chips_to_empty() {
    let snapshot: SessionSnapshot =
        serde_json::from_str(SNAPSHOT_WITHOUT_STATUS_SINCE).expect("decode");
    assert!(snapshot.agent_chips.is_empty(), "{snapshot:?}");
    assert_eq!(snapshot.conversation_id, None);

    let shell = SNAPSHOT_WITHOUT_STATUS_SINCE.replace(r#""agent":"claude""#, r#""agent":null"#);
    let shell: SessionSnapshot = serde_json::from_str(&shell).expect("decode a shell");
    assert_eq!(shell.agent, None);
}

#[test]
fn recover_as_matches_the_new_wire_contract() {
    let cases = [
        (RecoverAs::Agent, serde_json::json!({"type": "agent"})),
        (
            RecoverAs::RegisterRepoThenAgent {
                path: r"D:\foo".to_owned(),
            },
            serde_json::json!({"type": "register_repo_then_agent", "path": r"D:\foo"}),
        ),
        (
            RecoverAs::ShellResume,
            serde_json::json!({"type": "shell_resume"}),
        ),
        (RecoverAs::Shell, serde_json::json!({"type": "shell"})),
    ];
    for (how, json) in cases {
        assert_eq!(serde_json::to_value(&how).expect("encode"), json);
        let back: RecoverAs = serde_json::from_value(json).expect("decode");
        assert_eq!(back, how);
    }
    for old in [
        r#"{"type":"claude"}"#,
        r#"{"type":"register_repo_then_claude","path":"D:\\foo"}"#,
    ] {
        let how: RecoverAs = serde_json::from_str(old).expect("decode");
        assert_eq!(how, RecoverAs::Unknown, "{old}");
    }
}

#[test]
fn descriptor_unknown_kinds_decode() {
    let kind: FieldKind =
        serde_json::from_str(r#"{"kind":"slider","min":0}"#).expect("decode a field kind");
    assert_eq!(kind, FieldKind::Unknown);
    let style: ChoiceStyle = serde_json::from_str(r#""radio""#).expect("decode a style");
    assert_eq!(style, ChoiceStyle::Unknown);
    let placement: SpawnPlacement =
        serde_json::from_str(r#""sidebar""#).expect("decode a placement");
    assert_eq!(placement, SpawnPlacement::Unknown);
    let accent: AccentToken = serde_json::from_str(r#""neon""#).expect("decode an accent");
    assert_eq!(accent, AccentToken::Unknown);
    let shift_enter: ShiftEnter =
        serde_json::from_str(r#""ctrl_j""#).expect("decode a shift-enter");
    assert_eq!(shift_enter, ShiftEnter::Unknown);
}

#[test]
fn option_value_untagged_round_trips() {
    for (json, value) in [
        ("true", OptionValue::Bool(true)),
        ("false", OptionValue::Bool(false)),
        (r#""plan""#, text("plan")),
        (r#""""#, text("")),
        ("null", OptionValue::Null),
    ] {
        let decoded: OptionValue = serde_json::from_str(json).expect("decode");
        assert_eq!(decoded, value, "{json}");
        assert_eq!(serde_json::to_string(&value).expect("encode"), json);
    }
    let values: OptionValues =
        assert_round_trip(r#"{"model":null,"provider":"deepseek","sandbox":false}"#);
    assert_eq!(values.get("sandbox"), Some(&OptionValue::Bool(false)));
}

#[test]
fn history_entry_round_trips_import_options_and_ignores_trusted() {
    let json = format!(
        r#"{IMPORTED_ENTRY_PREFIX},"end_time_known":true,"import_rev":3,
                "options":{{"model":"deepseek-flash","provider":"deepseek"}}}}"#
    );
    let entry: HistoryEntry = assert_round_trip(&json);
    assert_eq!(
        entry.options,
        Some(option_values(&[
            ("model", text("deepseek-flash")),
            ("provider", text("deepseek")),
        ]))
    );
    assert_eq!(entry.agent, None);

    let trusted = format!(r#"{IMPORTED_ENTRY_PREFIX},"trusted":true}}"#);
    let decoded: HistoryEntry =
        serde_json::from_str(&trusted).expect("an older entry's flag still decodes");
    let encoded = serde_json::to_value(&decoded).expect("encode");
    assert!(encoded.get("trusted").is_none(), "{encoded}");

    let bare: HistoryEntry =
        serde_json::from_str(&format!("{IMPORTED_ENTRY_PREFIX}}}")).expect("decode");
    assert_eq!(bare.options, None);
    let encoded = serde_json::to_value(&bare).expect("encode");
    assert!(encoded.get("options").is_none(), "{encoded}");
    assert!(encoded.get("trusted").is_none(), "{encoded}");
}
