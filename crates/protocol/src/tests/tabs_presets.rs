//! Tests of Dashboard and Costs tabs, tab lists, pane drops, presets and their launch.

use super::super::*;
use super::support::{claude_id, dashboard_time, deepseek_selection, sample_tab};

#[test]
fn a_dashboard_tab_round_trips() {
    let tab = TabEntry {
        id: "tab-d".to_string(),
        name: "Dashboard".to_string(),
        content: TabContent::Dashboard,
        created_at: dashboard_time(0),
        picked_layout: None,
    };
    let json = serde_json::to_string(&tab).expect("serialize");
    assert!(json.contains(r#""content":{"kind":"dashboard"}"#), "{json}");
    let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, tab);
    assert!(back.grid().is_none(), "a dashboard tab has no grid");
    assert!(back.grid_mut().is_none(), "a dashboard tab has no grid");

    let open = ClientMessage::OpenDashboardTab {
        id: "open-1".to_string(),
    };
    let json = serde_json::to_string(&open).expect("serialize");
    assert!(json.contains(r#""type":"open_dashboard_tab""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::OpenDashboardTab { id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");

    let opened = DaemonMessage::DashboardTabOpened {
        id: "open-1".to_string(),
        tab_id: "tab-d".to_string(),
    };
    let json = serde_json::to_string(&opened).expect("serialize");
    assert!(json.contains(r#""type":"dashboard_tab_opened""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::DashboardTabOpened { id, tab_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");
    assert_eq!(tab_id, "tab-d");
}

#[test]
fn costs_tab_content_round_trips() {
    let tab = TabEntry {
        id: "tab-c".to_string(),
        name: "Costs".to_string(),
        content: TabContent::Costs,
        created_at: dashboard_time(0),
        picked_layout: None,
    };
    let json = serde_json::to_string(&tab).expect("serialize");
    assert!(json.contains(r#""content":{"kind":"costs"}"#), "{json}");
    let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, tab);
    assert!(back.grid().is_none(), "a costs tab has no grid");
    assert!(back.grid_mut().is_none(), "a costs tab has no grid");
}

#[test]
fn open_costs_tab_round_trips() {
    let open = ClientMessage::OpenCostsTab {
        id: "open-1".to_string(),
    };
    let json = serde_json::to_string(&open).expect("serialize");
    assert!(json.contains(r#""type":"open_costs_tab""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::OpenCostsTab { id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");

    let opened = DaemonMessage::CostsTabOpened {
        id: "open-1".to_string(),
        tab_id: "tab-c".to_string(),
    };
    let json = serde_json::to_string(&opened).expect("serialize");
    assert!(json.contains(r#""type":"costs_tab_opened""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::CostsTabOpened { id, tab_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");
    assert_eq!(tab_id, "tab-c");
}

#[test]
fn plan_tab_content_round_trips() {
    let tab = TabEntry {
        id: "tab-p".to_string(),
        name: "Plan".to_string(),
        content: TabContent::Plan,
        created_at: dashboard_time(0),
        picked_layout: None,
    };
    let json = serde_json::to_string(&tab).expect("serialize");
    assert!(json.contains(r#""content":{"kind":"plan"}"#), "{json}");
    let mut back: TabEntry = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, tab);
    assert!(back.grid().is_none(), "a plan tab has no grid");
    assert!(back.grid_mut().is_none(), "a plan tab has no grid");
}

#[test]
fn open_plan_tab_round_trips() {
    let open = ClientMessage::OpenPlanTab {
        id: "open-1".to_string(),
    };
    let json = serde_json::to_string(&open).expect("serialize");
    assert!(json.contains(r#""type":"open_plan_tab""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::OpenPlanTab { id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");

    let opened = DaemonMessage::PlanTabOpened {
        id: "open-1".to_string(),
        tab_id: "tab-p".to_string(),
    };
    let json = serde_json::to_string(&opened).expect("serialize");
    assert!(json.contains(r#""type":"plan_tab_opened""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::PlanTabOpened { id, tab_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(id, "open-1");
    assert_eq!(tab_id, "tab-p");
}

#[test]
fn an_unknown_tab_content_decodes_as_unknown() {
    let content: TabContent =
        serde_json::from_str(r#"{"kind":"later","n":1}"#).expect("an unknown tab kind decodes");
    assert_eq!(content, TabContent::Unknown);
}

#[test]
fn a_tab_list_with_an_unknown_tab_kind_decodes() {
    let grid = serde_json::to_value(sample_tab()).expect("serialize");
    let list = serde_json::json!({
        "type": "tabs",
        "tabs": [
            {
                "id": "t",
                "name": "x",
                "content": {"kind": "later", "n": 1},
                "created_at": "2026-10-27T00:00:00Z",
            },
            grid,
        ],
    });
    let back: DaemonMessage =
        serde_json::from_value(list).expect("a tab list with an unknown kind decodes");
    let DaemonMessage::Tabs { tabs } = back else {
        panic!("decoded as another message");
    };
    let [later, grid] = tabs.as_slice() else {
        panic!("expected two tabs, got {tabs:?}");
    };
    assert_eq!(later.id, "t");
    assert_eq!(later.content, TabContent::Unknown);
    assert!(later.grid().is_none(), "an unknown tab has no grid");
    assert_eq!(grid, &sample_tab());
}

#[test]
fn tab_entry_picked_layout_round_trips() {
    for picked in [
        RearrangeLayout::Grid {
            cols: 3,
            aspect: None,
        },
        RearrangeLayout::Horizontal,
    ] {
        let original = TabEntry {
            picked_layout: Some(picked),
            ..sample_tab()
        };
        let json = serde_json::to_string(&original).expect("serialize");
        let decoded: TabEntry = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.picked_layout, Some(picked), "{json}");
        assert_eq!(decoded, original);
    }
}

#[test]
fn tab_entry_without_picked_layout_decodes_as_none() {
    let json = r#"{"id":"t","name":"Tab","content":{"kind":"grid","grid":{"kind":"pane","pane_id":"p1","session_id":null}},"created_at":"2023-11-14T22:13:20Z"}"#;
    let decoded: TabEntry = serde_json::from_str(json).expect("a pre-flag tab still decodes");
    assert_eq!(decoded.picked_layout, None);
}

#[test]
fn tab_entry_round_trip() {
    let original = sample_tab();
    let json = serde_json::to_string(&original).expect("serialize");
    let decoded: TabEntry = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(original, decoded);
}

#[test]
fn grid_node_pane_omits_session_id_default() {
    let json = r#"{"kind":"pane","pane_id":"p1"}"#;
    let node: GridNode = serde_json::from_str(json).expect("parse");
    assert_eq!(
        node,
        GridNode::Pane {
            pane_id: "p1".to_string(),
            session_id: None,
            host: None,
            follow: None,
        }
    );
}

#[test]
fn client_message_tab_variants_tagged() {
    let msg = ClientMessage::SplitPane {
        tab_id: "t1".to_string(),
        pane_id: "p1".to_string(),
        direction: SplitDirection::Horizontal,
        place: SplitPlace::Second,
        touch: false,
        new_session_id: None,
        host: None,
        follow: None,
        request_id: None,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"split_pane""#));
    assert!(json.contains(r#""direction":"horizontal""#));
    assert!(json.contains(r#""place":"second""#));
}

#[test]
fn daemon_message_tab_variants_tagged() {
    let msg = DaemonMessage::TabUpdated { tab: sample_tab() };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"tab_updated""#));
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    let DaemonMessage::TabUpdated { tab } = decoded else {
        panic!("wrong variant");
    };
    assert_eq!(tab, sample_tab());
}

#[test]
fn pane_drop_edge_serialization() {
    let cases = [
        (PaneDropEdge::Left, "left"),
        (PaneDropEdge::Right, "right"),
        (PaneDropEdge::Top, "top"),
        (PaneDropEdge::Bottom, "bottom"),
        (PaneDropEdge::Replace, "replace"),
        (PaneDropEdge::OuterLeft, "outer_left"),
        (PaneDropEdge::OuterRight, "outer_right"),
        (PaneDropEdge::OuterTop, "outer_top"),
        (PaneDropEdge::OuterBottom, "outer_bottom"),
    ];
    for (variant, expected) in cases {
        let json = serde_json::to_string(&variant).expect("serialize");
        assert_eq!(json, format!("\"{expected}\""));
    }
}

fn sample_preset() -> PresetEntry {
    PresetEntry {
        id: "bug-triage".to_string(),
        name: "Bug triage".to_string(),
        description: Some("Free-form bug prompts".to_string()),
        source_repo_id: "repo-1".to_string(),
        prompt_sources: vec![
            PresetPromptSource::File,
            PresetPromptSource::Folder {
                relative_path: "docs/plans/open-issues".to_string(),
            },
            PresetPromptSource::Inline,
        ],
        prompt_template: "{prompt}\n\nInvestigate.".to_string(),
        context_footer_lines: vec![FooterLine {
            label: "Client log".to_string(),
            variable: "client_log".to_string(),
        }],
        variables: vec![
            PresetVariable {
                name: "client_log".to_string(),
                label: "Client log".to_string(),
                kind: PresetVariableKind::LiteralPath {
                    path: "${LOCALAPPDATA}/yaat/yaat-client.log".to_string(),
                },
                prompt_at_launch: false,
                default: None,
                optional: true,
            },
            PresetVariable {
                name: "minutes".to_string(),
                label: "Minutes".to_string(),
                kind: PresetVariableKind::Text,
                prompt_at_launch: true,
                default: Some("60".to_string()),
                optional: true,
            },
            PresetVariable {
                name: "prod_log".to_string(),
                label: "Production server log".to_string(),
                kind: PresetVariableKind::Script {
                    cmd: "pwsh".to_string(),
                    args: vec![
                        "-NoProfile".to_string(),
                        "-File".to_string(),
                        "{repo_root}/tools/fetch-server-logs.ps1".to_string(),
                        "-Minutes".to_string(),
                        "{minutes}".to_string(),
                    ],
                    extract_pattern: Some(r"Saved \d+ lines to (.+?)\s*$".to_string()),
                    timeout_ms: 60_000,
                    skip_if_empty: Some("minutes".to_string()),
                },
                prompt_at_launch: false,
                default: None,
                optional: true,
            },
        ],
        branch_template: "bug/{date}/{index}".to_string(),
        session_label_template: Some("bug-{index}: {slug}".to_string()),
        default_use_worktree: Some(true),
        agent: Some(AgentSelection {
            agent: claude_id(),
            options: OptionValues::new(),
        }),
        tab_grouping: TabGroupingConfig::NewTab {
            layout: TabLayout::BalancedHorizontal,
            max_panes_per_tab: Some(6),
            tab_name_template: Some("bugs {date}".to_string()),
        },
        injector: InjectorTemplate {
            startup_delay_ms: 6000,
            pre_input: vec![
                InjectorStep::Write {
                    data_b64: "G1ta".to_string(),
                },
                InjectorStep::Delay { ms: 200 },
            ],
            post_input: vec![InjectorStep::Text {
                content: String::new(),
                newline: true,
            }],
            verify_mode_marker: None,
        },
        stagger_ms: 3000,
    }
}

#[test]
fn preset_entry_round_trip() {
    let original = sample_preset();
    let json = serde_json::to_string(&original).expect("serialize");
    let decoded: PresetEntry = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(original, decoded);
}

#[test]
fn script_variable_kind_tagged() {
    let kind = PresetVariableKind::Script {
        cmd: "pwsh".to_string(),
        args: vec!["-File".to_string(), "x.ps1".to_string()],
        extract_pattern: Some("(\\S+)".to_string()),
        timeout_ms: 30_000,
        skip_if_empty: Some("minutes".to_string()),
    };
    let json = serde_json::to_string(&kind).expect("serialize");
    assert!(json.contains(r#""kind":"script""#));
    let decoded: PresetVariableKind = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, kind);
}

#[test]
fn toggle_variable_kind_tagged() {
    let kind = PresetVariableKind::Toggle {
        value: "${LOCALAPPDATA}/yaat/yaat-client.log".to_string(),
    };
    let json = serde_json::to_string(&kind).expect("serialize");
    assert!(json.contains(r#""kind":"toggle""#));
    let decoded: PresetVariableKind = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, kind);
}

#[test]
fn script_variable_kind_defaults() {
    let json = r#"{"kind":"script","cmd":"echo","args":["hi"]}"#;
    let decoded: PresetVariableKind = serde_json::from_str(json).expect("parse");
    match decoded {
        PresetVariableKind::Script {
            cmd,
            args,
            extract_pattern,
            timeout_ms,
            skip_if_empty,
        } => {
            assert_eq!(cmd, "echo");
            assert_eq!(args, vec!["hi"]);
            assert_eq!(extract_pattern, None);
            assert_eq!(timeout_ms, 60_000);
            assert_eq!(skip_if_empty, None);
        }
        other => panic!("expected Script kind, got {other:?}"),
    }
}

#[test]
fn resolve_preset_scripts_message_tagged() {
    let msg = ClientMessage::ResolvePresetScripts {
        id: "r1".to_string(),
        target: PresetTarget::Repo {
            repo_id: "repo-1".to_string(),
        },
        preset_id: "bug-triage".to_string(),
        variable_values: vec![("minutes".to_string(), "30".to_string())],
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"resolve_preset_scripts""#));
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    let ClientMessage::ResolvePresetScripts { id, preset_id, .. } = decoded else {
        panic!("wrong variant");
    };
    assert_eq!(id, "r1");
    assert_eq!(preset_id, "bug-triage");
}

#[test]
fn preset_scripts_resolved_message_tagged() {
    let msg = DaemonMessage::PresetScriptsResolved {
        id: "r1".to_string(),
        values: vec![("prod_log".to_string(), "C:/logs/p.log".to_string())],
        executed_commands: vec![ScriptCommandPreview {
            variable_name: "prod_log".to_string(),
            cmd: "pwsh".to_string(),
            args: vec!["-Minutes".to_string(), "30".to_string()],
        }],
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"preset_scripts_resolved""#));
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    let DaemonMessage::PresetScriptsResolved {
        values,
        executed_commands,
        ..
    } = decoded
    else {
        panic!("wrong variant");
    };
    assert_eq!(values.len(), 1);
    assert_eq!(executed_commands.len(), 1);
    assert_eq!(executed_commands[0].variable_name, "prod_log");
}

#[test]
fn launch_preset_message_carries_job_id() {
    let msg = ClientMessage::LaunchPreset {
        job_id: "preset-job-1".to_string(),
        target: PresetTarget::Repo {
            repo_id: "repo-1".to_string(),
        },
        preset_id: "bug-triage".to_string(),
        source: LaunchPresetSource::Inline {
            prompts: vec!["one".to_string()],
        },
        variable_values: Vec::new(),
        use_worktree_override: None,
        max_panes_per_tab_override: None,
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""job_id":"preset-job-1""#));
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    let ClientMessage::LaunchPreset { job_id, .. } = decoded else {
        panic!("wrong variant");
    };
    assert_eq!(job_id, "preset-job-1");
}

#[test]
fn github_issues_prompt_source_roundtrips() {
    let src = PresetPromptSource::GithubIssues;
    let json = serde_json::to_string(&src).expect("serialize");
    assert_eq!(json, r#"{"kind":"github_issues"}"#);
    let decoded: PresetPromptSource = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, src);
}

#[test]
fn github_issues_launch_source_roundtrips() {
    let src = LaunchPresetSource::GithubIssues {
        spec: "123-127, 131".to_string(),
    };
    let json = serde_json::to_string(&src).expect("serialize");
    let decoded: LaunchPresetSource = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, src);
}

#[test]
fn launch_preset_message_defaults_legacy_job_id() {
    let json = r#"{
            "type":"launch_preset",
            "target":{"kind":"repo","repo_id":"repo-1"},
            "preset_id":"bug-triage",
            "source":{"kind":"inline","prompts":["one"]},
            "variable_values":[],
            "use_worktree_override":null,
            "max_panes_per_tab_override":null
        }"#;
    let decoded: ClientMessage = serde_json::from_str(json).expect("deserialize");
    let ClientMessage::LaunchPreset { job_id, .. } = decoded else {
        panic!("wrong variant");
    };
    assert_eq!(job_id, "");
}

#[test]
fn cancel_preset_launch_message_tagged() {
    let msg = ClientMessage::CancelPresetLaunch {
        job_id: "preset-job-1".to_string(),
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"cancel_preset_launch""#));
    let decoded: ClientMessage = serde_json::from_str(&json).expect("deserialize");
    let ClientMessage::CancelPresetLaunch { job_id } = decoded else {
        panic!("wrong variant");
    };
    assert_eq!(job_id, "preset-job-1");
}

#[test]
fn preset_launch_job_updated_message_tagged() {
    let msg = DaemonMessage::PresetLaunchJobUpdated {
        job: PresetLaunchJobSnapshot {
            job_id: "preset-job-1".to_string(),
            preset_id: "bug-triage".to_string(),
            target: PresetTarget::Repo {
                repo_id: "repo-1".to_string(),
            },
            total: 2,
            launched: 1,
            created_session_ids: vec!["session-1".to_string()],
            created_tab_ids: vec!["tab-1".to_string()],
            status: PresetLaunchJobStatus::Spawning,
            error: None,
            current_tab_id: Some("tab-1".to_string()),
        },
    };
    let json = serde_json::to_string(&msg).expect("serialize");
    assert!(json.contains(r#""type":"preset_launch_job_updated""#));
    assert!(json.contains(r#""status":"spawning""#));
    let decoded: DaemonMessage = serde_json::from_str(&json).expect("deserialize");
    let DaemonMessage::PresetLaunchJobUpdated { job } = decoded else {
        panic!("wrong variant");
    };
    assert_eq!(job.job_id, "preset-job-1");
    assert_eq!(job.status, PresetLaunchJobStatus::Spawning);
    assert_eq!(job.created_session_ids, vec!["session-1".to_string()]);
}

#[test]
fn preset_launch_running_scripts_status_tagged() {
    let status = PresetLaunchJobStatus::RunningScripts;
    let json = serde_json::to_string(&status).expect("serialize");
    assert_eq!(json, r#""running_scripts""#);
    let decoded: PresetLaunchJobStatus = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, PresetLaunchJobStatus::RunningScripts);
}

#[test]
fn injector_step_variants_tagged() {
    let steps = vec![
        InjectorStep::Delay { ms: 200 },
        InjectorStep::Write {
            data_b64: "G1ta".to_string(),
        },
        InjectorStep::Text {
            content: "hello".to_string(),
            newline: true,
        },
    ];
    let json = serde_json::to_string(&steps).expect("serialize");
    assert!(json.contains(r#""kind":"delay""#));
    assert!(json.contains(r#""kind":"write""#));
    assert!(json.contains(r#""kind":"text""#));
    let decoded: Vec<InjectorStep> = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(steps, decoded);
}

#[test]
fn preset_target_tagged() {
    let repo = PresetTarget::Repo {
        repo_id: "r1".to_string(),
    };
    let json = serde_json::to_string(&repo).expect("serialize");
    assert!(json.contains(r#""kind":"repo""#));
    assert!(json.contains(r#""repo_id":"r1""#));
}

#[test]
fn preset_entry_omits_optional_fields_when_default() {
    let minimal = r#"{
            "id": "smoke",
            "name": "Smoke",
            "prompt_sources": [{"kind":"inline"}],
            "prompt_template": "{prompt}",
            "branch_template": "tmp/{index}",
            "tab_grouping": {"kind":"none"},
            "injector": {"startup_delay_ms": 0, "pre_input": [], "post_input": []}
        }"#;
    let preset: PresetEntry = serde_json::from_str(minimal).expect("parse minimal preset");
    assert_eq!(preset.id, "smoke");
    assert_eq!(preset.stagger_ms, 3000);
    assert_eq!(preset.variables, Vec::<PresetVariable>::new());
    assert_eq!(preset.context_footer_lines, Vec::<FooterLine>::new());
    assert_eq!(preset.default_use_worktree, None);
    assert_eq!(preset.agent, None);
}

#[test]
fn spawn_request_round_trip_with_injector() {
    let req = SpawnRequest {
        label: Some("test".to_string()),
        target: SpawnTarget::Single {
            repo_id: "r1".to_string(),
            branch_name: "bug/1".to_string(),
            base_branch: None,
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        },
        mode: SessionMode::Interactive,
        initial_prompt: None,
        dangerously_skip_permissions: true,
        agent: Some(deepseek_selection()),
        extra_env: vec![],
        extra_args: Vec::new(),
        prompt_injector: Some(PromptInjector {
            steps: vec![
                InjectorStep::Delay { ms: 6000 },
                InjectorStep::Write {
                    data_b64: "G1ta".to_string(),
                },
                InjectorStep::Text {
                    content: "investigate".to_string(),
                    newline: false,
                },
            ],
            verify_mode_marker: None,
            startup: InjectorStartup::AgentTui,
        }),
        secret_env_keys: Vec::new(),
        request_id: None,
        resume_conversation: None,
    };
    let json = serde_json::to_string(&req).expect("serialize");
    let decoded: SpawnRequest = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(req, decoded);
}

#[test]
fn injector_startup_defaults_to_agent_tui_and_absorbs_unknown_rules() {
    let old: PromptInjector =
        serde_json::from_str(r#"{"steps":[{"kind":"delay","ms":6000}]}"#).expect("decode");
    assert_eq!(old.startup, InjectorStartup::AgentTui);
    let shell: PromptInjector =
        serde_json::from_str(r#"{"steps":[],"startup":"shell_prompt"}"#).expect("decode");
    assert_eq!(shell.startup, InjectorStartup::ShellPrompt);
    let newer: PromptInjector =
        serde_json::from_str(r#"{"steps":[],"startup":"from_the_future"}"#).expect("decode");
    assert_eq!(newer.startup, InjectorStartup::Unknown);
}

#[test]
fn spawn_request_round_trip_standalone_shell() {
    let req = SpawnRequest {
        label: None,
        target: SpawnTarget::Standalone {
            cwd: Some("X:/scratch".to_string()),
            add_dirs: Vec::new(),
        },
        mode: SessionMode::PlainShell,
        initial_prompt: None,
        dangerously_skip_permissions: false,
        agent: None,
        extra_env: vec![],
        extra_args: Vec::new(),
        secret_env_keys: Vec::new(),
        prompt_injector: None,
        request_id: None,
        resume_conversation: None,
    };
    let json = serde_json::to_string(&req).expect("serialize");
    let decoded: SpawnRequest = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(req, decoded);
    assert!(json.contains(r#""kind":"standalone""#));
    assert!(json.contains(r#""mode":"plain_shell""#));
}
