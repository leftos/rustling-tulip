//! Tests of variants from a newer peer, agent commands, shells, hooks, logging and branch
//! suggestions.

use super::super::*;
use super::support::{assert_round_trip, claude_id, deepseek_selection};

#[test]
fn rearrange_layout_unknown_variant_decodes() {
    // A v(N+1) daemon sends a kind this client doesn't know. Older
    // clients route it to Unknown instead of failing the whole
    // containing message.
    let future = r#"{"kind":"future_only_layout"}"#;
    let parsed: RearrangeLayout = serde_json::from_str(future).expect("decode");
    assert!(matches!(parsed, RearrangeLayout::Unknown));
}

#[test]
fn legacy_grid_layout_decodes_without_an_aspect() {
    // A `Grid` written before the aspect field still decodes; with no
    // aspect the daemon picks `ceil(sqrt(N))`.
    let legacy = r#"{"kind":"grid","cols":2}"#;
    let parsed: RearrangeLayout = serde_json::from_str(legacy).expect("decode");
    assert_eq!(
        parsed,
        RearrangeLayout::Grid {
            cols: 2,
            aspect: None
        }
    );
}

#[test]
fn grid_layout_round_trips_its_aspect() {
    let auto = RearrangeLayout::Grid {
        cols: 0,
        aspect: Some(1.6),
    };
    let json = serde_json::to_string(&auto).expect("serialize");
    let decoded: RearrangeLayout = serde_json::from_str(&json).expect("decode");
    assert_eq!(decoded, auto, "{json}");

    // A daemon or client one version ahead may add fields beside it.
    let extra = r#"{"kind":"grid","cols":0,"aspect":1.6,"future_field":3}"#;
    let decoded: RearrangeLayout = serde_json::from_str(extra).expect("decode");
    assert_eq!(decoded, auto, "an unknown field does not fail the layout");
}

#[test]
fn tab_layout_unknown_variant_decodes() {
    let future = r#""future_only_layout""#;
    let parsed: TabLayout = serde_json::from_str(future).expect("decode");
    assert!(matches!(parsed, TabLayout::Unknown));
}

#[test]
fn injector_step_unknown_variant_decodes() {
    let future = r#"{"kind":"future_step"}"#;
    let parsed: InjectorStep = serde_json::from_str(future).expect("decode");
    assert!(matches!(parsed, InjectorStep::Unknown));
}

#[test]
fn preset_variable_kind_unknown_variant_decodes() {
    let future = r#"{"kind":"future_var"}"#;
    let parsed: PresetVariableKind = serde_json::from_str(future).expect("decode");
    assert!(matches!(parsed, PresetVariableKind::Unknown));
}

#[test]
fn known_rearrange_variant_still_decodes() {
    // Regression: make sure adding Unknown didn't break the existing
    // happy path.
    let json = r#"{"kind":"grid","cols":3}"#;
    let parsed: RearrangeLayout = serde_json::from_str(json).expect("decode");
    assert!(matches!(
        parsed,
        RearrangeLayout::Grid {
            cols: 3,
            aspect: None
        }
    ));
}

#[test]
fn cleanup_action_without_branch_defaults_to_auto() {
    // Every shipped client predates the field; their discards must keep
    // meaning "reap the branch if it looks merged".
    let json = r#"{"repo_id":"r1","remove_worktree":true}"#;
    let action: CleanupAction = serde_json::from_str(json).expect("parse");
    assert_eq!(
        action,
        CleanupAction {
            repo_id: "r1".to_string(),
            remove_worktree: true,
            branch: BranchCleanup::Auto,
        }
    );
}

#[test]
fn cleanup_action_unknown_branch_mode_decodes_to_unknown() {
    let json = r#"{"repo_id":"r1","remove_worktree":true,"branch":"nope"}"#;
    let action: CleanupAction = serde_json::from_str(json).expect("parse");
    assert_eq!(action.branch, BranchCleanup::Unknown);
}

