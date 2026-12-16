//! The repo sort, the phone order, the active filter and sublines.

use super::*;

#[test]
fn repo_sort_round_trips_and_loads_needs_you_when_missing_or_unknown() {
    let dir = TestDir::new("repo-sort");
    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(model.repo_sort(), RepoSort::NeedsYou, "the default");
    for (sort, saved) in [
        (RepoSort::Manual, "manual"),
        (RepoSort::Active, "active"),
        (RepoSort::NeedsYou, "needs_you"),
    ] {
        assert!(model.set_repo_sort(sort), "{saved}");
        assert!(!model.set_repo_sort(sort), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["general"]["repo_sort"], saved);
        assert_eq!(load_ui_state(&dir.0).general.repo_sort, sort);
    }

    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "general": { "copy_on_select": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).general.repo_sort,
            RepoSort::NeedsYou,
            "{older}"
        );
    }

    let unknown = r#"{ "general": { "copy_on_select": false, "repo_sort": "newest" } }"#;
    std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.general.repo_sort, RepoSort::NeedsYou);
    assert!(
        !loaded.general.copy_on_select,
        "the rest of the group loads"
    );
}

#[test]
fn phone_order_round_trips_and_loads_manual_when_missing_or_unknown() {
    let dir = TestDir::new("phone-order");
    // A file from before the order was saved has no `phone_order`.
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "sidebar_collapsed": true, "saved_hosts": [] }"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.phone_order, PhoneOrder::Manual, "a file without it");
    assert!(loaded.sidebar_collapsed, "the rest loads");

    std::fs::write(dir.0.join(UI_FILE), r#"{ "phone_order": "by_colour" }"#).expect("write");
    assert_eq!(
        load_ui_state(&dir.0).phone_order,
        PhoneOrder::Manual,
        "an unknown value"
    );

    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(
        model.ui_state().phone_order,
        PhoneOrder::Manual,
        "the default"
    );
    for (order, saved) in [
        (PhoneOrder::Alphabetical, "alphabetical"),
        (PhoneOrder::DesktopTabs, "desktop_tabs"),
        (PhoneOrder::Manual, "manual"),
    ] {
        model.set_phone_order(order);
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["phone_order"], saved);
        assert_eq!(load_ui_state(&dir.0).phone_order, order, "{saved}");
    }
}

#[test]
fn a_v0_18_needs_you_first_order_loads_as_manual_with_the_switch_on() {
    let dir = TestDir::new("needs-you-v018");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "phone_order": "needs_you_first" }"#,
    )
    .expect("write");

    let loaded = load_ui_state(&dir.0);

    assert_eq!(
        loaded.phone_order,
        PhoneOrder::Manual,
        "the order is Manual"
    );
    assert!(
        loaded.phone_needs_you_first,
        "the old order is the switch now"
    );
}

#[test]
fn an_explicit_needs_you_switch_wins_over_the_old_order() {
    let dir = TestDir::new("needs-you-explicit");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "phone_order": "needs_you_first", "phone_needs_you_first": false }"#,
    )
    .expect("write");

    let loaded = load_ui_state(&dir.0);

    assert_eq!(loaded.phone_order, PhoneOrder::Manual);
    assert!(!loaded.phone_needs_you_first, "the saved switch wins");
}

