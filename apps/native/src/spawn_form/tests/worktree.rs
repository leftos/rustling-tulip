//! New and existing worktrees, Open in, and when Spawn can go.

use super::*;

#[test]
fn worktree_off_shows_current_branch() {
    let mut main = repo("r1");
    main.default_branch = Some("main".to_owned());
    let mut form = open_repo(main);
    press(&mut form, &Control::UseWorktree);
    assert_eq!(form.branch(), "main", "the default before the refs arrive");
    form.on_message(
        &HostKey::Local,
        &branches("r1", Some("feature"), &["feature", "main"], &[]),
    );
    assert_eq!(form.branch(), "feature", "the branch checked out");
    assert_eq!(form.branch_placeholder(Instant::now()), "feature");
    let Outcome::Stay(sent) = press(&mut form, &Control::UseWorktree) else {
        panic!("the toggle keeps the dialog open");
    };
    assert_eq!(form.branch(), "", "back on: waits for a suggestion");
    assert!(
        sent.is_empty(),
        "the request sent on open is still on the way"
    );
}

#[test]
fn existing_worktree_pins_existing_worktree() {
    let mut form = open_repo(repo("r1"));
    let Outcome::Stay(sent) = press(&mut form, &Control::Mode(WorktreeMode::Existing)) else {
        panic!("the mode keeps the dialog open");
    };
    assert!(same(
        &sent,
        &[ClientMessage::ListWorktrees {
            repo_id: "r1".to_owned()
        }]
    ));
    assert_eq!(form.existing_placeholder(), "Loading…");
    assert!(!form.can_submit(), "nothing picked yet");
    form.on_message(
        &HostKey::Local,
        &DaemonMessage::Worktrees {
            repo_id: "r1".to_owned(),
            worktrees: vec![
                worktree("C:/wt/wt.old/r1", "", RootWorktreeStatus::Detached),
                worktree("C:/wt/x", "feat", RootWorktreeStatus::Stale),
            ],
        },
    );
    assert_eq!(form.existing_options().len(), 2);
    press(&mut form, &Control::Existing("C:/wt/wt.old/r1".to_owned()));
    assert_eq!(
        form.existing_note().as_deref(),
        Some("Runs in C:/wt/wt.old/r1")
    );
    let spawn = submission(form.submit(&mut BranchCache::default()));
    let SpawnTarget::Single {
        existing_worktree,
        branch_name,
        base_branch,
        use_worktree,
        ..
    } = spawn.request.target
    else {
        panic!("a single-repo spawn");
    };
    assert_eq!(existing_worktree.as_deref(), Some("C:/wt/wt.old/r1"));
    assert_eq!(
        branch_name, "r1",
        "a detached worktree is named after its directory"
    );
    assert_eq!(base_branch, None);
    assert!(use_worktree);
}

#[test]
fn active_existing_worktree_asks_before_sharing() {
    let mut form = open_repo(repo("r1"));
    press(&mut form, &Control::Mode(WorktreeMode::Existing));
    form.on_message(
        &HostKey::Local,
        &DaemonMessage::Worktrees {
            repo_id: "r1".to_owned(),
            worktrees: vec![worktree("C:/wt/x", "feat", RootWorktreeStatus::Active)],
        },
    );
    press(&mut form, &Control::Existing("C:/wt/x".to_owned()));
    assert!(form.existing_warning().is_some());
    let mut cache = BranchCache::default();
    assert!(matches!(form.submit(&mut cache), Outcome::ConfirmShare));
    assert_eq!(
        form.share_confirm(),
        Some(ShareButton::Cancel),
        "the safe button first"
    );
    assert!(matches!(
        form.answer_share(ShareButton::Cancel, &mut cache),
        Outcome::Stay(_)
    ));
    form.submit(&mut cache);
    let spawn = submission(form.answer_share(ShareButton::Launch, &mut cache));
    assert!(matches!(
        spawn.request.target,
        SpawnTarget::Single {
            existing_worktree: Some(_),
            ..
        }
    ));
}

#[test]
fn workspace_request_uses_one_branch_for_all_members() {
    let mut first = repo("r1");
    first.default_branch = Some("main".to_owned());
    let setup = Setup {
        repos: vec![first, repo("r2")],
        workspaces: vec![workspace("w1", &["r1", "r2"])],
        focused: None,
        tabs: tabs(Some("t1"), &[]),
        agents: agent_registry::descriptors(),
        agent_settings: BTreeMap::new(),
        lock: None,
        others: Vec::new(),
    };
    let (mut form, sent) = setup.open(&mut BranchCache::default());
    assert_eq!(form.target(), &Target::workspace(&HostKey::Local, "w1"));
    assert!(has(
        &sent,
        &ClientMessage::ListBranches {
            repo_id: "r1".to_owned()
        }
    ));
    assert!(has(
        &sent,
        &ClientMessage::FetchRepo {
            repo_id: "r2".to_owned()
        }
    ));
    form.on_message(
        &HostKey::Local,
        &branches("r1", Some("main"), &["main"], &["origin/main"]),
    );
    form.edit_branch("feature", &mut BranchCache::default());
    let spawn = submission(form.submit(&mut BranchCache::default()));
    assert_eq!(
        spawn.request.target,
        SpawnTarget::Workspace {
            workspace_id: "w1".to_owned(),
            branch_name: "feature".to_owned(),
            base_branch: Some("origin/main".to_owned()),
            use_worktree: true,
            worktree_reuse: WorktreeReusePolicy::default(),
            existing_worktrees: Vec::new(),
        }
    );
}

