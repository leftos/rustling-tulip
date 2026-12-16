//! Session folds and fold-all, and where dispatch runs land in the repos and
//! tabs views.

use super::*;

/// This PC listing `s1` (conversation `c1`) and `s2` in `r1`, and two
/// runs `s1` dispatched.
fn nested_model() -> SidebarModel {
    let mut model = model_with(vec![
        talking(in_repo("s1", "r1"), "c1"),
        in_repo("s2", "r1"),
    ]);
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns {
            runs: vec![run_of("d1", "c1", 10), run_of("d2", "c1", 20)],
        },
    );
    model
}

#[test]
fn a_session_with_nested_runs_counts_them_and_starts_open() {
    let tree = nested_model().containers();
    let host = find_leaf(&tree, "s1");
    assert_eq!(host.nested, 2);
    assert!(!host.collapsed, "nested rows start open");
    let other = find_leaf(&tree, "s2");
    assert_eq!((other.nested, other.collapsed), (0, false));
}

#[test]
fn toggling_a_session_fold_collapses_it_and_stores_its_key() {
    let mut model = nested_model();
    model.toggle_session_fold(&HostKey::Local, "s1");
    assert!(find_leaf(&model.containers(), "s1").collapsed);
    assert!(model.ui_state().collapsed_containers.contains("session:s1"));
    model.toggle_session_fold(&HostKey::Local, "s1");
    assert!(!find_leaf(&model.containers(), "s1").collapsed);
    assert!(!model.ui_state().collapsed_containers.contains("session:s1"));
}

/// This PC listing `s1` (conversation `c1`, subagents `a1` and `a2`)
/// and `s2` in `r1`, and run `d1` that `s1` dispatched.
fn fold_all_model() -> SidebarModel {
    let mut model = model_with(vec![
        with_subagents(
            talking(in_repo("s1", "r1"), "c1"),
            vec![subagent("a1", 1), subagent("a2", 1)],
        ),
        in_repo("s2", "r1"),
    ]);
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:\\r1"), repo("r2", "D:\\r2")],
        },
    );
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns {
            runs: vec![run_of("d1", "c1", 10)],
        },
    );
    model
}

#[test]
fn fold_all_target_is_none_without_nested_rows() {
    let model = model_with(vec![in_repo("s1", "r1")]);
    let states = session_fold_states(&model.containers());
    assert!(
        states.is_empty(),
        "a session with no runs or subagents offers no fold: {states:?}"
    );
    assert_eq!(fold_all_target(&states), None, "no fold to move");
}

#[test]
fn fold_all_target_collapses_while_any_is_open() {
    let model = fold_all_model();
    assert_eq!(
        session_fold_states(&model.containers()),
        [(session_fold_key(&HostKey::Local, "s1"), false)],
        "only the session with rows nested under it folds"
    );
    let mixed = [
        (session_fold_key(&HostKey::Local, "s1"), true),
        (session_fold_key(&HostKey::Local, "s2"), false),
    ];
    assert_eq!(
        fold_all_target(&mixed),
        Some(true),
        "one open fold collapses them all"
    );
}

#[test]
fn session_fold_states_skips_a_folded_container() {
    let mut model = fold_all_model();
    model.toggle_container("repo:r1");
    assert!(
        session_fold_states(&model.containers()).is_empty(),
        "a folded repo draws no leaf, so its sessions offer no fold"
    );
}

#[test]
fn fold_all_target_expands_when_all_are_folded() {
    let states = [
        (session_fold_key(&HostKey::Local, "s1"), true),
        (session_fold_key(&HostKey::Local, "s2"), true),
    ];
    assert_eq!(
        fold_all_target(&states),
        Some(false),
        "every fold closed opens them all"
    );
}

