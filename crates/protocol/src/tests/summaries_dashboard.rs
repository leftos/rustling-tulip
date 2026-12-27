//! Tests of git reads, env names, summaries, the summarizer, perf and the Dashboard's facts.

use super::super::*;
use super::support::dashboard_time;

#[test]
fn git_read_request_id_is_optional_and_round_trips() {
    let decoded: ClientMessage = serde_json::from_str(r#"{"type":"repo_status","repo_id":"r1"}"#)
        .expect("a git read without request_id decodes");
    assert!(matches!(
        decoded,
        ClientMessage::RepoStatus {
            request_id: None,
            ..
        }
    ));
    let msg = ClientMessage::RepoStatus {
        repo_id: "r1".to_owned(),
        worktree_path: None,
        request_id: Some("q1".to_owned()),
    };
    let json = serde_json::to_string(&msg).expect("serializes");
    assert!(json.contains(r#""request_id":"q1""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(
        back,
        ClientMessage::RepoStatus { request_id: Some(id), .. } if id == "q1"
    ));
}

#[test]
fn env_names_round_trips() {
    let decoded: ClientMessage = serde_json::from_str(r#"{"type":"list_env_names"}"#)
        .expect("a list_env_names without request_id decodes");
    assert!(matches!(
        decoded,
        ClientMessage::ListEnvNames { request_id: None }
    ));
    let request = ClientMessage::ListEnvNames {
        request_id: Some("r1".to_owned()),
    };
    let json = serde_json::to_string(&request).expect("serializes");
    assert!(json.contains(r#""type":"list_env_names""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(matches!(
        back,
        ClientMessage::ListEnvNames { request_id: Some(id) } if id == "r1"
    ));

    let names = vec![
        EnvName {
            name: "DEEPSEEK_API_KEY".to_owned(),
            scopes: vec![EnvScope::User],
        },
        EnvName {
            name: "Path".to_owned(),
            scopes: vec![EnvScope::Process, EnvScope::User, EnvScope::System],
        },
    ];
    for request_id in [None, Some("r2".to_owned())] {
        let reply = DaemonMessage::EnvNames {
            names: names.clone(),
            request_id: request_id.clone(),
        };
        let json = serde_json::to_string(&reply).expect("serializes");
        assert!(json.contains(r#""type":"env_names""#), "{json}");
        assert!(
            json.contains(r#""scopes":["process","user","system"]"#),
            "{json}"
        );
        let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
        let DaemonMessage::EnvNames {
            names: back_names,
            request_id: back_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(back_names, names);
        assert_eq!(back_id, request_id);
    }
    let bare: DaemonMessage = serde_json::from_str(r#"{"type":"env_names","names":[]}"#)
        .expect("an env_names without request_id decodes");
    assert!(matches!(
        bare,
        DaemonMessage::EnvNames { request_id: None, ref names } if names.is_empty()
    ));
}

#[test]
fn an_unknown_env_scope_decodes_as_unknown() {
    let name: EnvName = serde_json::from_str(r#"{"name":"A","scopes":["user","volatile"]}"#)
        .expect("an unknown scope decodes in place");
    assert_eq!(name.scopes, [EnvScope::User, EnvScope::Unknown]);
}

#[test]
fn a_session_summary_round_trips() {
    let summary = SessionSummary {
        kind: Some(AlertKind::NeedsAnswer),
        headline: "waits for the schema choice".to_string(),
        lines: vec![
            SummaryLine {
                text: "Asks which of the two migrations runs first".to_string(),
                at: "2026-10-27T00:05:00Z".parse().expect("a valid timestamp"),
                source: SummarySource::Model,
                provisional: true,
            },
            SummaryLine {
                text: "Wrote two migrations".to_string(),
                at: "2026-10-27T00:00:00Z".parse().expect("a valid timestamp"),
                source: SummarySource::Template,
                provisional: false,
            },
        ],
        updated_at: "2026-10-27T00:05:00Z".parse().expect("a valid timestamp"),
        source: SummarySource::Model,
    };
    let json = serde_json::to_string(&summary).expect("a summary serializes");
    let back: SessionSummary = serde_json::from_str(&json).expect("a summary decodes");
    assert_eq!(back, summary);
}

#[test]
fn a_session_summary_takes_its_defaults() {
    let summary: SessionSummary = serde_json::from_str(
        r#"{"headline":"h","updated_at":"2026-10-27T00:00:00Z","source":"template"}"#,
    )
    .expect("a bare summary decodes");
    assert_eq!(summary.kind, None);
    assert_eq!(summary.lines, Vec::<SummaryLine>::new());
}

#[test]
fn a_summary_line_takes_its_defaults() {
    let line: SummaryLine =
        serde_json::from_str(r#"{"text":"t","at":"2026-10-27T00:00:00Z","source":"model"}"#)
            .expect("a bare line decodes");
    assert!(!line.provisional);
}

#[test]
fn an_unknown_alert_kind_and_source_decode_as_unknown() {
    let kind: AlertKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
    assert_eq!(kind, AlertKind::Unknown);
    let source: SummarySource =
        serde_json::from_str(r#""later""#).expect("an unknown source decodes");
    assert_eq!(source, SummarySource::Unknown);
}

#[test]
fn a_waiting_alert_round_trips() {
    let alert = DaemonMessage::WaitingAlert {
        session_id: "s1".to_string(),
        kind: Some(AlertKind::NeedsAnswer),
        notification: "Needs your answer".to_string(),
        source: SummarySource::Model,
    };
    let json = serde_json::to_string(&alert).expect("an alert serializes");
    let back: DaemonMessage = serde_json::from_str(&json).expect("an alert decodes");
    let DaemonMessage::WaitingAlert {
        session_id,
        kind,
        notification,
        source,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(session_id, "s1");
    assert_eq!(kind, Some(AlertKind::NeedsAnswer));
    assert_eq!(notification, "Needs your answer");
    assert_eq!(source, SummarySource::Model);
}

fn sample_summarizer_settings() -> SummarizerSettings {
    SummarizerSettings {
        enabled: true,
        provider: "cli-small".to_string(),
        key_source: SummarizerKeySource::Env {
            variable: "SUMMARY_KEY".to_string(),
        },
        daily_cap_usd: 0.5,
    }
}

#[test]
fn summarizer_requests_round_trip() {
    for request_id in [None, Some("req-1".to_string())] {
        let set = ClientMessage::SetSummarizerSettings {
            settings: sample_summarizer_settings(),
            request_id: request_id.clone(),
        };
        let json = serde_json::to_string(&set).expect("serialize");
        assert!(
            json.contains(r#""type":"set_summarizer_settings""#),
            "{json}"
        );
        assert!(json.contains(r#""kind":"env""#), "{json}");
        assert_eq!(json.contains("request_id"), request_id.is_some(), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::SetSummarizerSettings {
            settings,
            request_id: echoed,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(settings, sample_summarizer_settings());
        assert_eq!(echoed, request_id);

        let test = ClientMessage::TestSummary {
            request_id: request_id.clone(),
        };
        let json = serde_json::to_string(&test).expect("serialize");
        assert!(json.contains(r#""type":"test_summary""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::TestSummary { request_id: echoed } = back else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(echoed, request_id);
    }
}

#[test]
fn summarizer_settings_take_their_defaults() {
    let settings: SummarizerSettings =
        serde_json::from_str(r#"{"enabled":false,"provider":"p","daily_cap_usd":1.0}"#)
            .expect("bare settings decode");
    assert_eq!(settings.key_source, SummarizerKeySource::Stored);
}

#[test]
fn a_summarizer_key_round_trips_and_never_prints() {
    let set = ClientMessage::SetSummarizerKey {
        provider: "api-small".to_string(),
        key: Some(Secret("sk-very-secret".to_string())),
        request_id: Some("req-2".to_string()),
    };
    let debug = format!("{set:?}");
    assert!(!debug.contains("sk-very-secret"), "{debug}");
    let json = serde_json::to_string(&set).expect("serialize");
    assert!(json.contains(r#""type":"set_summarizer_key""#), "{json}");
    assert!(json.contains(r#""key":"sk-very-secret""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::SetSummarizerKey {
        provider,
        key,
        request_id,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(provider, "api-small");
    assert_eq!(key, Some(Secret("sk-very-secret".to_string())));
    assert_eq!(request_id, Some("req-2".to_string()));

    let delete: ClientMessage =
        serde_json::from_str(r#"{"type":"set_summarizer_key","provider":"api-small"}"#)
            .expect("a key delete decodes");
    assert!(matches!(
        delete,
        ClientMessage::SetSummarizerKey {
            key: None,
            request_id: None,
            ..
        }
    ));
}

#[test]
fn summarizer_status_and_test_reply_round_trip() {
    let providers = vec![SummarizerProvider {
        id: "api-small".to_string(),
        name: "Small model (API)".to_string(),
        needs_key: true,
        privacy: "Sends the last turns to the provider.".to_string(),
    }];
    let keys = vec![SummarizerKey {
        provider: "api-small".to_string(),
        state: KeyState::EnvMissing,
    }];
    let status = DaemonMessage::SummarizerStatus {
        settings: sample_summarizer_settings(),
        providers: providers.clone(),
        keys: keys.clone(),
        spend_today_usd: 0.12,
        cap_reached: true,
    };
    let json = serde_json::to_string(&status).expect("serialize");
    assert!(json.contains(r#""type":"summarizer_status""#), "{json}");
    assert!(json.contains(r#""state":"env_missing""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::SummarizerStatus {
        settings,
        providers: back_providers,
        keys: back_keys,
        spend_today_usd,
        cap_reached,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(settings, sample_summarizer_settings());
    assert_eq!(back_providers, providers);
    assert_eq!(back_keys, keys);
    assert_eq!(spend_today_usd.to_bits(), 0.12_f64.to_bits());
    assert!(cap_reached);

    let result = SummaryTestResult {
        kind: Some(AlertKind::WorkingUpdate),
        headline: "runs the test suite".to_string(),
        notification: "Running the tests".to_string(),
        source: SummarySource::Model,
    };
    let reply = DaemonMessage::SummaryTest {
        result: result.clone(),
        latency_ms: 840,
        cost_usd: 0.001,
        request_id: Some("req-3".to_string()),
    };
    let json = serde_json::to_string(&reply).expect("serialize");
    assert!(json.contains(r#""type":"summary_test""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::SummaryTest {
        result: back_result,
        latency_ms,
        cost_usd,
        request_id,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(back_result, result);
    assert_eq!(latency_ms, 840);
    assert_eq!(cost_usd.to_bits(), 0.001_f64.to_bits());
    assert_eq!(request_id, Some("req-3".to_string()));
}

#[test]
fn an_unknown_key_state_decodes_as_unknown() {
    let state: KeyState = serde_json::from_str(r#""later""#).expect("an unknown state decodes");
    assert_eq!(state, KeyState::Unknown);
}

#[test]
fn an_unknown_key_source_decodes_as_unknown() {
    let source: SummarizerKeySource = serde_json::from_str(r#"{"kind":"later","vault":"v"}"#)
        .expect("an unknown key source decodes");
    assert_eq!(source, SummarizerKeySource::Unknown);
}

fn sample_session_facts() -> SessionFacts {
    let shell = AgentNode {
        key: "bg:b1".to_string(),
        kind: AgentKind::Shell,
        name: "cargo test".to_string(),
        task: String::new(),
        activity: Vec::new(),
        state: AgentState::Finished,
        started_at: dashboard_time(2),
        stuck: None,
        model: None,
        effort: None,
        children: Vec::new(),
    };
    let dispatch = AgentNode {
        key: "dispatch:run-7".to_string(),
        kind: AgentKind::Dispatch,
        name: "implementer".to_string(),
        task: "RT-482".to_string(),
        activity: vec![0, 3, 5],
        state: AgentState::Running,
        started_at: dashboard_time(0),
        stuck: Some(StuckReason::ToolFailures { count: 3 }),
        model: None,
        effort: None,
        children: vec![shell],
    };
    SessionFacts {
        session_id: "s1".to_string(),
        now: NowLine {
            kind: NowKind::RunningTool,
            text: "Running Bash · 1m: cargo test".to_string(),
            since: Some(dashboard_time(1)),
        },
        agents: vec![dispatch],
        context_percent: Some(81),
        context_tokens: Some(810_000),
        tokens_in: 120_000,
        tokens_out: 9_000,
        cost_usd: 1.25,
        activity: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        stuck: vec![StuckReason::ContextHigh],
        last_activity_at: Some(dashboard_time(3)),
        issue: Some("RT-482".to_string()),
        model: Some("model-x".to_string()),
    }
}

fn full_perf_sample() -> PerfSample {
    PerfSample {
        at: dashboard_time(4),
        interval_ms: 2000,
        machine: MachineSample {
            cpu_percent: Some(37.5),
            mem_used_bytes: 8_000_000_000,
            mem_total_bytes: 16_000_000_000,
        },
    }
}

#[test]
fn perf_messages_round_trip() {
    assert_eq!(FEATURE_PERF_MONITOR, "perf_monitor");
    for on in [true, false] {
        let watch = ClientMessage::WatchPerf { on };
        let json = serde_json::to_string(&watch).expect("serialize");
        assert!(json.contains(r#""type":"watch_perf""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        assert!(
            matches!(back, ClientMessage::WatchPerf { on: back_on } if back_on == on),
            "{json}"
        );
    }

    let perf = DaemonMessage::Perf {
        sample: full_perf_sample(),
    };
    let json = serde_json::to_string(&perf).expect("serialize");
    assert!(json.starts_with(r#"{"type":"perf""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(&back, DaemonMessage::Perf { sample } if *sample == full_perf_sample()),
        "{json}"
    );
}

#[test]
fn a_perf_sample_without_optional_fields_decodes() {
    for json in [
        r#"{"type":"perf","sample":{"at":"2026-11-12T10:00:00Z"}}"#,
        r#"{"type":"perf","sample":{"at":"2026-11-12T10:00:00Z","machine":{}}}"#,
    ] {
        let back: DaemonMessage = serde_json::from_str(json).expect("a bare sample decodes");
        let DaemonMessage::Perf { sample } = back else {
            panic!("not a perf message: {back:?}");
        };
        assert_eq!(sample.interval_ms, 0, "{json}");
        assert_eq!(sample.machine, MachineSample::default(), "{json}");
    }
}

#[test]
fn dashboard_facts_messages_round_trip() {
    let watch = ClientMessage::WatchDashboard { on: true };
    let json = serde_json::to_string(&watch).expect("serialize");
    assert!(json.contains(r#""type":"watch_dashboard""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    assert!(
        matches!(back, ClientMessage::WatchDashboard { on: true }),
        "{json}"
    );

    let totals = DayTotals {
        cost_usd: 4.5,
        tokens: 300_000,
        commits: 7,
        issues_done: 2,
        releases: vec![ReleaseProgress {
            name: "vNext".to_string(),
            done: 11,
            total: 18,
        }],
    };
    let message = DaemonMessage::DashboardFacts {
        facts: vec![sample_session_facts()],
        totals: totals.clone(),
        linear_synced_at: Some(dashboard_time(4)),
    };
    let json = serde_json::to_string(&message).expect("serialize");
    assert!(json.contains(r#""type":"dashboard_facts""#), "{json}");
    assert!(
        json.contains(r#""kind":"tool_failures","count":3"#),
        "{json}"
    );
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::DashboardFacts {
        facts,
        totals: back_totals,
        linear_synced_at,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(facts, vec![sample_session_facts()]);
    assert_eq!(back_totals, totals);
    assert_eq!(linear_synced_at, Some(dashboard_time(4)));
}

#[test]
fn bare_dashboard_facts_take_their_defaults() {
    let facts: SessionFacts =
        serde_json::from_str(r#"{"session_id":"s1","now":{"kind":"thinking","text":"Thinking"}}"#)
            .expect("bare facts decode");
    assert_eq!(facts.now.kind, NowKind::Thinking);
    assert_eq!(facts.now.since, None);
    assert_eq!(facts.agents, Vec::<AgentNode>::new());
    assert_eq!(facts.context_percent, None);
    assert_eq!(facts.context_tokens, None);
    assert_eq!(facts.activity, Vec::<u16>::new());
    assert_eq!(facts.stuck, Vec::<StuckReason>::new());
    assert_eq!(facts.last_activity_at, None);
    assert_eq!(facts.issue, None);

    let message: DaemonMessage =
        serde_json::from_str(r#"{"type":"dashboard_facts","facts":[],"totals":{}}"#)
            .expect("a bare facts message decodes");
    let DaemonMessage::DashboardFacts {
        totals,
        linear_synced_at,
        ..
    } = message
    else {
        panic!("decoded as another message");
    };
    assert_eq!(totals, DayTotals::default());
    assert_eq!(linear_synced_at, None);

    let quiet = sample_session_facts().agents[0].children[0].clone();
    let json = serde_json::to_string(&quiet).expect("serialize");
    assert!(
        !json.contains("activity"),
        "an agent with no counts sends none: {json}"
    );
}

#[test]
fn an_agent_node_round_trips_its_model_and_effort() {
    let node = AgentNode {
        key: "subagent:a1".to_string(),
        kind: AgentKind::Subagent,
        name: "look at the parser".to_string(),
        task: String::new(),
        activity: Vec::new(),
        state: AgentState::Running,
        started_at: dashboard_time(0),
        stuck: None,
        model: Some("Opus 5.5".to_string()),
        effort: Some("high".to_string()),
        children: Vec::new(),
    };
    let json = serde_json::to_string(&node).expect("serialize");
    assert!(json.contains(r#""model":"Opus 5.5""#), "{json}");
    assert!(json.contains(r#""effort":"high""#), "{json}");
    let back: AgentNode = serde_json::from_str(&json).expect("round-trips");
    assert_eq!(back, node);

    let mut quiet = node.clone();
    quiet.model = None;
    quiet.effort = None;
    let json = serde_json::to_string(&quiet).expect("serialize");
    assert!(!json.contains("model"), "no model sends no key: {json}");
    assert!(!json.contains("effort"), "no effort sends no key: {json}");

    let bare: AgentNode = serde_json::from_str(
        r#"{"key":"bg:b1","kind":"shell","name":"bg shell b1","state":"running","started_at":"2026-10-28T12:00:00Z"}"#,
    )
    .expect("a node without them decodes");
    assert_eq!(bare.model, None);
    assert_eq!(bare.effort, None);
}

#[test]
fn an_unknown_now_kind_decodes_as_unknown() {
    let kind: NowKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
    assert_eq!(kind, NowKind::Unknown);
}

#[test]
fn an_unknown_stuck_reason_decodes_as_unknown() {
    let reason: StuckReason =
        serde_json::from_str(r#"{"kind":"later","minutes":4}"#).expect("an unknown reason decodes");
    assert_eq!(reason, StuckReason::Unknown);
}

#[test]
fn an_unknown_agent_kind_decodes_as_unknown() {
    let kind: AgentKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
    assert_eq!(kind, AgentKind::Unknown);
}

#[test]
fn an_unknown_agent_state_decodes_as_unknown() {
    let state: AgentState = serde_json::from_str(r#""later""#).expect("an unknown state decodes");
    assert_eq!(state, AgentState::Unknown);
}

#[test]
fn screen_dump_messages_round_trip() {
    let ask = ClientMessage::DumpScreen {
        session_id: "s1".to_string(),
        request_id: Some("req-9".to_string()),
    };
    let json = serde_json::to_string(&ask).expect("serialize");
    assert!(json.contains(r#""type":"dump_screen""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::DumpScreen {
        session_id,
        request_id,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(session_id, "s1");
    assert_eq!(request_id, Some("req-9".to_string()));

    let explanation = ScreenExplanation {
        verdict: "idle".to_string(),
        winner: Some("idle_prompt_box".to_string()),
        from_title: false,
        rules: vec![ScreenRuleTrace {
            name: "idle_prompt_box".to_string(),
            priority: 500,
            region: "prompt_box_body".to_string(),
            verdict: "idle".to_string(),
            matched: true,
            vetoed_by: Some(2),
            preview: "❯ ".to_string(),
        }],
        rejected: vec!["screen rule \"x\": bad".to_string()],
    };
    let dump = DaemonMessage::ScreenDump {
        session_id: "s1".to_string(),
        request_id: Some("req-9".to_string()),
        cols: 80,
        rows: 2,
        grid: vec!["one".to_string(), String::new()],
        title: Some("t".to_string()),
        agent: Some(AgentId("agent-x".to_string())),
        explanation: explanation.clone(),
    };
    let json = serde_json::to_string(&dump).expect("serialize");
    assert!(json.contains(r#""type":"screen_dump""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::ScreenDump {
        session_id,
        request_id,
        cols,
        rows,
        grid,
        title,
        agent,
        explanation: back_explanation,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(session_id, "s1");
    assert_eq!(request_id, Some("req-9".to_string()));
    assert_eq!((cols, rows), (80, 2));
    assert_eq!(grid, ["one", ""]);
    assert_eq!(title, Some("t".to_string()));
    assert_eq!(agent, Some(AgentId("agent-x".to_string())));
    assert_eq!(back_explanation, explanation);

    let bare: DaemonMessage =
        serde_json::from_str(r#"{"type":"screen_dump","session_id":"s1","cols":1,"rows":1}"#)
            .expect("a bare dump decodes");
    let DaemonMessage::ScreenDump {
        grid, explanation, ..
    } = bare
    else {
        panic!("decoded as another message");
    };
    assert_eq!(grid, Vec::<String>::new());
    assert_eq!(explanation, ScreenExplanation::default());
}

#[test]
fn fallback_push_messages_round_trip() {
    let ask = ClientMessage::SendFallbackPush {
        request_id: Some("req-7".to_string()),
    };
    let json = serde_json::to_string(&ask).expect("serialize");
    assert!(json.contains(r#""type":"send_fallback_push""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::SendFallbackPush { request_id } = back else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(request_id, Some("req-7".to_string()));

    let sent = DaemonMessage::FallbackPushSent {
        request_id: Some("req-7".to_string()),
        phones: 2,
        sent: 1,
    };
    let json = serde_json::to_string(&sent).expect("serialize");
    assert!(json.contains(r#""type":"fallback_push_sent""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::FallbackPushSent {
        request_id,
        phones,
        sent,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(request_id, Some("req-7".to_string()));
    assert_eq!((phones, sent), (2, 1));
}

#[test]
fn session_detail_messages_round_trip() {
    let get = ClientMessage::GetSessionDetail {
        session_id: "s1".to_string(),
        request_id: Some("req-4".to_string()),
    };
    let json = serde_json::to_string(&get).expect("serialize");
    assert!(json.contains(r#""type":"get_session_detail""#), "{json}");
    let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
    let ClientMessage::GetSessionDetail {
        session_id,
        request_id,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(session_id, "s1");
    assert_eq!(request_id, Some("req-4".to_string()));

    let lines = vec![SummaryLine {
        text: "Fixed the flaky tab test".to_string(),
        at: dashboard_time(5),
        source: SummarySource::Model,
        provisional: false,
    }];
    let work = RecentWork {
        commits: vec![WorkCommit {
            sha: "a".repeat(40),
            short_sha: "aaaaaaa".to_string(),
            subject: "fix: keep the tab".to_string(),
            at: dashboard_time(5),
        }],
        issues_done: vec![WorkIssue {
            key: "RT-1".to_string(),
            title: "Keep the tab".to_string(),
        }],
        files: vec![WorkFile {
            path: "src/a.rs".to_string(),
            status: "M".to_string(),
            added: 3,
            deleted: 1,
        }],
        files_total: 51,
        landed: Some(WorkTotals {
            files: 4,
            added: 30,
            deleted: 2,
        }),
        pull_request: Some(WorkPullRequest {
            number: 12,
            state: PullRequestState::Open,
            checks: PullRequestChecks::Pending,
        }),
    };
    let detail = DaemonMessage::SessionDetail {
        session_id: "s1".to_string(),
        lines: lines.clone(),
        prompt: Some("Fix the build".to_string()),
        work: work.clone(),
        started_at: Some(dashboard_time(1)),
        worktrees: vec!["D:/src/r1.wt/fix-tab".to_string()],
        request_id: Some("req-4".to_string()),
    };
    let json = serde_json::to_string(&detail).expect("serialize");
    assert!(json.contains(r#""type":"session_detail""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::SessionDetail {
        session_id,
        lines: back_lines,
        prompt,
        work: back_work,
        started_at,
        worktrees,
        request_id,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(session_id, "s1");
    assert_eq!(back_lines, lines);
    assert_eq!(prompt, Some("Fix the build".to_string()));
    assert_eq!(back_work, work);
    assert_eq!(started_at, Some(dashboard_time(1)));
    assert_eq!(worktrees, vec!["D:/src/r1.wt/fix-tab".to_string()]);
    assert_eq!(request_id, Some("req-4".to_string()));

    let bare: DaemonMessage =
        serde_json::from_str(r#"{"type":"session_detail","session_id":"s1"}"#)
            .expect("a bare detail decodes");
    let DaemonMessage::SessionDetail {
        lines,
        prompt,
        work,
        request_id,
        ..
    } = bare
    else {
        panic!("decoded as another message");
    };
    assert_eq!(lines, Vec::<SummaryLine>::new());
    assert_eq!(prompt, None);
    assert_eq!(work, RecentWork::default());
    assert_eq!(request_id, None);
}

#[test]
fn a_session_detail_without_the_new_fields_still_reads() {
    let today = r#"{"type":"session_detail","session_id":"s1","lines":[],"prompt":"Fix the build","work":{"commits":[],"issues_done":[],"files":[],"files_total":0},"request_id":"req-4"}"#;
    let old: DaemonMessage = serde_json::from_str(today).expect("today's detail decodes");
    let DaemonMessage::SessionDetail {
        prompt,
        started_at,
        worktrees,
        request_id,
        ..
    } = old
    else {
        panic!("decoded as another message");
    };
    assert_eq!(prompt, Some("Fix the build".to_string()));
    assert_eq!(started_at, None, "no start from an older daemon");
    assert_eq!(
        worktrees,
        Vec::<String>::new(),
        "no worktrees from an older daemon"
    );
    assert_eq!(request_id, Some("req-4".to_string()));
}

#[test]
fn an_unknown_pull_request_state_decodes_as_unknown() {
    let state: PullRequestState =
        serde_json::from_str(r#""later""#).expect("an unknown state decodes");
    assert_eq!(state, PullRequestState::Unknown);
}

#[test]
fn an_unknown_pull_request_checks_decodes_as_unknown() {
    let checks: PullRequestChecks =
        serde_json::from_str(r#""later""#).expect("an unknown checks value decodes");
    assert_eq!(checks, PullRequestChecks::Unknown);
}

#[test]
fn activity_tracks_round_trip() {
    let segments = vec![
        ActivitySegment {
            repo: "rustling-tulip".to_string(),
            key: "session-s1".to_string(),
            kind: SegmentKind::Session,
            label: "RT-482".to_string(),
            activity: Some(SegmentActivity::Working),
            from: dashboard_time(0),
            to: Some(dashboard_time(5)),
        },
        ActivitySegment {
            repo: "rustling-tulip".to_string(),
            key: "hold-1".to_string(),
            kind: SegmentKind::Hold,
            label: "gate".to_string(),
            activity: None,
            from: dashboard_time(5),
            to: None,
        },
    ];
    let tracks = DaemonMessage::ActivityTracks {
        now: dashboard_time(6),
        hours: 8,
        segments: segments.clone(),
    };
    let json = serde_json::to_string(&tracks).expect("serialize");
    assert!(json.contains(r#""type":"activity_tracks""#), "{json}");
    let back: DaemonMessage = serde_json::from_str(&json).expect("round-trips");
    let DaemonMessage::ActivityTracks {
        now,
        hours,
        segments: back_segments,
    } = back
    else {
        panic!("decoded as another message: {json}");
    };
    assert_eq!(now, dashboard_time(6));
    assert_eq!(hours, 8);
    assert_eq!(back_segments, segments);
}

#[test]
fn an_unknown_segment_kind_and_activity_decode_as_unknown() {
    let kind: SegmentKind = serde_json::from_str(r#""later""#).expect("an unknown kind decodes");
    assert_eq!(kind, SegmentKind::Unknown);
    let activity: SegmentActivity =
        serde_json::from_str(r#""later""#).expect("an unknown activity decodes");
    assert_eq!(activity, SegmentActivity::Unknown);
}

#[test]
fn answer_prompt_round_trips_every_choice() {
    let option = serde_json::to_string(&PromptChoice::Option { index: 2 }).expect("serialize");
    assert_eq!(option, r#"{"kind":"option","index":2}"#);
    for choice in [
        PromptChoice::Option { index: 2 },
        PromptChoice::Allow,
        PromptChoice::AllowAlways,
        PromptChoice::Deny,
        PromptChoice::TypeSomething {
            text: "use mul".to_string(),
        },
        PromptChoice::DenyWithText {
            text: "use 6*8".to_string(),
        },
    ] {
        let answer = ClientMessage::AnswerPrompt {
            session_id: "s1".to_string(),
            since: dashboard_time(7),
            choice: choice.clone(),
            request_id: Some("req-5".to_string()),
        };
        let json = serde_json::to_string(&answer).expect("serialize");
        assert!(json.contains(r#""type":"answer_prompt""#), "{json}");
        let back: ClientMessage = serde_json::from_str(&json).expect("round-trips");
        let ClientMessage::AnswerPrompt {
            session_id,
            since,
            choice: back_choice,
            request_id,
        } = back
        else {
            panic!("decoded as another message: {json}");
        };
        assert_eq!(session_id, "s1");
        assert_eq!(since, dashboard_time(7));
        assert_eq!(back_choice, choice);
        assert_eq!(request_id, Some("req-5".to_string()));
    }
}

#[test]
fn a_typed_prompt_choice_carries_its_text() {
    let cases = [
        (
            PromptChoice::TypeSomething {
                text: "use mul".to_string(),
            },
            r#"{"kind":"type_something","text":"use mul"}"#,
        ),
        (
            PromptChoice::DenyWithText {
                text: "use 6*8".to_string(),
            },
            r#"{"kind":"deny_with_text","text":"use 6*8"}"#,
        ),
    ];
    for (choice, wire) in cases {
        let json = serde_json::to_string(&choice).expect("serialize");
        assert_eq!(json, wire);
        let back: PromptChoice = serde_json::from_str(wire).expect("decodes");
        assert_eq!(back, choice);
    }
}

#[test]
fn an_unknown_prompt_choice_decodes_as_unknown() {
    let choice: PromptChoice =
        serde_json::from_str(r#"{"kind":"later","text":"x"}"#).expect("an unknown choice decodes");
    assert_eq!(choice, PromptChoice::Unknown);
}
