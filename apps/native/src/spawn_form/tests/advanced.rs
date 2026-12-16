//! The Advanced section across runtime switches, and worktree labels.

use super::*;

#[test]
fn runtime_switch_keeps_advanced_values() {
    let mut form = ready_form();
    press(&mut form, &Control::AdvancedToggle);
    form.edit_option_text("model", "m");
    press(&mut form, &choice("permission_mode", "plan"));
    press(&mut form, &Control::EnvAdd);
    form.edit_env_key(0, "A");
    form.edit_env_value(0, "1");
    press(&mut form, &Control::Runtime(Runtime::PlainShell));

    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    let request = request_of(&form);
    assert_eq!(model_of(&request).as_deref(), Some("m"));
    assert_eq!(mode_of(&request).as_deref(), Some("plan"));
    assert_eq!(request.extra_env, env(&[("A", "1")]));
}

#[test]
fn advanced_collapsed_controls_leave_focus_ring() {
    let mut form = ready_form();
    assert!(!form.advanced_open(), "collapsed on open");
    let collapsed = form.controls();
    assert!(collapsed.contains(&Control::AdvancedToggle));
    assert!(!collapsed.iter().any(|c| matches!(
        c,
        Control::FieldText(_)
            | Control::FieldSuggestion { .. }
            | Control::FieldChoice { .. }
            | Control::EnvAdd
    ) && !matches!(c, Control::FieldChoice { field, .. } if field == "provider")));
    press(&mut form, &Control::AdvancedToggle);
    assert!(form.advanced_open());
    let ring = form.controls();
    let at = ring
        .iter()
        .position(|c| *c == Control::AdvancedToggle)
        .expect("the toggle");
    assert_eq!(
        ring[at..],
        [
            Control::AdvancedToggle,
            choice("permission_mode", "cli-default"),
            choice("permission_mode", "default"),
            choice("permission_mode", "accept-edits"),
            choice("permission_mode", "bypass-permissions"),
            choice("permission_mode", "plan"),
            Control::FieldText("model".to_owned()),
            Control::FieldSuggestion {
                field: "model".to_owned(),
                value: "fable".to_owned(),
            },
            Control::FieldSuggestion {
                field: "model".to_owned(),
                value: "opus".to_owned(),
            },
            Control::FieldSuggestion {
                field: "model".to_owned(),
                value: "sonnet".to_owned(),
            },
            Control::FieldSuggestion {
                field: "model".to_owned(),
                value: "haiku".to_owned(),
            },
            choice("effort", "cli-default"),
            choice("effort", "low"),
            choice("effort", "medium"),
            choice("effort", "high"),
            choice("effort", "xhigh"),
            choice("effort", "max"),
            Control::Args,
            Control::EnvAdd,
            Control::Cancel,
            Control::Submit,
        ]
    );
    press(&mut form, &Control::EnvAdd);
    assert_eq!(form.focused(), Control::EnvKey(0), "the new row's key");
    assert!(form.controls().contains(&Control::EnvRemove(0)));
    press(&mut form, &Control::AdvancedToggle);
    assert!(!form.controls().contains(&Control::EnvKey(0)));
    assert_eq!(form.env_rows().len(), 1, "collapsing keeps the rows");
}

#[test]
fn branch_label_from_new_layout_group_path() {
    assert_eq!(
        branch_from_group_path("C:\\wt\\wt.brave-fox\\shop"),
        "brave-fox"
    );
    assert_eq!(
        branch_from_group_path("/wt/wt.feature-login/app/"),
        "feature-login"
    );
    assert_eq!(branch_from_group_path("C:\\wt\\wt.old\\"), "old");
    assert_eq!(branch_from_group_path("C:\\elsewhere\\repo"), "repo");

    let mut form = open_repo(repo("r1"));
    press(&mut form, &Control::Mode(WorktreeMode::Existing));
    let mut grouped = worktree("C:/wt/wt.feat/r1", "", RootWorktreeStatus::Detached);
    grouped.group_path = Some("C:/wt/wt.feat/r1".to_owned());
    form.on_message(
        &HostKey::Local,
        &DaemonMessage::Worktrees {
            repo_id: "r1".to_owned(),
            worktrees: vec![grouped],
        },
    );
    press(&mut form, &Control::Existing("C:/wt/wt.feat/r1".to_owned()));
    let spawn = submission(form.submit(&mut BranchCache::default()));
    let SpawnTarget::Single { branch_name, .. } = spawn.request.target else {
        panic!("a single-repo spawn");
    };
    assert_eq!(
        branch_name, "feat",
        "an unnamed worktree in a group folder takes its wt.<branch> folder's name"
    );
}

#[test]
fn labels_follow_the_tauri_wording() {
    assert_eq!(
        branch_from_worktree_path("C:\\wt\\wt.brave-fox\\"),
        "brave-fox"
    );
    assert_eq!(branch_from_worktree_path(""), "worktree");
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(1536), "1.5 KB");
    assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.00 GB");
    assert_eq!(human_relative_time(100, 90), "just now");
    assert_eq!(human_relative_time(90_000, 0), "1d ago");
    let form = Setup {
        repos: vec![repo("r1")],
        workspaces: vec![workspace("w1", &["r1", "r2"])],
        focused: None,
        tabs: TabChoices::default(),
        agents: agent_registry::descriptors(),
        agent_settings: BTreeMap::new(),
        lock: None,
        others: Vec::new(),
    }
    .open(&mut BranchCache::default())
    .0;
    assert_eq!(
        form.target_label(&Target::repo(&HostKey::Local, "r1")),
        "[REPO]  r1"
    );
    assert_eq!(
        form.target_label(&Target::workspace(&HostKey::Local, "w1")),
        "[WS]    w1 (2 repos)"
    );
}
