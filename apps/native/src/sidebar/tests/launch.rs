//! Launch summaries, the last spawn config and the keyboard row focus.

use super::*;

fn spawn_config(target: SpawnTarget, mode: SessionMode) -> SpawnConfig {
    SpawnConfig {
        target,
        mode,
        dangerously_skip_permissions: false,
        agent: (mode != SessionMode::PlainShell).then(|| agent_selection("claude", &[])),
        extra_args: Vec::new(),
        extra_env: Vec::new(),
    }
}

/// A test-agent selection holding `options`.
fn test_selection(options: &[(&str, OptionValue)]) -> AgentSelection {
    AgentSelection {
        agent: AgentId("test-agent".to_owned()),
        options: options
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    }
}

fn single_target(branch: &str, base: Option<&str>, use_worktree: bool) -> SpawnTarget {
    SpawnTarget::Single {
        repo_id: "r1".to_owned(),
        branch_name: branch.to_owned(),
        base_branch: base.map(str::to_owned),
        use_worktree,
        checkout_strategy: None,
        worktree_reuse: protocol::WorktreeReusePolicy::default(),
        existing_worktree: None,
    }
}

#[test]
fn launch_summary_names_a_worktree_configs_parts() {
    let mut config = spawn_config(
        single_target("feat/x", Some("main"), true),
        SessionMode::Interactive,
    );
    config.agent = Some(agent_selection(
        "claude",
        &[
            (
                "permission_mode",
                OptionValue::Text("accept_edits".to_owned()),
            ),
            ("model", OptionValue::Text("opus".to_owned())),
        ],
    ));
    config.extra_env = vec![
        ("A".to_owned(), "1".to_owned()),
        ("B".to_owned(), "2".to_owned()),
    ];
    assert_eq!(
        launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
        Some("Claude · Interactive · new worktree from main · Accept edits · opus · 2 env")
    );
}

#[test]
fn launch_summary_counts_the_extra_args_after_the_env() {
    let mut config = spawn_config(
        single_target("feat/x", None, false),
        SessionMode::Interactive,
    );
    config.extra_env = vec![("A".to_owned(), "1".to_owned())];
    let summary = |config: &SpawnConfig| launch_summary(Some(config), &[claude_descriptor()]);
    assert_eq!(
        summary(&config).as_deref(),
        Some("Claude · Interactive · feat/x · 1 env"),
        "no arguments, no count"
    );
    config.extra_args = vec!["--debug".to_owned()];
    assert_eq!(
        summary(&config).as_deref(),
        Some("Claude · Interactive · feat/x · 1 env · 1 arg")
    );
    config.extra_args.push("a b".to_owned());
    assert_eq!(
        summary(&config).as_deref(),
        Some("Claude · Interactive · feat/x · 1 env · 2 args")
    );
}

#[test]
fn launch_summary_names_an_in_place_branch() {
    let config = spawn_config(
        single_target("feat/x", Some("main"), false),
        SessionMode::Interactive,
    );
    assert_eq!(
        launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
        Some("Claude · Interactive · feat/x"),
        "no base, model, authority or env is invented"
    );
}

#[test]
fn launch_summary_names_a_standalone_shell() {
    let config = spawn_config(
        SpawnTarget::Standalone {
            cwd: None,
            add_dirs: Vec::new(),
        },
        SessionMode::PlainShell,
    );
    assert_eq!(
        launch_summary(Some(&config), &[]).as_deref(),
        Some("Shell · standalone")
    );
}

#[test]
fn launch_summary_is_none_without_a_config() {
    assert_eq!(launch_summary(None, &[]), None);
}

#[test]
fn last_spawn_config_reads_the_repo_and_workspace_records() {
    let mut model = model_with(Vec::new());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Workspaces {
            workspaces: vec![workspace("w1", &["r1"])],
        },
    );
    let repo_config = spawn_config(
        single_target("feat/x", None, false),
        SessionMode::Interactive,
    );
    let mut launched = repo("r1", "D:\\r1");
    launched.last_spawn_config = Some(repo_config.clone());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![launched],
        },
    );

    assert_eq!(
        model.last_spawn_config(
            &crate::target::HostKey::Local,
            launch_last::Container::Repo("r1")
        ),
        Some(repo_config),
        "the repo's stored config"
    );
    assert_eq!(
        model.last_spawn_config(
            &crate::target::HostKey::Local,
            launch_last::Container::Repo("r9")
        ),
        None,
        "an unknown repo has none"
    );

    let mut workspace_config = spawn_config(
        SpawnTarget::Workspace {
            workspace_id: "w1".to_owned(),
            branch_name: "feat/x".to_owned(),
            base_branch: None,
            use_worktree: false,
            worktree_reuse: protocol::WorktreeReusePolicy::default(),
            existing_worktrees: Vec::new(),
        },
        SessionMode::Interactive,
    );
    workspace_config.agent = Some(agent_selection(
        "claude",
        &[("model", OptionValue::Text("sonnet".to_owned()))],
    ));
    let mut launched = workspace("w1", &["r1"]);
    launched.last_spawn_config = Some(workspace_config.clone());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Workspaces {
            workspaces: vec![launched],
        },
    );

    assert_eq!(
        model.last_spawn_config(
            &crate::target::HostKey::Local,
            launch_last::Container::Workspace("w1")
        ),
        Some(workspace_config),
        "the workspace's stored config"
    );
    assert_eq!(
        model.last_spawn_config(
            &crate::target::HostKey::Local,
            launch_last::Container::Workspace("w9")
        ),
        None,
        "an unknown workspace has none"
    );
}