#[test]
fn set_session_folds_leaves_host_and_container_folds_alone() {
    let mut model = fold_all_model();
    model.toggle_container("repo:r2");
    model.toggle_host(&HostKey::Local);
    let keys: Vec<String> = session_fold_states(&model.containers())
        .into_iter()
        .map(|(key, _)| key)
        .collect();

    model.set_session_folds(&keys, true);

    assert!(
        model.ui_state().collapsed_containers.contains("session:s1"),
        "the session's fold is stored"
    );
    assert!(
        find_leaf(&model.containers(), "s1").collapsed,
        "the session's nested rows fold away"
    );
    assert!(
        !find_leaf(&model.containers(), "s2").collapsed,
        "a session with no nested rows is untouched"
    );
    assert!(
        model.ui_state().collapsed_containers.contains("repo:r2"),
        "the container keeps its fold"
    );
    assert!(
        model
            .ui_state()
            .collapsed_containers
            .contains(&host_fold_key(&HostKey::Local)),
        "the host keeps its fold"
    );

    model.set_session_folds(&keys, false);

    assert!(
        !model.ui_state().collapsed_containers.contains("session:s1"),
        "the session fold is gone"
    );
    assert!(
        model.ui_state().collapsed_containers.contains("repo:r2"),
        "unfolding the sessions leaves the container folded"
    );
    assert!(
        model
            .ui_state()
            .collapsed_containers
            .contains(&host_fold_key(&HostKey::Local)),
        "and the host folded"
    );
}

#[test]
fn a_remote_session_fold_key_carries_the_host_prefix() {
    let remote = remote_host(BOX);
    assert_eq!(session_fold_key(&HostKey::Local, "s1"), "session:s1");
    assert_eq!(
        session_fold_key(&remote, "s1"),
        format!("{BOX}::session:s1")
    );
    let mut model = SidebarModel::default();
    model.apply(
        &remote,
        &DaemonMessage::Sessions {
            sessions: vec![talking(session("s1"), "c1")],
        },
    );
    model.apply(
        &remote,
        &DaemonMessage::DispatchRuns {
            runs: vec![run_of("d1", "c1", 10)],
        },
    );
    model.toggle_session_fold(&remote, "s1");
    assert!(
        model
            .ui_state()
            .collapsed_containers
            .contains(&format!("{BOX}::session:s1"))
    );
    let tree = model.containers();
    let host = find_leaf(&tree, "s1");
    assert_eq!((host.nested, host.collapsed), (1, true));
}

#[test]
fn a_session_fold_key_is_pruned_once_its_connected_host_drops_the_session() {
    let mut model = nested_model();
    model.toggle_session_fold(&HostKey::Local, "s1");
    model.toggle_session_fold(&HostKey::Local, "gone");
    model.toggle_container("repo:r1");
    assert!(model.prune_tab_folds(&HashSet::new()), "gone's fold went");
    let kept: Vec<&str> = model
        .ui_state()
        .collapsed_containers
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(kept, ["repo:r1", "session:s1"]);
    assert!(
        !model.prune_tab_folds(&HashSet::new()),
        "nothing left to prune"
    );
}

#[test]
fn a_disconnected_hosts_session_fold_keys_are_kept() {
    let remote = remote_host(BOX);
    let mut model = two_host_model(&["a"], &["b"]);
    model.toggle_session_fold(&HostKey::Local, "gone");
    model.toggle_session_fold(&remote, "gone");
    assert!(
        !model.prune_tab_folds(&HashSet::new()),
        "no host is connected"
    );
    assert_eq!(model.ui_state().collapsed_containers.len(), 2);
}

/// This PC listing `s1` (conversation `c1`) and `s2`, and run `d1` that
/// `s1` dispatched.
fn tabs_model() -> SidebarModel {
    let mut model = SidebarModel::default();
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![talking(session("s1"), "c1"), session("s2")],
        },
    );
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns {
            runs: vec![run_of("d1", "c1", 10)],
        },
    );
    model
}

#[test]
fn in_the_tabs_view_a_run_nests_under_its_bound_host() {
    let model = tabs_model();
    let grid = GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p1", Some("s1"))),
        second: Box::new(follow_pane("p2", "d1")),
    };
    let tree = model.tab_containers(&[tab("t1", &grid)]);
    assert_eq!(
        nesting(&tree, "tab:t1"),
        [row("s1", 0, None), row("d1", 1, Some("s1"))]
    );
    assert_eq!(nesting(&tree, "unbound"), [row("s2", 0, None)]);
    assert_eq!(find_leaf(&tree, "s1").nested, 1);
}

