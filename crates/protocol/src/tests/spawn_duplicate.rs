//! Tests of spawn requests, cloning and duplicating a session, and replay.

use super::super::*;
use super::support::{claude_id, deepseek_selection, option_values, text};

/// An interactive Claude spawn request on `DeepSeek`.
fn claude_spawn_request() -> SpawnRequest {
    SpawnRequest {
        label: None,
        target: SpawnTarget::Single {
            repo_id: "r1".to_string(),
            branch_name: "main".to_string(),
            base_branch: None,
            use_worktree: false,
            checkout_strategy: None,
            worktree_reuse: WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        },
        mode: SessionMode::Interactive,
        initial_prompt: None,
        dangerously_skip_permissions: false,
        agent: Some(deepseek_selection()),
        extra_env: vec![],
        extra_args: Vec::new(),
        secret_env_keys: Vec::new(),
        prompt_injector: None,
        request_id: None,
        resume_conversation: None,
    }
}

#[test]
fn clone_and_duplicate_keep_the_agent_selection() {
    let req = SpawnRequest {
        extra_args: vec!["--debug".to_string()],
        ..claude_spawn_request()
    };
    let config = SpawnConfig::from_request(&req);
    assert_eq!(config.agent, Some(deepseek_selection()));
    assert_eq!(config.extra_args, req.extra_args, "the capture keeps them");
    assert_eq!(config.to_clone_request().agent, Some(deepseek_selection()));
    assert_eq!(config.to_clone_request().extra_args, req.extra_args);
    assert_eq!(
        config
            .to_duplicate_request(Some("wt/brave-lynx".to_string()))
            .agent,
        Some(deepseek_selection())
    );
}

#[test]
fn a_captured_config_drops_the_one_shot_answers() {
    let mut req = claude_spawn_request();
    let SpawnTarget::Single {
        checkout_strategy,
        worktree_reuse,
        ..
    } = &mut req.target
    else {
        panic!("expected a single target");
    };
    *checkout_strategy = Some(CheckoutStrategy::Carry);
    *worktree_reuse = WorktreeReusePolicy::RecreateFromBase;

    let config = SpawnConfig::from_request(&req);
    let SpawnTarget::Single {
        checkout_strategy,
        worktree_reuse,
        ..
    } = &config.target
    else {
        panic!("expected a single target");
    };
    assert_eq!(
        *checkout_strategy, None,
        "the confirmed checkout is one launch's answer"
    );
    assert_eq!(
        *worktree_reuse,
        WorktreeReusePolicy::Reuse,
        "and so is the collision policy"
    );
}

fn duplicate_source_config(target: SpawnTarget) -> SpawnConfig {
    SpawnConfig {
        target,
        mode: SessionMode::PlainShell,
        dangerously_skip_permissions: true,
        agent: Some(AgentSelection {
            agent: claude_id(),
            options: option_values(&[("model", text("sonnet-4"))]),
        }),
        extra_env: vec![("RT_TEST".to_string(), "1".to_string())],
        extra_args: vec!["--debug".to_string(), "a b".to_string()],
    }
}

fn single_target(branch: &str, use_worktree: bool) -> SpawnTarget {
    SpawnTarget::Single {
        repo_id: "r1".to_string(),
        branch_name: branch.to_string(),
        base_branch: Some("main".to_string()),
        use_worktree,
        checkout_strategy: None,
        worktree_reuse: WorktreeReusePolicy::Reuse,
        existing_worktree: None,
    }
}

/// A worktree single target bound to an existing directory — the shape a
/// session launched into a worktree by path persists.
fn pinned_single_target(branch: &str, pin: &str) -> SpawnTarget {
    SpawnTarget::Single {
        repo_id: "r1".to_string(),
        branch_name: branch.to_string(),
        base_branch: Some("main".to_string()),
        use_worktree: true,
        checkout_strategy: None,
        worktree_reuse: WorktreeReusePolicy::Reuse,
        existing_worktree: Some(pin.to_string()),
    }
}