#[test]
fn branch_fate_round_trips_and_absorbs_unknown_kinds() {
    let cases = vec![
        BranchFate::WillDelete {
            into: "origin/main".to_string(),
            via: MergeEvidence::PatchEquivalent,
        },
        BranchFate::KeptByDefault {
            unique_commits: Some(3),
            checked_against: vec!["origin/main".to_string(), "main".to_string()],
        },
        BranchFate::KeptByDefault {
            unique_commits: None,
            checked_against: Vec::new(),
        },
        BranchFate::Untouched {
            reason: UntouchedReason::CheckedOutElsewhere,
        },
    ];
    for original in cases {
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: BranchFate = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(original, decoded);
    }

    // A kind from a newer daemon must not break the containing message.
    let decoded: BranchFate =
        serde_json::from_str(r#"{"kind":"something_new"}"#).expect("parse unknown kind");
    assert_eq!(decoded, BranchFate::Unknown);
    let reason: UntouchedReason =
        serde_json::from_str(r#""moon_phase""#).expect("parse unknown reason");
    assert_eq!(reason, UntouchedReason::Unknown);
    let evidence: MergeEvidence =
        serde_json::from_str(r#""vibes""#).expect("parse unknown evidence");
    assert_eq!(evidence, MergeEvidence::Unknown);
}

#[test]
fn agent_command_messages_round_trip() {
    let set = ClientMessage::SetAgentCommand {
        agent: claude_id(),
        program: "claude-wrapper".to_owned(),
        args: "--debug \"a b\"".to_owned(),
        request_id: None,
    };
    let json = serde_json::to_value(&set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "set_agent_command",
            "agent": "claude",
            "program": "claude-wrapper",
            "args": "--debug \"a b\"",
        })
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::SetAgentCommand { agent, program, args, request_id: None }
                if agent == &claude_id()
                    && program == "claude-wrapper"
                    && args == "--debug \"a b\""
        ),
        "a message without a request id decodes to None: {back:?}"
    );

    let back: ClientMessage = assert_round_trip(
        r#"{"type":"set_agent_command","agent":"claude","program":"","args":"","request_id":"r1"}"#,
    );
    assert!(
        matches!(
            &back,
            ClientMessage::SetAgentCommand { request_id: Some(id), .. } if id == "r1"
        ),
        "the request id round-trips: {back:?}"
    );

    let commands = DaemonMessage::AgentCommands {
        commands: vec![
            AgentCommandEntry {
                agent: claude_id(),
                program: "cl".to_owned(),
                args: "--debug".to_owned(),
                program_env: Some("RUSTLING_TULIP_CLAUDE".to_owned()),
            },
            AgentCommandEntry {
                agent: claude_id(),
                program: String::new(),
                args: String::new(),
                program_env: None,
            },
        ],
    };
    let json = serde_json::to_value(&commands).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "agent_commands",
            "commands": [
                {"agent": "claude", "program": "cl", "args": "--debug", "program_env": "RUSTLING_TULIP_CLAUDE"},
                {"agent": "claude", "program": "", "args": ""},
            ],
        })
    );
    let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
    let DaemonMessage::AgentCommands { commands: back } = back else {
        panic!("expected AgentCommands, got {back:?}");
    };
    assert_eq!(back.len(), 2);
    assert_eq!(
        back[0].program_env.as_deref(),
        Some("RUSTLING_TULIP_CLAUDE")
    );
    assert_eq!(back[1].program_env, None);
    assert_eq!(FEATURE_AGENT_COMMANDS, "agent_commands");
}