#[test]
fn the_needs_you_switch_round_trips() {
    let dir = TestDir::new("needs-you-round-trip");
    let mut model = SidebarModel::new(UiState::default());
    assert!(
        !model.ui_state().phone_needs_you_first,
        "off unless saved on"
    );

    model.set_phone_needs_you_first(true);
    save_ui_state(&dir.0, model.ui_state()).expect("save");

    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    assert!(
        text.contains(r#""phone_needs_you_first": true"#),
        "saved on: {text}"
    );
    assert!(
        !text.contains(r#""needs_you_first""#),
        "no order is named that: {text}"
    );
    assert!(load_ui_state(&dir.0).phone_needs_you_first, "and loads on");
}

#[test]
fn an_older_file_loads_the_list_shown() {
    let dir = TestDir::new("list-collapsed-old");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "phone_needs_you_first": true }"#).expect("write");

    let loaded = load_ui_state(&dir.0);

    assert!(
        !loaded.phone_list_collapsed,
        "a file without it shows the list"
    );
}

#[test]
fn the_list_collapsed_switch_round_trips() {
    let dir = TestDir::new("list-collapsed-round-trip");
    let mut model = SidebarModel::new(UiState::default());
    assert!(
        !model.ui_state().phone_list_collapsed,
        "off unless saved on"
    );

    model.set_phone_list_collapsed(true);
    save_ui_state(&dir.0, model.ui_state()).expect("save");

    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    assert!(
        text.contains(r#""phone_list_collapsed": true"#),
        "saved on: {text}"
    );
    assert!(load_ui_state(&dir.0).phone_list_collapsed, "and loads on");
}

#[test]
fn a_salvaged_v0_18_file_keeps_the_switch_and_the_order() {
    let dir = TestDir::new("needs-you-salvage");
    std::fs::write(
        dir.0.join(UI_FILE),
        json!({ "phone_order": "needs_you_first", "sidebar_width": "wide" }).to_string(),
    )
    .expect("write");

    let loaded = load_ui_state(&dir.0);

    assert_eq!(loaded.phone_order, PhoneOrder::Manual);
    assert!(
        loaded.phone_needs_you_first,
        "the migration runs before the salvage"
    );
    assert_eq!(kept_ui_copies(&dir).len(), 1, "the file was salvaged");
}

#[test]
fn repo_filter_round_trips_and_loads_all_when_missing_or_unknown() {
    let dir = TestDir::new("repo-filter");
    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(model.repo_filter(), RepoFilter::All, "the default");
    assert!(model.set_repo_filter(RepoFilter::Active));
    assert!(!model.set_repo_filter(RepoFilter::Active), "unchanged");
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(written["repo_filter"], "active");
    assert_eq!(load_ui_state(&dir.0).repo_filter, RepoFilter::Active);

    assert!(model.set_repo_filter(RepoFilter::All), "back to every row");
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(written["repo_filter"], "all");

    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "repo_filter": "pinned", "sidebar_collapsed": true }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(loaded.repo_filter, RepoFilter::All, "{older}");
        assert!(
            loaded.sidebar_collapsed,
            "{older} keeps the rest of the file"
        );
    }
}

#[test]
fn active_filter_leaves_out_the_repos_and_workspaces_with_no_live_session() {
    let mut model = SidebarModel::new(UiState::default());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Workspaces {
            workspaces: vec![workspace("w1", &["r3"]), workspace("w2", &[])],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![
                in_repo("busy", "r1"),
                shell("sh", None, SessionKind::Standalone),
            ],
        },
    );

    let shown = model.display_containers();
    let mut all = keys(&shown);
    all.sort_unstable();
    assert_eq!(
        all,
        ["repo:r1", "repo:r2", "standalone:sh", "ws:w1", "ws:w2"],
        "All leaves every row in"
    );

    assert!(model.set_repo_filter(RepoFilter::Active));
    assert_eq!(
        keys(&model.display_containers()),
        ["repo:r1", "standalone:sh"],
        "the repo a live session works in stays, and so does the shell"
    );
}

#[test]
fn active_filter_note_waits_for_the_registry_and_never_shows_in_the_tabs_view() {
    let mut model = SidebarModel::new(UiState::default());
    assert!(model.set_repo_filter(RepoFilter::Active));
    assert!(
        !model.active_filter_empty(&model.display_containers()),
        "before the daemon's registry arrives the view shows what All shows"
    );

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:/src/r1")],
        },
    );
    let shown = model.display_containers();
    assert!(
        model.active_filter_empty(&shown),
        "no live session leaves the note"
    );

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("busy", "r1")],
        },
    );
    let shown = model.display_containers();
    assert!(!model.active_filter_empty(&shown), "the repo shows");

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: Vec::new(),
        },
    );
    let shown = model.display_containers();
    assert!(model.active_filter_empty(&shown));
    assert!(model.set_sidebar_view(SidebarView::Tabs));
    assert!(
        !model.active_filter_empty(&shown),
        "the note is the repos view's"
    );
}

#[test]
fn active_filter_keeps_a_row_the_needs_you_list_shows() {
    let mut model = SidebarModel::new(UiState::default());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")],
        },
    );
    let mut failed = in_repo("failed", "r2");
    failed.status = SessionStatus::Error;
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![failed],
        },
    );
    flag(&mut model, "failed");
    assert!(model.set_repo_filter(RepoFilter::Active));

    assert_eq!(
        keys(&model.display_containers()),
        ["repo:r2"],
        "the ended session needing the owner keeps its row"
    );
}