#[test]
fn duplicate_request_renames_a_worktree_single() {
    let config = duplicate_source_config(single_target("wt/sleepy-otter", true));
    let req = config.to_duplicate_request(Some("wt/brave-lynx".to_string()));

    match req.target {
        SpawnTarget::Single {
            ref branch_name,
            worktree_reuse,
            use_worktree,
            ..
        } => {
            assert_eq!(branch_name, "wt/brave-lynx");
            assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
            assert!(use_worktree);
        }
        other => panic!("expected a single target, got {other:?}"),
    }
    // Everything that isn't the branch or the collision policy is the
    // verbatim clone.
    assert_eq!(req.mode, config.mode);
    assert_eq!(req.agent, config.agent);
    assert_eq!(req.extra_env, config.extra_env);
    assert_eq!(req.extra_args, config.extra_args);
    assert!(req.dangerously_skip_permissions);
    assert_eq!(req.label, None);
    assert_eq!(req.initial_prompt, None);
    assert_eq!(
        config.target.suggest_target(),
        Some(SuggestTarget::Repo {
            repo_id: "r1".to_string()
        })
    );
}

#[test]
fn duplicate_request_renames_a_worktree_workspace() {
    let config = duplicate_source_config(SpawnTarget::Workspace {
        workspace_id: "ws1".to_string(),
        branch_name: "wt/sleepy-otter".to_string(),
        base_branch: None,
        use_worktree: true,
        worktree_reuse: WorktreeReusePolicy::Reuse,
        existing_worktrees: Vec::new(),
    });
    let req = config.to_duplicate_request(Some("wt/kind-gecko".to_string()));

    match req.target {
        SpawnTarget::Workspace {
            ref branch_name,
            worktree_reuse,
            ..
        } => {
            assert_eq!(branch_name, "wt/kind-gecko");
            assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
        }
        other => panic!("expected a workspace target, got {other:?}"),
    }
    assert_eq!(
        config.target.suggest_target(),
        Some(SuggestTarget::Workspace {
            workspace_id: "ws1".to_string()
        })
    );
}

#[test]
fn duplicate_request_keeps_an_in_place_branch() {
    let config = duplicate_source_config(single_target("main", false));
    let req = config.to_duplicate_request(Some("wt/witty-hawk".to_string()));

    match req.target {
        SpawnTarget::Single {
            ref branch_name,
            worktree_reuse,
            use_worktree,
            ..
        } => {
            assert_eq!(
                branch_name, "main",
                "an in-place duplicate stays on its branch"
            );
            assert_eq!(worktree_reuse, WorktreeReusePolicy::Reuse);
            assert!(!use_worktree);
        }
        other => panic!("expected a single target, got {other:?}"),
    }
    assert_eq!(
        req.target, config.target,
        "an in-place duplicate clones its target verbatim"
    );
}

#[test]
fn duplicate_request_leaves_a_standalone_shell_alone() {
    let config = duplicate_source_config(SpawnTarget::Standalone {
        cwd: Some("X:/scratch".to_string()),
        add_dirs: Vec::new(),
    });
    let req = config.to_duplicate_request(Some("wt/quick-fox".to_string()));

    assert_eq!(req.target, config.target);
    assert_eq!(req, config.to_clone_request());
    assert_eq!(config.target.suggest_target(), None);
}

#[test]
fn duplicate_request_without_a_fresh_name_is_the_plain_clone() {
    let config = duplicate_source_config(pinned_single_target(
        "wt/sleepy-otter",
        "X:/worktrees/pinned-otter",
    ));
    let req = config.to_duplicate_request(None);

    match req.target {
        SpawnTarget::Single {
            ref branch_name,
            worktree_reuse,
            ref existing_worktree,
            ..
        } => {
            assert_eq!(branch_name, "wt/sleepy-otter");
            assert_eq!(worktree_reuse, WorktreeReusePolicy::Reuse);
            assert_eq!(
                existing_worktree.as_deref(),
                Some("X:/worktrees/pinned-otter"),
                "no fresh name means no substitution: resume replays the pin"
            );
        }
        other => panic!("expected a single target, got {other:?}"),
    }
    assert_eq!(req, config.to_clone_request());
}