#[test]
fn default_shell_messages_round_trip() {
    let set = ClientMessage::SetDefaultShell {
        id: "pwsh".to_owned(),
        command: None,
        request_id: None,
    };
    let json = serde_json::to_value(&set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({"type": "set_default_shell", "id": "pwsh"}),
        "command and request_id are omitted when None"
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::SetDefaultShell { id, command: None, request_id: None } if id == "pwsh"
        ),
        "a message without a command or request id decodes to None: {back:?}"
    );

    let set = ClientMessage::SetDefaultShell {
        id: "custom".to_owned(),
        command: Some("bash -l".to_owned()),
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_value(&set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "set_default_shell",
            "id": "custom",
            "command": "bash -l",
            "request_id": "r1",
        })
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::SetDefaultShell { id, command: Some(command), request_id: Some(r) }
                if id == "custom" && command == "bash -l" && r == "r1"
        ),
        "the command and request id round-trip: {back:?}"
    );

    let list = serde_json::to_value(&ClientMessage::ListShellChoices).expect("serialize");
    assert_eq!(list, serde_json::json!({"type": "list_shell_choices"}));
    let back: ClientMessage = serde_json::from_value(list).expect("deserialize");
    assert!(matches!(back, ClientMessage::ListShellChoices), "{back:?}");

    for (echo, expected) in [
        (
            DaemonMessage::DefaultShell {
                id: "auto".to_owned(),
                command: None,
            },
            serde_json::json!({"type": "default_shell", "id": "auto"}),
        ),
        (
            DaemonMessage::DefaultShell {
                id: "custom".to_owned(),
                command: Some("nu --login".to_owned()),
            },
            serde_json::json!({"type": "default_shell", "id": "custom", "command": "nu --login"}),
        ),
    ] {
        let json = serde_json::to_value(&echo).expect("serialize");
        assert_eq!(json, expected);
        let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
        let (
            DaemonMessage::DefaultShell { id, command },
            DaemonMessage::DefaultShell {
                id: want_id,
                command: want_command,
            },
        ) = (&back, &echo)
        else {
            panic!("expected DefaultShell, got {back:?}");
        };
        assert_eq!((id, command), (want_id, want_command));
    }

    assert_shell_choices_round_trip();
    assert_eq!(FEATURE_DEFAULT_SHELL, "default_shell");
}

#[test]
fn set_subagent_listing_round_trips() {
    let set = ClientMessage::SetSubagentListing {
        listing: SubagentListing {
            finished_cap: 5,
            keep_minutes: None,
        },
        request_id: None,
    };
    let json = serde_json::to_value(&set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({"type": "set_subagent_listing", "listing": {"finished_cap": 5}}),
        "keep_minutes and request_id are omitted when None"
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::SetSubagentListing {
                listing: SubagentListing {
                    finished_cap: 5,
                    keep_minutes: None,
                },
                request_id: None,
            }
        ),
        "{back:?}"
    );

    let set = ClientMessage::SetSubagentListing {
        listing: SubagentListing {
            finished_cap: 12,
            keep_minutes: Some(30),
        },
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_value(&set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "set_subagent_listing",
            "listing": {"finished_cap": 12, "keep_minutes": 30},
            "request_id": "r1",
        })
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::SetSubagentListing {
                listing: SubagentListing {
                    finished_cap: 12,
                    keep_minutes: Some(30),
                },
                request_id: Some(r),
            } if r == "r1"
        ),
        "{back:?}"
    );

    let echo = DaemonMessage::SubagentListing {
        listing: SubagentListing {
            finished_cap: 2,
            keep_minutes: Some(90),
        },
    };
    let json = serde_json::to_value(&echo).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "subagent_listing",
            "listing": {"finished_cap": 2, "keep_minutes": 90},
        })
    );
    let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            back,
            DaemonMessage::SubagentListing {
                listing: SubagentListing {
                    finished_cap: 2,
                    keep_minutes: Some(90),
                },
            }
        ),
        "{back:?}"
    );
    assert_eq!(FEATURE_SUBAGENT_LISTING, "subagent_listing");
}

#[test]
fn subagent_listing_without_keep_minutes_decodes() {
    let listing: SubagentListing =
        serde_json::from_str(r#"{"finished_cap": 3}"#).expect("decode a listing");
    assert_eq!(listing.finished_cap, 3);
    assert_eq!(
        listing.keep_minutes, None,
        "no window keeps the typed-prompt rule"
    );
    assert_eq!(
        SubagentListing::default(),
        SubagentListing {
            finished_cap: 5,
            keep_minutes: None,
        },
        "a host with nothing stored keeps five and no window"
    );
}

#[test]
fn get_and_set_agent_user_hooks_round_trip() {
    let get = ClientMessage::GetAgentUserHooks {
        agent: AgentId("agent-a".to_owned()),
        request_id: None,
    };
    let json = serde_json::to_value(&get).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({"type": "get_agent_user_hooks", "agent": "agent-a"}),
        "request_id is omitted when None"
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::GetAgentUserHooks { agent, request_id: None } if agent.0 == "agent-a"
        ),
        "{back:?}"
    );

    let set = ClientMessage::SetAgentUserHooks {
        agent: AgentId("agent-a".to_owned()),
        enabled: true,
        request_id: Some("r7".to_owned()),
    };
    let json = serde_json::to_value(&set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "set_agent_user_hooks",
            "agent": "agent-a",
            "enabled": true,
            "request_id": "r7",
        })
    );
    let back: ClientMessage = serde_json::from_value(json).expect("deserialize");
    assert!(
        matches!(
            &back,
            ClientMessage::SetAgentUserHooks { agent, enabled: true, request_id: Some(r) }
                if agent.0 == "agent-a" && r == "r7"
        ),
        "{back:?}"
    );
    assert_eq!(FEATURE_AGENT_USER_HOOKS, "agent_user_hooks");
}