#[test]
fn a_repo_is_active_when_a_live_session_names_it_or_works_under_it() {
    let repos = vec![
        repo("r1", "D:/src/r1"),
        repo("r2", "D:/src/r2"),
        repo("r3", "D:/src/r3"),
        repo("r4", "D:/src/r4"),
        repo("r5", "D:/src/r5"),
    ];
    let by_member = in_repo("a", "r1");
    let mut by_worktree = session("b");
    by_worktree.worktree_paths = vec!["D:\\src\\r2\\.wt\\feat".to_owned()];
    let by_cwd = shell("c", Some("d:/SRC/r3/sub"), SessionKind::Standalone);
    let mut by_start_folder = in_repo("d", "elsewhere");
    by_start_folder.members[0].worktree_path = "D:/src/r4/nested".to_owned();
    let mut beside = session("e");
    beside.current_cwd = Some("D:/src/r55".to_owned());

    let active = active_container_keys(
        &repos,
        &[],
        &[by_member, by_worktree, by_cwd, by_start_folder, beside],
        &[],
    );

    assert_eq!(
        sorted_keys(&active),
        ["repo:r1", "repo:r2", "repo:r3", "repo:r4"],
        "a folder beside r5 that only shares its name's start does not count"
    );
}

#[test]
fn a_repo_is_not_active_when_its_only_session_has_ended_is_abandoned_or_parked() {
    let repos = vec![repo("r1", "D:/src/r1")];
    let mut stopped = in_repo("s", "r1");
    stopped.status = SessionStatus::Stopped;
    let mut errored = in_repo("s", "r1");
    errored.status = SessionStatus::Error;
    let mut abandoned = in_repo("s", "r1");
    abandoned.is_abandoned = true;
    let mut parked = in_repo("s", "r1");
    parked.is_inactive = true;
    for (why, s) in [
        ("stopped", stopped),
        ("errored", errored),
        ("abandoned", abandoned),
        ("parked", parked),
    ] {
        assert!(
            active_container_keys(&repos, &[], &[s], &[]).is_empty(),
            "{why}"
        );
    }

    let mut orphan = in_repo("s", "r1");
    orphan.is_orphan = true;
    assert_eq!(
        sorted_keys(&active_container_keys(&repos, &[], &[orphan], &[])),
        ["repo:r1"],
        "an orphan still runs"
    );
}

#[test]
fn a_workspace_is_active_when_a_session_is_spawned_for_it_or_a_member_is_active() {
    let repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    let workspaces = vec![
        workspace("w1", &["r1"]),
        workspace("w2", &["r2"]),
        workspace("w3", &[]),
    ];
    let mut spawned_for = session("s1");
    spawned_for.workspace_id = Some("w3".to_owned());
    let member = in_repo("s2", "r1");

    let active = active_container_keys(&repos, &workspaces, &[spawned_for, member], &[]);

    assert_eq!(sorted_keys(&active), ["repo:r1", "ws:w1", "ws:w3"]);
}

/// Repos `ra` (a working session), `rb` (a stopped one), `rc` (one
/// awaiting input), `rd` (none) and workspace `wz` (an idle one), in the
/// manual order rd, ra, wz, rc, rb; then a shell, a folder and Detached.
fn mixed_fixture() -> Fixture {
    let mut working = in_repo("working", "ra");
    working.status = SessionStatus::Working;
    let mut stopped = in_repo("stopped", "rb");
    stopped.status = SessionStatus::Stopped;
    let mut waiting = in_repo("waiting", "rc");
    waiting.status = SessionStatus::AwaitingInput;
    let mut idle = session("idle");
    idle.workspace_id = Some("wz".to_owned());
    let mut fixture = Fixture::new(
        vec![
            repo("ra", "D:/src/ra"),
            repo("rb", "D:/src/rb"),
            repo("rc", "D:/src/rc"),
            repo("rd", "D:/src/rd"),
        ],
        vec![workspace("wz", &[])],
        vec![
            working,
            stopped,
            waiting,
            idle,
            shell("sh", None, SessionKind::Standalone),
            shell("dir", Some("E:/elsewhere"), SessionKind::Single),
            in_repo("gone", "unregistered"),
        ],
    );
    fixture.container_order = refs(&[
        ("rd", true),
        ("ra", true),
        ("wz", false),
        ("rc", true),
        ("rb", true),
    ]);
    fixture
}