#[test]
fn duplicate_request_drops_a_single_pin() {
    let config = duplicate_source_config(pinned_single_target(
        "wt/sleepy-otter",
        "X:/worktrees/pinned-otter",
    ));
    match &config.target {
        SpawnTarget::Single {
            existing_worktree, ..
        } => assert!(existing_worktree.is_some(), "the source is pinned"),
        other => panic!("expected a single target, got {other:?}"),
    }

    let req = config.to_duplicate_request(Some("wt/brave-lynx".to_string()));

    match req.target {
        SpawnTarget::Single {
            ref branch_name,
            worktree_reuse,
            ref existing_worktree,
            ..
        } => {
            assert_eq!(branch_name, "wt/brave-lynx");
            assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
            assert_eq!(
                existing_worktree.as_deref(),
                None,
                "a duplicate never runs in the source's pinned directory"
            );
        }
        other => panic!("expected a single target, got {other:?}"),
    }
}

#[test]
fn duplicate_request_drops_workspace_pins() {
    let config = duplicate_source_config(SpawnTarget::Workspace {
        workspace_id: "ws1".to_string(),
        branch_name: "wt/sleepy-otter".to_string(),
        base_branch: None,
        use_worktree: true,
        worktree_reuse: WorktreeReusePolicy::Reuse,
        existing_worktrees: vec![
            PinnedMemberWorktree {
                repo_id: "r1".to_string(),
                path: "X:/worktrees/pinned-otter/r1".to_string(),
            },
            PinnedMemberWorktree {
                repo_id: "r2".to_string(),
                path: "X:/worktrees/pinned-otter/r2".to_string(),
            },
        ],
    });
    match &config.target {
        SpawnTarget::Workspace {
            existing_worktrees, ..
        } => assert_eq!(existing_worktrees.len(), 2, "the source is pinned"),
        other => panic!("expected a workspace target, got {other:?}"),
    }

    let req = config.to_duplicate_request(Some("wt/kind-gecko".to_string()));

    match req.target {
        SpawnTarget::Workspace {
            ref branch_name,
            worktree_reuse,
            ref existing_worktrees,
            ..
        } => {
            assert_eq!(branch_name, "wt/kind-gecko");
            assert_eq!(worktree_reuse, WorktreeReusePolicy::RefuseLeftover);
            assert_eq!(
                existing_worktrees,
                &Vec::new(),
                "every member of a duplicate gets its own directory"
            );
        }
        other => panic!("expected a workspace target, got {other:?}"),
    }
}

#[test]
fn a_duplicate_of_a_stored_carry_config_asks_about_the_checkout_again() {
    for stored in [CheckoutStrategy::Carry, CheckoutStrategy::Stash] {
        let mut config = duplicate_source_config(single_target("main", false));
        let SpawnTarget::Single {
            checkout_strategy, ..
        } = &mut config.target
        else {
            panic!("expected a single target");
        };
        *checkout_strategy = Some(stored);

        let req = config.to_duplicate_request(None);

        match req.target {
            SpawnTarget::Single {
                checkout_strategy, ..
            } => assert_eq!(
                checkout_strategy, None,
                "a {stored:?} answer stored by an older build is for one launch"
            ),
            other => panic!("expected a single target, got {other:?}"),
        }
    }
}