#[test]
fn agent_user_hooks_round_trips_and_an_unknown_state_reads_unknown() {
    for (state, wire) in [
        (UserHooksWire::Off, "off"),
        (UserHooksWire::On, "on"),
        (UserHooksWire::Partial, "partial"),
        (UserHooksWire::Stale, "stale"),
        (UserHooksWire::Unsupported, "unsupported"),
    ] {
        let reply = DaemonMessage::AgentUserHooks {
            agent: AgentId("agent-a".to_owned()),
            state,
            path: Some("/home/u/settings.json".to_owned()),
            error: Some("nope".to_owned()),
            request_id: Some("r1".to_owned()),
        };
        let json = serde_json::to_value(&reply).expect("serialize");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "agent_user_hooks",
                "agent": "agent-a",
                "state": wire,
                "path": "/home/u/settings.json",
                "error": "nope",
                "request_id": "r1",
            })
        );
        let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
        let DaemonMessage::AgentUserHooks {
            agent,
            state: back_state,
            path,
            error,
            request_id,
        } = back
        else {
            panic!("expected AgentUserHooks, got {back:?}");
        };
        assert_eq!(agent.0, "agent-a");
        assert_eq!(back_state, state);
        assert_eq!(path.as_deref(), Some("/home/u/settings.json"));
        assert_eq!(error.as_deref(), Some("nope"));
        assert_eq!(request_id.as_deref(), Some("r1"));
    }

    let later: DaemonMessage = serde_json::from_value(serde_json::json!({
        "type": "agent_user_hooks",
        "agent": "agent-a",
        "state": "some_later_state",
    }))
    .expect("an unknown state still decodes");
    assert!(
        matches!(
            later,
            DaemonMessage::AgentUserHooks {
                state: UserHooksWire::Unknown,
                ..
            }
        ),
        "{later:?}"
    );
}

#[test]
fn agent_user_hooks_without_new_fields_decodes() {
    let bare: DaemonMessage = serde_json::from_value(serde_json::json!({
        "type": "agent_user_hooks",
        "agent": "agent-a",
    }))
    .expect("a reply with only type and agent decodes");
    let DaemonMessage::AgentUserHooks {
        agent,
        state,
        path,
        error,
        request_id,
    } = bare
    else {
        panic!("expected AgentUserHooks, got {bare:?}");
    };
    assert_eq!(agent.0, "agent-a");
    assert_eq!(state, UserHooksWire::Unsupported);
    assert_eq!((path, error, request_id), (None, None, None));
    let json = serde_json::to_value(DaemonMessage::AgentUserHooks {
        agent: AgentId("agent-a".to_owned()),
        state: UserHooksWire::Off,
        path: None,
        error: None,
        request_id: None,
    })
    .expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({"type": "agent_user_hooks", "agent": "agent-a", "state": "off"}),
        "path, error and request_id are omitted when None"
    );
}