#[test]
fn in_the_tabs_view_a_run_whose_host_is_unbound_is_not_listed() {
    let model = tabs_model();
    let tree = model.tab_containers(&[tab("t1", &follow_pane("p1", "d1"))]);
    assert!(
        tree.iter().flat_map(|c| &c.leaves).all(|l| l.id != "d1"),
        "the run is in no container"
    );
    assert_eq!(
        nesting(&tree, "unbound"),
        [row("s1", 0, None), row("s2", 0, None)]
    );
}

#[test]
fn the_container_count_is_unchanged_by_nesting() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
    );
    fixture.runs = vec![run_of("d1", "gone", 10)];
    let flat = fixture.build();
    fixture.runs = vec![run_of("d1", "c1", 10)];
    let nested = fixture.build();
    let count = |tree: &[Container]| {
        tree.iter()
            .find(|c| c.key == "repo:r1")
            .map(|c| c.leaves.len())
    };
    assert_eq!(count(&nested), Some(3));
    assert_eq!(count(&nested), count(&flat));
}

#[test]
fn a_run_in_a_workspace_member_sits_in_the_workspace() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        vec![workspace("w1", &["r1"])],
        Vec::new(),
    );
    fixture.runs = vec![run("d1", "X:\\r1.wt\\a", Some("X:\\r1"), 10, Run::Working)];
    let tree = fixture.build();
    assert_eq!(
        leaf_kinds(&tree, "ws:w1"),
        kinds(&[("d1", LeafKind::Dispatch)])
    );
}

#[test]
fn a_run_in_an_unregistered_folder_gets_a_dir_container() {
    let mut fixture = Fixture::new(Vec::new(), Vec::new(), Vec::new());
    fixture.runs = vec![run("d1", "X:\\elsewhere\\wt", None, 10, Run::Working)];
    let tree = fixture.build();
    let key = container_key(ContainerKind::Dir, &normalize_fs_path("X:\\elsewhere\\wt"));
    let dir = tree.iter().find(|c| c.key == key).expect("a Dir container");
    assert_eq!(dir.kind, ContainerKind::Dir);
    assert_eq!(
        leaf_kinds(&tree, &key),
        kinds(&[("d1", LeafKind::Dispatch)])
    );
}

#[test]
fn a_run_without_a_main_checkout_is_placed_by_its_worktree() {
    let mut fixture = Fixture::new(vec![repo("r1", "X:\\r1")], Vec::new(), Vec::new());
    fixture.runs = vec![run("d1", "X:\\r1\\sub", None, 10, Run::Working)];
    let tree = fixture.build();
    assert_eq!(
        leaf_kinds(&tree, "repo:r1"),
        kinds(&[("d1", LeafKind::Dispatch)])
    );
}

#[test]
fn runs_sort_newest_first_after_the_sessions_and_ignore_the_manual_order() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![in_repo("s1", "r1"), in_repo("s2", "r1")],
    );
    fixture.runs = vec![
        run("old", "X:\\r1", None, 10, Run::Working),
        run("new", "X:\\r1", None, 20, Run::Working),
    ];
    fixture.session_order.insert(
        "r1".to_owned(),
        vec!["new".to_owned(), "s2".to_owned(), "s1".to_owned()],
    );
    let tree = fixture.build();
    assert_eq!(
        leaf_kinds(&tree, "repo:r1"),
        kinds(&[
            ("s2", LeafKind::Session),
            ("s1", LeafKind::Session),
            ("new", LeafKind::Dispatch),
            ("old", LeafKind::Dispatch),
        ])
    );
}