#[test]
fn abandoned_count_counts_the_abandoned_sessions() {
    let mut model = model_with(vec![in_repo("a", "r1"), in_repo("b", "r1")]);
    assert_eq!(model.abandoned_count(), 0);
    let mut abandoned = in_repo("b", "r1");
    abandoned.is_abandoned = true;
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionUpdated {
            session: abandoned,
            request_id: None,
        },
    );
    assert_eq!(model.abandoned_count(), 1);
}

#[test]
fn row_focus_moves_and_clamps_at_the_ends() {
    let keys: Vec<String> = ["a", "b", "c"]
        .iter()
        .map(|key| (*key).to_owned())
        .collect();
    assert_eq!(move_row_focus(&keys, Some("b"), -1).as_deref(), Some("a"));
    assert_eq!(move_row_focus(&keys, Some("b"), 1).as_deref(), Some("c"));
    assert_eq!(
        move_row_focus(&keys, Some("a"), -1).as_deref(),
        Some("a"),
        "the top holds"
    );
    assert_eq!(
        move_row_focus(&keys, Some("c"), 1).as_deref(),
        Some("c"),
        "the bottom holds"
    );
    assert_eq!(
        move_row_focus(&keys, None, 1).as_deref(),
        Some("a"),
        "no current row starts at the first"
    );
    assert_eq!(
        move_row_focus(&keys, None, -1).as_deref(),
        Some("c"),
        "a backward move with no current row starts at the last"
    );
    assert_eq!(move_row_focus(&[], None, 1), None, "no rows, no focus");
}

#[test]
fn launch_summary_names_bypass_permissions_and_no_trusted_word() {
    let mut config = spawn_config(
        single_target("feat/x", Some("main"), false),
        SessionMode::Interactive,
    );
    config.agent = Some(agent_selection(
        "claude",
        &[(
            "permission_mode",
            OptionValue::Text("bypass_permissions".to_owned()),
        )],
    ));
    config.dangerously_skip_permissions = true;
    assert_eq!(
        launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
        Some("Claude · Interactive · feat/x · Bypass permissions")
    );
}

#[test]
fn launch_summary_names_the_approval_mode() {
    let mut config = spawn_config(
        single_target("feat/x", Some("main"), false),
        SessionMode::Interactive,
    );
    config.agent = Some(agent_selection(
        "claude",
        &[(
            "permission_mode",
            OptionValue::Text("accept_edits".to_owned()),
        )],
    ));
    assert_eq!(
        launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
        Some("Claude · Interactive · feat/x · Accept edits")
    );
}

#[test]
fn launch_summary_names_the_descriptor_label() {
    let mut config = spawn_config(
        single_target("feat/x", None, false),
        SessionMode::Interactive,
    );
    config.agent = Some(test_selection(&[]));
    assert_eq!(
        launch_summary(Some(&config), &[test_descriptor()]).as_deref(),
        Some("Test agent · Interactive · feat/x"),
        "the descriptor's label, not the agent id"
    );
}

#[test]
fn launch_summary_falls_back_to_the_agent_id() {
    let mut config = spawn_config(
        single_target("feat/x", None, false),
        SessionMode::Interactive,
    );
    config.agent = Some(test_selection(&[]));
    assert_eq!(
        launch_summary(Some(&config), &[]).as_deref(),
        Some("test-agent · Interactive · feat/x"),
        "no descriptor at hand: the id"
    );
}

#[test]
fn launch_summary_shows_the_provider_choice_label() {
    let mut config = spawn_config(
        single_target("feat/x", None, false),
        SessionMode::Interactive,
    );
    config.agent = Some(agent_selection(
        "claude",
        &[("provider", OptionValue::Text("deepseek".to_owned()))],
    ));
    assert_eq!(
        launch_summary(Some(&config), &[claude_descriptor()]).as_deref(),
        Some("Claude · Interactive · feat/x · DeepSeek"),
        "the descriptor's choice label, not the stored value"
    );
}

#[test]
fn launch_summary_lists_non_default_fields_in_descriptor_order() {
    let mut config = spawn_config(
        single_target("feat/x", None, false),
        SessionMode::Interactive,
    );
    config.agent = Some(test_selection(&[
        ("profile", OptionValue::Text("work".to_owned())),
        ("sandbox", OptionValue::Bool(true)),
        ("mode", OptionValue::Text("slow".to_owned())),
    ]));
    assert_eq!(
        launch_summary(Some(&config), &[test_descriptor()]).as_deref(),
        Some("Test agent · Interactive · feat/x · slow · sandbox · work"),
        "the descriptor's order: the choice, then the toggle, then the text"
    );
}