/// `ShellChoices` pins its JSON, omits a `None` path, decodes back, and
/// every `ShellChoice` field defaults.
fn assert_shell_choices_round_trip() {
    let choices = DaemonMessage::ShellChoices {
        choices: vec![
            ShellChoice {
                id: "auto".to_owned(),
                label: "Automatic".to_owned(),
                available: true,
                path: Some("pwsh.exe".to_owned()),
                hosts_agents: true,
            },
            ShellChoice {
                id: "custom".to_owned(),
                label: "Custom".to_owned(),
                available: true,
                path: None,
                hosts_agents: false,
            },
        ],
    };
    let json = serde_json::to_value(&choices).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!({
            "type": "shell_choices",
            "choices": [
                {"id": "auto", "label": "Automatic", "available": true, "path": "pwsh.exe", "hosts_agents": true},
                {"id": "custom", "label": "Custom", "available": true, "hosts_agents": false},
            ],
        })
    );
    let back: DaemonMessage = serde_json::from_value(json).expect("deserialize");
    let DaemonMessage::ShellChoices { choices: back } = back else {
        panic!("expected ShellChoices, got {back:?}");
    };
    let DaemonMessage::ShellChoices { choices: sent } = choices else {
        panic!("expected ShellChoices");
    };
    assert_eq!(back, sent);

    let sparse: ShellChoice = serde_json::from_str(r#"{"id":"nu"}"#).expect("deserialize");
    assert_eq!(
        sparse,
        ShellChoice {
            id: "nu".to_owned(),
            label: String::new(),
            available: false,
            path: None,
            hosts_agents: false,
        },
        "every field defaults"
    );
}

#[test]
fn detailed_logging_messages_round_trip() {
    let json = serde_json::to_string(&ClientMessage::SetDetailedLogging { enabled: true })
        .expect("serialize");
    assert!(
        json.contains(r#""type":"set_detailed_logging""#),
        "{json} carries the request's wire tag"
    );
    for enabled in [true, false] {
        let json = serde_json::to_string(&ClientMessage::SetDetailedLogging { enabled })
            .expect("serialize");
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(decoded, ClientMessage::SetDetailedLogging { enabled: back } if back == enabled),
            "{json} must decode to the switch position it carried"
        );

        let json =
            serde_json::to_string(&DaemonMessage::DetailedLogging { enabled }).expect("serialize");
        let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(decoded, DaemonMessage::DetailedLogging { enabled: back } if back == enabled),
            "{json} must decode to the switch position it carried"
        );
    }
    assert_eq!(FEATURE_DETAILED_LOGGING, "detailed_logging");
}

#[test]
fn keep_awake_mode_round_trips_and_absorbs_unknown_values() {
    for mode in [
        KeepAwakeMode::Off,
        KeepAwakeMode::WhenBusy,
        KeepAwakeMode::Always,
    ] {
        let json =
            serde_json::to_string(&ClientMessage::SetKeepAwakeMode { mode }).expect("serialize");
        let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
        assert!(
            matches!(decoded, ClientMessage::SetKeepAwakeMode { mode: back } if back == mode),
            "{json} must decode to the mode it carried"
        );
    }
    assert_eq!(
        serde_json::to_string(&KeepAwakeMode::WhenBusy).expect("serialize"),
        r#""when_busy""#
    );

    // A mode from a newer peer must not break the containing message.
    let status: DaemonMessage = serde_json::from_str(
        r#"{"type":"keep_awake_status","enabled":true,"mode":"sometimes","active":false}"#,
    )
    .expect("parse an unknown mode");
    assert!(matches!(
        status,
        DaemonMessage::KeepAwakeStatus {
            enabled: true,
            mode: KeepAwakeMode::Unknown,
            active: false,
        }
    ));
}