#[test]
fn each_repo_sort_groups_repos_and_workspaces_and_keeps_other_rows_last() {
    let fixture = mixed_fixture();
    let manual = fixture.build();
    assert_eq!(
        keys(&manual)[..5],
        ["repo:rd", "repo:ra", "ws:wz", "repo:rc", "repo:rb"]
    );
    let rest = keys(&manual)[5..].to_vec();
    assert_eq!(rest.len(), 3, "a shell, a folder and Detached");
    let active = active_container_keys(
        &fixture.repos,
        &fixture.workspaces,
        &fixture.sessions,
        &fixture.runs,
    );

    for (sort, expected) in [
        (
            RepoSort::Manual,
            ["repo:rd", "repo:ra", "ws:wz", "repo:rc", "repo:rb"],
        ),
        (
            RepoSort::Active,
            ["repo:ra", "ws:wz", "repo:rc", "repo:rd", "repo:rb"],
        ),
        (
            RepoSort::NeedsYou,
            ["repo:rc", "repo:ra", "ws:wz", "repo:rd", "repo:rb"],
        ),
    ] {
        let sorted = sort_containers(fixture.build(), sort, &active);
        assert_eq!(keys(&sorted)[..5], expected, "{sort:?}");
        assert_eq!(
            keys(&sorted)[5..],
            rest,
            "{sort:?} keeps the other rows last"
        );
    }
}

#[test]
fn needs_you_on_top_floats_a_row_whose_ended_session_the_needs_you_list_shows() {
    for excluded in [false, true] {
        let mut fixture = mixed_fixture();
        let mut asked = in_repo("asked", "rd");
        asked.status = SessionStatus::Stopped;
        asked.busy_excluded = excluded;
        fixture.sessions.push(asked);
        let attention: HashSet<String> = ["asked".to_owned()].into();
        let containers = build_containers(&TreeInputs {
            repos: &fixture.repos,
            workspaces: &fixture.workspaces,
            sessions: &fixture.sessions,
            agents: &[],
            label_agents: &[],
            container_order: &fixture.container_order,
            session_order: &fixture.session_order,
            attention: &attention,
            unseen: &HashSet::new(),
            collapsed: &BTreeSet::new(),
            runs: &fixture.runs,
            show_finished_subagents: true,
        });
        let active = active_container_keys(
            &fixture.repos,
            &fixture.workspaces,
            &fixture.sessions,
            &fixture.runs,
        );

        let sorted = sort_containers(containers, RepoSort::NeedsYou, &active);

        assert_eq!(
            keys(&sorted)[..5],
            ["repo:rd", "repo:rc", "repo:ra", "ws:wz", "repo:rb"],
            "the Needs You list shows rd's ended session (busy excluded: {excluded}), \
             so rd joins rc on top in manual order"
        );
    }
}

#[test]
fn needs_you_on_top_ignores_an_abandoned_session_awaiting_input() {
    let mut fixture = mixed_fixture();
    let mut left = in_repo("left", "rd");
    left.status = SessionStatus::AwaitingInput;
    left.is_abandoned = true;
    fixture.sessions.push(left);
    let active = active_container_keys(
        &fixture.repos,
        &fixture.workspaces,
        &fixture.sessions,
        &fixture.runs,
    );

    let sorted = sort_containers(fixture.build(), RepoSort::NeedsYou, &active);

    assert_eq!(
        keys(&sorted)[..5],
        ["repo:rc", "repo:ra", "ws:wz", "repo:rd", "repo:rb"],
        "the Needs You list never shows an abandoned session, so rd stays with the rest"
    );
}

fn member(repo: &str, branch: &str) -> SessionMember {
    SessionMember {
        repo_id: format!("id-{repo}"),
        repo_name: repo.to_owned(),
        branch: branch.to_owned(),
        worktree_path: String::new(),
        start_sha: None,
    }
}