#[test]
fn a_remote_hosts_run_is_keyed_and_hosted_by_its_host() {
    let remote = remote_host(BOX);
    let mut model = two_host_model(&["a"], &["b"]);
    model.apply(
        &remote,
        &DaemonMessage::DispatchRuns {
            runs: vec![run("d1", "X:\\wt", None, 10, Run::Working)],
        },
    );
    let tree = model.containers();
    let (container, leaf) = tree
        .iter()
        .find_map(|c| c.leaves.iter().find(|l| l.id == "d1").map(|l| (c, l)))
        .expect("the run's leaf");
    assert_eq!(leaf.kind, LeafKind::Dispatch);
    assert_eq!(leaf.host, remote);
    assert!(
        container.key.starts_with(&host_container_key(&remote, "")),
        "{}",
        container.key
    );
}

#[test]
fn run_on_finds_a_run_only_on_the_host_that_lists_it() {
    let remote = remote_host(BOX);
    let mut model = two_host_model(&["a"], &["b"]);
    model.apply(
        &remote,
        &DaemonMessage::DispatchRuns {
            runs: vec![run("d1", "X:\\wt", None, 10, Run::Working)],
        },
    );
    assert_eq!(
        model.run_on(&remote, "d1").map(|run| run.run_id.as_str()),
        Some("d1")
    );
    assert!(
        model.run_on(&HostKey::Local, "d1").is_none(),
        "not This PC's"
    );
    assert!(model.run_on(&remote, "d2").is_none(), "no such run");
}

#[test]
fn dispatch_runs_fold_update_and_remove() {
    let ids = |slice: &HostSlice| -> Vec<(String, Run)> {
        slice
            .dispatch_runs
            .iter()
            .map(|r| (r.run_id.clone(), r.status))
            .collect()
    };
    let pairs = |list: &[(&str, Run)]| -> Vec<(String, Run)> {
        list.iter().map(|(id, s)| ((*id).to_owned(), *s)).collect()
    };
    let mut slice = HostSlice::default();
    slice.apply(
        &DaemonMessage::DispatchRuns {
            runs: vec![
                run("a", "X:\\w", None, 1, Run::Working),
                run("b", "X:\\w", None, 2, Run::Starting),
            ],
        },
        None,
    );
    assert_eq!(
        ids(&slice),
        pairs(&[("a", Run::Working), ("b", Run::Starting)])
    );
    slice.apply(
        &DaemonMessage::DispatchRunUpdated {
            run: run("a", "X:\\w", None, 1, Run::Ended),
        },
        None,
    );
    slice.apply(
        &DaemonMessage::DispatchRunUpdated {
            run: run("c", "X:\\w", None, 3, Run::Working),
        },
        None,
    );
    assert_eq!(
        ids(&slice),
        pairs(&[("a", Run::Ended), ("b", Run::Starting), ("c", Run::Working)])
    );
    slice.apply(
        &DaemonMessage::DispatchRunRemoved {
            run_id: "b".to_owned(),
        },
        None,
    );
    assert_eq!(
        ids(&slice),
        pairs(&[("a", Run::Ended), ("c", Run::Working)])
    );
    slice.forget_runs();
    assert_eq!(ids(&slice), pairs(&[]));
}

#[test]
fn a_working_run_marks_its_repo_active_and_an_ended_one_does_not() {
    let repos = [
        repo("r1", "X:\\r1"),
        repo("r2", "X:\\r2"),
        repo("r3", "X:\\r3"),
    ];
    let workspaces = [workspace("w1", &["r3"])];
    let runs = [
        run("d1", "X:\\r1.wt\\a", Some("X:\\r1"), 1, Run::Working),
        run("d2", "X:\\r2.wt\\a", Some("X:\\r2"), 1, Run::Ended),
        run("d3", "X:\\r3.wt\\a", Some("X:\\r3"), 1, Run::Starting),
    ];
    let active = active_container_keys(&repos, &workspaces, &[], &runs);
    assert_eq!(sorted_keys(&active), ["repo:r1", "ws:w1"]);
}

