//! The defaults the runtime, the options and the branch fields open on, and the
//! branch suggestion.

use super::*;

#[test]
fn runtime_defaults_to_last_spawn_then_last_agent_then_claude() {
    let mut from_config = repo("r1");
    from_config.last_spawn_config = Some(config("claude", "plain_shell"));
    from_config.last_agent = Some(claude_id());
    assert_eq!(open_repo(from_config).runtime(), Runtime::PlainShell);

    let mut from_agent = repo("r1");
    from_agent.last_agent = Some(claude_id());
    assert_eq!(open_repo(from_agent).runtime(), Runtime::Agent(claude_id()));
    assert_eq!(open_repo(repo("r1")).runtime(), Runtime::Agent(claude_id()));

    let mut shell = repo("r1");
    shell.last_spawn_config = Some(config("claude", "plain_shell"));
    assert_eq!(open_repo(shell).runtime(), Runtime::PlainShell);
    let mut headless = repo("r1");
    headless.last_spawn_config = Some(config("claude", "headless"));
    assert_eq!(
        open_repo(headless).runtime(),
        Runtime::Agent(claude_id()),
        "a stored headless config seeds an interactive agent"
    );
}

#[test]
fn touched_runtime_ignores_later_defaults() {
    let mut shell = repo("r2");
    shell.last_spawn_config = Some(config("claude", "plain_shell"));
    let mut shell_too = repo("r3");
    shell_too.last_spawn_config = Some(config("claude", "plain_shell"));
    let mut form = Setup::repos(vec![repo("r1"), shell, shell_too])
        .open(&mut BranchCache::default())
        .0;
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r2")),
    );
    assert_eq!(
        form.runtime(),
        Runtime::PlainShell,
        "the untouched run mode still follows r2"
    );
    press(&mut form, &Control::Runtime(Runtime::Agent(claude_id())));
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r3")),
    );
    assert_eq!(
        form.runtime(),
        Runtime::Agent(claude_id()),
        "both touched now"
    );
}

#[test]
fn open_prefills_the_permission_mode_from_settings() {
    let mut cache = BranchCache::default();
    let (form, _) = Setup::repos(vec![repo("r1")])
        .settings(claude_settings(&[("permission_mode", "plan")]))
        .open(&mut cache);
    assert_eq!(
        form.option_value("permission_mode"),
        Some(text("plan")),
        "the Settings value shows"
    );

    let (plain, _) = Setup::repos(vec![repo("r2")]).open(&mut cache);
    assert_eq!(
        plain.option_value("permission_mode"),
        Some(OptionValue::Null)
    );
}

#[test]
fn target_switch_keeps_user_choice_over_defaults() {
    let (mut form, _) =
        Setup::repos(vec![repo("r1"), repo("r2")]).open(&mut BranchCache::default());
    press(&mut form, &choice("permission_mode", "accept-edits"));
    assert_eq!(
        form.option_value("permission_mode"),
        Some(text("accept_edits"))
    );

    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r2")),
    );
    assert_eq!(
        form.option_value("permission_mode"),
        Some(text("accept_edits")),
        "the user's approval choice survives the switch"
    );
}

#[test]
fn prefill_overrides_spawn_defaults() {
    let mut shell = repo("r1");
    shell.last_spawn_config = Some(config("claude", "plain_shell"));
    let (mut form, _) = Setup::repos(vec![shell]).open(&mut BranchCache::default());
    assert_eq!(
        form.runtime(),
        Runtime::PlainShell,
        "the launch-last plain shell wins"
    );
    form.branch.value = "b".to_owned();
    let (request, _, _) = form.build_request();
    assert!(!request.dangerously_skip_permissions);
    assert_eq!(request.mode, SessionMode::PlainShell);
}

#[test]
fn unrelated_message_changes_nothing() {
    let mut form = open_repo(repo("r1"));
    let unrelated = [
        DaemonMessage::PtyOutput {
            session_id: "s1".to_owned(),
            data_b64: String::new(),
        },
        DaemonMessage::SessionUpdated {
            session: session_in(Some("r1"), None),
            request_id: None,
        },
        branches("other", Some("main"), &["main"], &[]),
        DaemonMessage::WorktreesRootSnapshot {
            root: "C:/wt".to_owned(),
            is_override: false,
            entries: Vec::new(),
        },
    ];
    for msg in &unrelated {
        assert!(
            form.on_message(&HostKey::Local, msg).is_none(),
            "{msg:?} is not the form's"
        );
    }
    assert!(
        form.on_message(&HostKey::Local, &branches("r1", None, &[], &[]))
            .is_some(),
        "its own repo's branches are"
    );
}