#[test]
fn suggest_target_round_trips_and_absorbs_unknown_kinds() {
    let cases = vec![
        SuggestTarget::Repo {
            repo_id: "r1".to_string(),
        },
        SuggestTarget::Workspace {
            workspace_id: "ws1".to_string(),
        },
    ];
    for original in cases {
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: SuggestTarget = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(original, decoded);
    }

    let decoded: SuggestTarget =
        serde_json::from_str(r#"{"kind":"something_new"}"#).expect("parse unknown kind");
    assert_eq!(decoded, SuggestTarget::Unknown);
}

#[test]
fn refuse_leftover_policy_decodes() {
    let policy: WorktreeReusePolicy =
        serde_json::from_str(r#""refuse_leftover""#).expect("parse policy");
    assert_eq!(policy, WorktreeReusePolicy::RefuseLeftover);
    assert_eq!(
        serde_json::to_string(&WorktreeReusePolicy::RefuseLeftover).expect("serialize"),
        r#""refuse_leftover""#
    );
    // The omitted field still means Reuse for every already-shipped client.
    assert_eq!(WorktreeReusePolicy::default(), WorktreeReusePolicy::Reuse);
}

#[test]
fn suggest_branch_name_message_round_trips() {
    let target = SuggestTarget::Workspace {
        workspace_id: "ws1".to_string(),
    };
    for request_id in [None, Some("launch-last-0".to_string())] {
        let msg = ClientMessage::SuggestBranchName {
            target: target.clone(),
            request_id: request_id.clone(),
        };
        let json = serde_json::to_string(&msg).expect("serialize");
        assert!(json.contains(r#""type":"suggest_branch_name""#));
        assert!(json.contains(r#""kind":"workspace""#));
        if request_id.is_some() {
            assert!(json.contains(r#""request_id":"launch-last-0""#));
        } else {
            assert!(
                !json.contains("request_id"),
                "an unset id stays off the wire"
            );
        }
        match serde_json::from_str::<ClientMessage>(&json).expect("deserialize") {
            ClientMessage::SuggestBranchName {
                target: decoded_target,
                request_id: decoded_id,
            } => {
                assert_eq!(decoded_target, target);
                assert_eq!(decoded_id, request_id);
            }
            other => panic!("unexpected variant: {other:?}"),
        }
    }

    // A frame from before the field existed decodes with no id.
    let old = r#"{"type":"suggest_branch_name","target":{"kind":"repo","repo_id":"r1"}}"#;
    match serde_json::from_str::<ClientMessage>(old).expect("deserialize an old frame") {
        ClientMessage::SuggestBranchName { request_id, .. } => assert_eq!(request_id, None),
        other => panic!("unexpected variant: {other:?}"),
    }
}

#[test]
fn branch_name_suggestion_message_round_trips() {
    // A frame from before the field existed decodes with no id.
    let old = r#"{"type":"branch_name_suggestion","target":{"kind":"repo","repo_id":"r1"},"name":"wt/brave-otter"}"#;
    match serde_json::from_str::<DaemonMessage>(old).expect("deserialize an old frame") {
        DaemonMessage::BranchNameSuggestion {
            target,
            name,
            request_id,
        } => {
            assert_eq!(
                target,
                SuggestTarget::Repo {
                    repo_id: "r1".to_string()
                }
            );
            assert_eq!(name, "wt/brave-otter");
            assert_eq!(request_id, None, "an old frame carries no id");
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let reply = DaemonMessage::BranchNameSuggestion {
        target: SuggestTarget::Repo {
            repo_id: "r1".to_string(),
        },
        name: "wt/brave-otter".to_string(),
        request_id: Some("launch-last-3".to_string()),
    };
    let json = serde_json::to_string(&reply).expect("serialize");
    assert!(json.contains(r#""request_id":"launch-last-3""#));
    match serde_json::from_str::<DaemonMessage>(&json).expect("deserialize") {
        DaemonMessage::BranchNameSuggestion { request_id, .. } => {
            assert_eq!(request_id.as_deref(), Some("launch-last-3"));
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    let unset = DaemonMessage::BranchNameSuggestion {
        target: SuggestTarget::Repo {
            repo_id: "r1".to_string(),
        },
        name: "wt/brave-otter".to_string(),
        request_id: None,
    };
    let json = serde_json::to_string(&unset).expect("serialize");
    assert!(
        !json.contains("request_id"),
        "an unset id stays off the wire"
    );
}

#[test]
fn discard_preview_round_trips() {
    let original = MemberBranchFate {
        repo_id: "r1".to_string(),
        repo_name: "repo".to_string(),
        branch: "wt/feature".to_string(),
        fate: BranchFate::WillDelete {
            into: "main".to_string(),
            via: MergeEvidence::Ancestry,
        },
    };
    let json = serde_json::to_string(&original).expect("serialize");
    let decoded: MemberBranchFate = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(original, decoded);
}

#[test]
fn spawn_request_id_round_trips_and_is_absent_when_unset() {
    let mut req = SpawnRequest {
        label: None,
        target: SpawnTarget::Workspace {
            workspace_id: "ws1".to_string(),
            branch_name: "feat/x".to_string(),
            base_branch: None,
            use_worktree: true,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktrees: Vec::new(),
        },
        mode: SessionMode::Interactive,
        initial_prompt: None,
        dangerously_skip_permissions: false,
        agent: Some(deepseek_selection()),
        extra_env: vec![],
        extra_args: Vec::new(),
        secret_env_keys: Vec::new(),
        prompt_injector: None,
        request_id: Some("req-1".to_string()),
        resume_conversation: None,
    };
    let json = serde_json::to_string(&req).expect("serialize");
    assert!(json.contains(r#""request_id":"req-1""#), "{json}");
    let decoded: SpawnRequest = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(req, decoded);

    req.request_id = None;
    let old_shape = serde_json::to_string(&req).expect("serialize");
    assert!(!old_shape.contains("request_id"), "{old_shape}");
    let decoded: SpawnRequest = serde_json::from_str(&old_shape).expect("deserialize");
    assert_eq!(decoded.request_id, None);
}

#[test]
fn duplicate_session_request_id_is_optional_and_round_trips() {
    let old: ClientMessage =
        serde_json::from_str(r#"{"type":"duplicate_session","session_id":"s1"}"#)
            .expect("a message without request_id decodes");
    assert!(
        matches!(
            &old,
            ClientMessage::DuplicateSession { session_id, request_id: None, .. } if session_id == "s1"
        ),
        "{old:?}"
    );
    let msg = ClientMessage::DuplicateSession {
        session_id: "s1".to_string(),
        request_id: Some("req-2".to_string()),
        carry_busy_excluded: false,
        same_checkout: false,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""request_id":"req-2""#), "{json}");
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            ClientMessage::DuplicateSession { session_id, request_id: Some(id), .. }
                if session_id == "s1" && id == "req-2"
        ),
        "{decoded:?}"
    );
}

#[test]
fn resume_session_round_trips() {
    let old: ClientMessage = serde_json::from_str(r#"{"type":"resume_session","session_id":"s1"}"#)
        .expect("a message without request_id decodes");
    assert!(
        matches!(
            &old,
            ClientMessage::ResumeSession { session_id, request_id: None } if session_id == "s1"
        ),
        "{old:?}"
    );
    let msg = ClientMessage::ResumeSession {
        session_id: "s1".to_string(),
        request_id: Some("req-3".to_string()),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"resume_session","session_id":"s1","request_id":"req-3"}"#
    );
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    assert!(
        matches!(
            &decoded,
            ClientMessage::ResumeSession { session_id, request_id: Some(id) }
                if session_id == "s1" && id == "req-3"
        ),
        "{decoded:?}"
    );
    assert_eq!(FEATURE_RESUME_SESSION, "resume_session");
}

#[test]
fn launch_last_round_trips() {
    let msg: ClientMessage = serde_json::from_str(
        r#"{"type":"launch_last","target":{"kind":"repo","id":"r1"},"request_id":"q1"}"#,
    )
    .expect("the message decodes");
    assert!(
        matches!(
            &msg,
            ClientMessage::LaunchLast { target: ContainerRef::Repo(id), request_id: Some(request) }
                if id == "r1" && request == "q1"
        ),
        "{msg:?}"
    );
    let json = serde_json::to_string(&msg).expect("serialize");
    assert_eq!(
        json,
        r#"{"type":"launch_last","target":{"kind":"repo","id":"r1"},"request_id":"q1"}"#
    );
    let without_id: ClientMessage =
        serde_json::from_str(r#"{"type":"launch_last","target":{"kind":"workspace","id":"w1"}}"#)
            .expect("a message without request_id decodes");
    assert!(
        matches!(
            &without_id,
            ClientMessage::LaunchLast { target: ContainerRef::Workspace(id), request_id: None }
                if id == "w1"
        ),
        "{without_id:?}"
    );
    let json = serde_json::to_string(&without_id).expect("serialize");
    assert!(!json.contains("request_id"), "{json}");
    assert_eq!(FEATURE_LAUNCH_LAST, "launch_last");
    assert_eq!(FEATURE_PRESET_JOB_REPEAT, "preset_job_repeat");
}