#[test]
fn subline_of_a_single_repo_is_its_branch_prefixed_by_the_repo_in_the_tabs_view() {
    let mut s = session("s1");
    s.members = vec![member("tulip", "feat/petal")];
    assert_eq!(subline(&s, None, false).as_deref(), Some("feat/petal"));
    assert_eq!(subline(&s, None, true).as_deref(), Some("tulip:feat/petal"));
    s.members = vec![member("tulip", " ")];
    assert_eq!(subline(&s, None, false), None, "no branch to show");
    assert_eq!(
        subline(&s, None, true).as_deref(),
        Some("tulip"),
        "the repo alone when the branch is blank"
    );
    s.members = vec![member("", "main")];
    assert_eq!(
        subline(&s, None, true).as_deref(),
        Some("main"),
        "the branch alone when the repo name is blank"
    );
    s.members = vec![member(" ", " ")];
    assert_eq!(subline(&s, None, true), None, "nothing left to show");
}

#[test]
fn subline_of_a_workspace_drops_blank_parts_and_blank_members() {
    let mut s = session("s1");
    s.kind = SessionKind::Workspace;
    s.workspace_id = Some("ws1".to_owned());
    s.members = vec![
        member("repo-a", "main"),
        member("repo-b", ""),
        member(" ", "feat/x"),
        member("", " "),
    ];
    assert_eq!(
        subline(&s, None, false).as_deref(),
        Some("repo-a:main · repo-b · feat/x")
    );
    s.members = vec![member("", ""), member(" ", " ")];
    assert_eq!(subline(&s, None, false), None, "every member blank");
}

#[test]
fn subline_of_a_workspace_lists_every_member_as_repo_and_branch() {
    let mut s = session("s1");
    s.kind = SessionKind::Workspace;
    s.workspace_id = Some("ws1".to_owned());
    s.members = vec![
        member("deck-server", "proto-v24"),
        member("deck-client", "main"),
    ];
    let expected = Some("deck-server:proto-v24 · deck-client:main");
    assert_eq!(subline(&s, None, false).as_deref(), expected);
    assert_eq!(subline(&s, None, true).as_deref(), expected, "tabs view");

    s.members.truncate(1);
    assert_eq!(
        subline(&s, None, false).as_deref(),
        Some("deck-server:proto-v24"),
        "a one-member workspace still names its repo"
    );
}

#[test]
fn subline_of_an_agent_with_no_members_is_none() {
    assert_eq!(subline(&session("s1"), Some("C:\\Users\\me"), true), None);
}

#[test]
fn subline_of_a_shell_is_its_folder_with_home_as_tilde() {
    let home = Some("C:\\Users\\me");
    let sh = |cwd: Option<&str>| shell("sh", cwd, SessionKind::Standalone);
    assert_eq!(subline(&sh(None), home, false), None, "no folder");
    assert_eq!(
        subline(&sh(Some("  ")), home, false),
        None,
        "a blank folder"
    );
    assert_eq!(
        subline(&sh(Some("D:/scratch/dir")), home, false).as_deref(),
        Some("D:\\scratch\\dir")
    );
    assert_eq!(
        subline(&sh(Some("c:/users/me/src/tulip/")), home, true).as_deref(),
        Some("~\\src\\tulip"),
        "home matched whatever the case and separators"
    );
    assert_eq!(
        subline(&sh(Some("C:\\Users\\me")), home, false).as_deref(),
        Some("~")
    );
    assert_eq!(
        subline(&sh(Some("C:\\Users\\meg\\src")), home, false).as_deref(),
        Some("C:\\Users\\meg\\src"),
        "a sibling that shares the home's prefix"
    );
    assert_eq!(
        subline(&sh(Some("/home/me/src")), Some("/home/me"), false).as_deref(),
        Some("~/src")
    );
}

#[test]
fn compact_hover_adds_the_subline_except_on_a_shell() {
    let mut s = in_repo("s1", "r1");
    s.members[0].branch = "feat/x".to_owned();
    let agent = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
    assert_eq!(agent.hover(LeafDensity::Comfortable), agent.tooltip);
    assert_eq!(
        agent.hover(LeafDensity::Compact),
        format!("{}\nfeat/x", agent.tooltip)
    );
    let sh = shell("sh", Some("D:/work"), SessionKind::Standalone);
    let sh = leaf(&sh, &HashSet::new(), &HashSet::new(), false, &[]);
    assert_eq!(sh.hover(LeafDensity::Compact), sh.tooltip, "Cwd: says it");
}