#[test]
fn workspace_existing_group_pins_its_members() {
    let setup = Setup {
        repos: vec![repo("r1"), repo("r2")],
        workspaces: vec![workspace("w1", &["r1", "r2"])],
        focused: None,
        tabs: tabs(None, &[]),
        agents: agent_registry::descriptors(),
        agent_settings: BTreeMap::new(),
        lock: None,
        others: Vec::new(),
    };
    let mut form = setup.open(&mut BranchCache::default()).0;
    let Outcome::Stay(sent) = press(&mut form, &Control::Mode(WorktreeMode::Existing)) else {
        panic!("stays open");
    };
    assert!(same(&sent, &[ClientMessage::InspectWorktreesRoot]));
    let entry = |workspace_id: &str, path: &str| -> RootWorktreeEntry {
        serde_json::from_value(json!({
            "path": format!("C:/wt/wt.{path}"), "anchor": "a", "branch_slug": path,
            "members": [], "status": { "kind": "stale" }, "session_id": null,
            "size_bytes": 2048, "last_modified_unix": 1000,
            "launch": { "kind": "workspace", "workspace_id": workspace_id, "branch": null,
                "members": [{ "repo_id": "r1", "path": format!("C:/wt/wt.{path}/r1") }] },
        }))
        .expect("root entry fixture")
    };
    form.on_message(
        &HostKey::Local,
        &DaemonMessage::WorktreesRootSnapshot {
            root: "C:/wt".to_owned(),
            is_override: false,
            entries: vec![entry("w1", "ours"), entry("w9", "theirs")],
        },
    );
    let options = form.existing_options();
    assert_eq!(options.len(), 1, "only this workspace's groups");
    assert_eq!(
        options[0].label(1000 + 7200),
        "ours — stale, 2.0 KB, 2h ago"
    );
    let key = options[0].key.clone();
    press(&mut form, &Control::Existing(key));
    assert_eq!(
        form.existing_note().as_deref(),
        Some("1 member bound; 1 to be created")
    );
    let spawn = submission(form.submit(&mut BranchCache::default()));
    let SpawnTarget::Workspace {
        branch_name,
        existing_worktrees,
        base_branch,
        ..
    } = spawn.request.target
    else {
        panic!("a workspace spawn");
    };
    assert_eq!(branch_name, "ours");
    assert_eq!(existing_worktrees.len(), 1);
    assert_eq!(base_branch, None);
    assert_eq!(spawn.open_in, OpenIn::NewTab, "no current tab to open in");
}

#[test]
fn worktree_default_message_only_when_changed() {
    let mut form = open_repo(repo("r1"));
    form.edit_branch("feature", &mut BranchCache::default());
    assert!(form.build_request().2.is_none(), "unchanged");
    press(&mut form, &Control::UseWorktree);
    assert!(same(
        &form.build_request().2.into_iter().collect::<Vec<_>>(),
        &[ClientMessage::SetRepoWorktreeDefault {
            repo_id: "r1".to_owned(),
            value: false,
        }]
    ));
}

#[test]
fn open_in_defaults_to_current_tab() {
    let mut setup = Setup::repos(vec![repo("r1")]);
    setup.tabs = tabs(Some("t1"), &["t2"]);
    let mut form = setup.open(&mut BranchCache::default()).0;
    form.edit_branch("b", &mut BranchCache::default());
    assert_eq!(form.open_in(), &OpenChoice::CurrentTab);
    assert_eq!(form.build_request().1, OpenIn::CurrentTab("t1".to_owned()));
    press(
        &mut form,
        &Control::OpenIn(OpenChoice::Tab("t2".to_owned())),
    );
    assert_eq!(form.build_request().1, OpenIn::Tab("t2".to_owned()));
    form.set_tabs(tabs(Some("t1"), &[]));
    assert_eq!(
        form.open_in(),
        &OpenChoice::CurrentTab,
        "a closed tab falls back"
    );
    form.set_tabs(tabs(None, &[]));
    assert_eq!(form.build_request().1, OpenIn::NewTab);
}

#[test]
fn submit_blocks_a_second_submit_and_empty_branch() {
    let mut form = open_repo(repo("r1"));
    let mut cache = BranchCache::default();
    assert!(
        matches!(form.submit(&mut cache), Outcome::Stay(_)),
        "no branch yet"
    );
    assert!(!form.controls().contains(&Control::Submit));
    let r1 = Target::repo(&HostKey::Local, "r1");
    form.on_suggestion(&r1, "wt/x");
    cache.insert(r1.clone(), "wt/x".to_owned());
    assert!(matches!(form.submit(&mut cache), Outcome::Spawn(_)));
    assert!(
        cache.get(&r1).is_none(),
        "a submit consumes the cached name"
    );
    assert!(matches!(form.submit(&mut cache), Outcome::Stay(_)), "once");
}

#[test]
fn registry_change_snaps_to_first_target() {
    let (mut form, _) =
        Setup::repos(vec![repo("r1"), repo("r2")]).open(&mut BranchCache::default());
    press(
        &mut form,
        &Control::Target(Target::repo(&HostKey::Local, "r2")),
    );
    let sent = form
        .set_registry(
            this_pc(vec![repo("r1")], Vec::new()),
            &mut BranchCache::default(),
            Instant::now(),
        )
        .expect("r1 is left");
    assert_eq!(form.target(), &Target::repo(&HostKey::Local, "r1"));
    assert!(has(
        &sent,
        &ClientMessage::ListBranches {
            repo_id: "r1".to_owned()
        }
    ));
    assert!(
        form.set_registry(
            this_pc(Vec::new(), Vec::new()),
            &mut BranchCache::default(),
            Instant::now()
        )
        .is_none()
    );
}