#[test]
fn use_worktree_seeded_from_repo_default() {
    let mut in_place = repo("r1");
    in_place.default_use_worktree = false;
    let (form, sent) = Setup::repos(vec![in_place]).open(&mut BranchCache::default());
    assert!(!form.use_worktree());
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ClientMessage::SuggestBranchName { .. })),
        "no suggestion for an in-place spawn"
    );
    assert!(open_repo(repo("r1")).use_worktree());
}

#[test]
fn base_branch_prefers_origin_default_until_edited() {
    let mut main = repo("r1");
    main.default_branch = Some("main".to_owned());
    let mut form = open_repo(main);
    assert_eq!(form.base(), "main");
    form.on_message(
        &HostKey::Local,
        &branches(
            "r1",
            Some("main"),
            &["main"],
            &["upstream/main", "origin/main"],
        ),
    );
    assert_eq!(form.base(), "origin/main");
    form.edit_base("dev");
    form.on_message(
        &HostKey::Local,
        &branches("r1", Some("main"), &["main"], &["origin/main", "origin/x"]),
    );
    assert_eq!(form.base(), "dev", "an edit sticks");
    assert_eq!(
        prefer_remote_base("main", &["upstream/main".to_owned()]),
        "upstream/main"
    );
    assert_eq!(prefer_remote_base("main", &[]), "main");
    assert_eq!(
        prefer_remote_base("main", &["origin/mainline".to_owned()]),
        "main"
    );
}

#[test]
fn suggestion_fills_branch_until_edited() {
    let mut cache = BranchCache::default();
    let setup = Setup::repos(vec![repo("r1")]);
    let (mut form, sent) = setup.open(&mut cache);
    assert!(has(
        &sent,
        &ClientMessage::SuggestBranchName {
            target: SuggestTarget::Repo {
                repo_id: "r1".to_owned()
            },
            request_id: None,
        }
    ));
    assert!(form.suggestion_pending(Instant::now()));
    let r1 = Target::repo(&HostKey::Local, "r1");
    form.on_suggestion(&r1, "wt/brave-fox");
    assert_eq!(form.branch(), "wt/brave-fox");
    assert!(!form.suggestion_pending(Instant::now()));

    cache.insert(r1.clone(), "wt/brave-fox".to_owned());
    let (reopened, sent) = setup.open(&mut cache);
    assert_eq!(reopened.branch(), "wt/brave-fox", "cached per target");
    assert!(
        !sent
            .iter()
            .any(|m| matches!(m, ClientMessage::SuggestBranchName { .. }))
    );

    form.edit_branch("mine", &mut cache);
    form.on_suggestion(&r1, "wt/late-owl");
    assert_eq!(form.branch(), "mine", "an edit stops the suggestions");
    assert!(cache.get(&r1).is_none(), "an edit drops the cached name");

    let Outcome::Stay(sent) = press(&mut form, &Control::Random) else {
        panic!("Random keeps the dialog open");
    };
    assert_eq!(sent.len(), 1, "Random asks again: {sent:?}");
    assert_eq!(form.branch(), "mine", "kept until the reply");
    form.on_suggestion(&r1, "wt/new-name");
    assert_eq!(form.branch(), "wt/new-name");
}

#[test]
fn suggestion_gives_up_after_ten_seconds() {
    let start = Instant::now();
    let (mut form, _) = SpawnForm::open(
        FormInputs {
            hosts: vec![this_pc(vec![repo("r1")], Vec::new())],
            focused: None,
            tabs: TabChoices::default(),
            lock: None,
            preselected: None,
        },
        &mut BranchCache::default(),
        start,
    )
    .expect("a form");
    assert!(form.suggestion_pending(start + Duration::from_secs(9)));
    assert_eq!(form.branch_placeholder(start), "Picking a branch name…");
    let later = start + SUGGESTION_TIMEOUT;
    assert!(!form.suggestion_pending(later));
    assert_eq!(form.branch_placeholder(later), "Type a branch name");
    assert!(
        form.request_suggestion(false, later).is_some(),
        "a new request may go once the wait is over"
    );
}