#[test]
fn a_duplicate_of_a_stored_recreate_config_reuses() {
    let mut config = duplicate_source_config(single_target("wt/sleepy-otter", true));
    let SpawnTarget::Single { worktree_reuse, .. } = &mut config.target else {
        panic!("expected a single target");
    };
    *worktree_reuse = WorktreeReusePolicy::RecreateFromBase;
    match config.to_duplicate_request(None).target {
        SpawnTarget::Single { worktree_reuse, .. } => assert_eq!(
            worktree_reuse,
            WorktreeReusePolicy::Reuse,
            "a stored collision answer is not a duplicate's to replay"
        ),
        other => panic!("expected a single target, got {other:?}"),
    }

    let config = duplicate_source_config(SpawnTarget::Workspace {
        workspace_id: "ws1".to_string(),
        branch_name: "wt/sleepy-otter".to_string(),
        base_branch: None,
        use_worktree: true,
        worktree_reuse: WorktreeReusePolicy::RecreateFromBase,
        existing_worktrees: Vec::new(),
    });
    match config.to_duplicate_request(None).target {
        SpawnTarget::Workspace { worktree_reuse, .. } => {
            assert_eq!(worktree_reuse, WorktreeReusePolicy::Reuse);
        }
        other => panic!("expected a workspace target, got {other:?}"),
    }
    match &config.target {
        SpawnTarget::Workspace { worktree_reuse, .. } => assert_eq!(
            *worktree_reuse,
            WorktreeReusePolicy::RecreateFromBase,
            "the stored config itself still holds the answer it was saved with"
        ),
        other => panic!("expected a workspace target, got {other:?}"),
    }
}

/// A registered repo `id` whose folder is a git repository, or a plain
/// folder when `is_git` is false.
fn replay_repo(id: &str, is_git: bool) -> RepoEntry {
    RepoEntry {
        id: id.to_string(),
        name: id.to_string(),
        path: format!("X:/dev/{id}"),
        default_branch: None,
        default_use_worktree: true,
        is_git,
        appearance: AppearanceOverrides::default(),
        last_agent: None,
        last_spawn_config: None,
    }
}

#[test]
fn a_worktree_replay_takes_the_fresh_branch() {
    let config = duplicate_source_config(single_target("wt/sleepy-otter", true));
    let req = config.to_replay_request(&[replay_repo("r1", true)], Some("b2".to_string()));
    assert_eq!(req.extra_args, config.extra_args, "a replay keeps them");
    match req.target {
        SpawnTarget::Single {
            branch_name,
            use_worktree,
            ..
        } => {
            assert_eq!(branch_name, "b2");
            assert!(use_worktree);
        }
        other => panic!("expected a single target, got {other:?}"),
    }
}

#[test]
fn a_replay_of_a_plain_folder_runs_in_place() {
    let config = duplicate_source_config(pinned_single_target("wt/sleepy-otter", "wt/pin"));
    let req = config.to_replay_request(&[replay_repo("r1", false)], None);
    match req.target {
        SpawnTarget::Single {
            branch_name,
            base_branch,
            use_worktree,
            existing_worktree,
            ..
        } => {
            assert_eq!(branch_name, "");
            assert_eq!(base_branch, None);
            assert!(!use_worktree);
            assert_eq!(existing_worktree, None);
        }
        other => panic!("expected a single target, got {other:?}"),
    }
}

#[test]
fn an_in_place_replay_asks_no_branch_name() {
    let config = duplicate_source_config(single_target("main", false));
    assert_eq!(
        config.replay_suggest_target(&[replay_repo("r1", true)]),
        None,
        "an in-place launch runs on the branch it was saved with"
    );
}

#[test]
fn a_worktree_replay_of_a_workspace_asks_about_it() {
    let config = duplicate_source_config(SpawnTarget::Workspace {
        workspace_id: "ws1".to_string(),
        branch_name: "wt/sleepy-otter".to_string(),
        base_branch: None,
        use_worktree: true,
        worktree_reuse: WorktreeReusePolicy::Reuse,
        existing_worktrees: Vec::new(),
    });
    assert_eq!(
        config.replay_suggest_target(&[]),
        Some(SuggestTarget::Workspace {
            workspace_id: "ws1".to_string(),
        })
    );
}

#[test]
fn a_worktree_replay_of_a_plain_folder_asks_no_branch_name() {
    let config = duplicate_source_config(single_target("wt/sleepy-otter", true));
    assert_eq!(
        config.replay_suggest_target(&[replay_repo("r1", false)]),
        None,
        "a plain folder runs in place whatever the stored config says"
    );
}