/// Under the Active filter: repos r1 at `X:\r1` and r2 at `X:\r2`,
/// parked session s1 of conversation c1 filed under r1, and working run
/// d1 of r2 dispatched from conversation `session_id`.
fn active_filter_model(session_id: Option<&str>) -> SidebarModel {
    let mut model = SidebarModel::new(UiState::default());
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "X:\\r1"), repo("r2", "X:\\r2")],
        },
    );
    let mut parked = talking(in_repo("s1", "r1"), "c1");
    parked.is_inactive = true;
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![parked],
        },
    );
    let working = DispatchRunSnapshot {
        session_id: session_id.map(str::to_owned),
        ..run("d1", "X:\\r2.wt\\a", Some("X:\\r2"), 1, Run::Working)
    };
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns {
            runs: vec![working],
        },
    );
    model.set_repo_filter(RepoFilter::Active);
    model
}

#[test]
fn a_working_linked_run_keeps_its_hosts_container_active_under_the_active_filter() {
    let shown = active_filter_model(Some("c1")).display_containers();
    assert_eq!(
        keys(&shown),
        ["repo:r1"],
        "the run's own repo is not listed"
    );
    assert_eq!(
        nesting(&shown, "repo:r1"),
        [
            ("s1".to_owned(), 0, None),
            ("d1".to_owned(), 1, Some("s1".to_owned())),
        ]
    );
}

#[test]
fn an_unlinked_working_run_still_marks_its_own_repo_active() {
    let shown = active_filter_model(None).display_containers();
    assert_eq!(keys(&shown), ["repo:r2"]);
    assert_eq!(leaf_ids(&shown, "repo:r2"), ["d1"]);
}

#[test]
fn the_busy_filter_shows_a_working_run_and_hides_an_ended_one() {
    let leaf = |status| {
        crate::dispatch_runs::dispatch_leaf(&run("d1", "X:\\w", None, 1, status), &HostKey::Local)
    };
    assert!(SessionsUnderRepos::Busy.shows(&leaf(Run::Working)));
    assert!(!SessionsUnderRepos::Busy.shows(&leaf(Run::Ended)));
}

#[test]
fn tabs_view_puts_every_hosts_runs_in_unbound() {
    let remote = remote_host(BOX);
    let mut model = two_host_model(&["a"], &[]);
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns {
            runs: vec![run("d1", "X:\\w", None, 1, Run::Working)],
        },
    );
    model.apply(
        &remote,
        &DaemonMessage::DispatchRuns {
            runs: vec![run("d2", "X:\\w", None, 1, Run::Working)],
        },
    );
    let tree = model.tab_containers(&[tab("t1", &pane("p1", Some("a")))]);
    assert_eq!(
        leaf_hosts(&tree, "unbound"),
        [
            ("d1".to_owned(), HostKey::Local),
            ("d2".to_owned(), remote.clone())
        ]
    );

    let runs = [run("d3", "X:\\w", None, 1, Run::Working)];
    let tree = build_tab_containers(
        &[],
        &[TabHost {
            host: &remote,
            sessions: &[],
            runs: &runs,
            label_agents: &[],
            rollups: TabRollups {
                session_order: &HashMap::new(),
                attention: &HashSet::new(),
                unseen: &HashSet::new(),
            },
        }],
        &BTreeSet::new(),
        true,
    );
    assert_eq!(leaf_hosts(&tree, "unbound"), [("d3".to_owned(), remote)]);
}

#[test]
fn needs_you_and_the_dashboard_skip_a_dispatch_leaf() {
    let mut asking = in_repo("s1", "r1");
    asking.status = SessionStatus::AwaitingInput;
    let mut model = model_with(vec![asking]);
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns {
            runs: vec![run("s1", "X:\\elsewhere", None, 1, Run::Working)],
        },
    );
    assert_eq!(crate::needs_you::rows(&model).len(), 1);
    let dashboard = crate::dashboard::model(&model, &BTreeMap::new());
    let listed: usize = crate::dashboard::GroupKind::ALL
        .into_iter()
        .map(|kind| dashboard.rows(kind).len())
        .sum();
    assert_eq!(listed, 1);
}
