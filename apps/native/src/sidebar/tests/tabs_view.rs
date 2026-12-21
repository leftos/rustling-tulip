//! The tabs view: one container per tab, the unbound bucket, and the sidebar
//! view and activity.

use super::*;

fn named_tab(id: &str, name: &str, grid: &GridNode) -> TabEntry {
    let mut entry = tab(id, grid);
    name.clone_into(&mut entry.name);
    entry
}

fn diff_tab(id: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": id,
        "content": { "kind": "diff", "repo_id": "r", "path": "a.rs", "against": null },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("diff tab fixture")
}

fn tab_view(tabs: &[TabEntry], sessions: &[SessionSnapshot]) -> Vec<Container> {
    tab_view_with_runs(tabs, sessions, &[])
}

/// [`tab_view`], This PC also listing `runs`.
fn tab_view_with_runs(
    tabs: &[TabEntry],
    sessions: &[SessionSnapshot],
    runs: &[DispatchRunSnapshot],
) -> Vec<Container> {
    build_tab_containers(
        tabs,
        &[TabHost {
            host: &HostKey::Local,
            sessions,
            runs,
            label_agents: &[],
            rollups: TabRollups {
                session_order: &HashMap::new(),
                attention: &HashSet::new(),
                unseen: &HashSet::new(),
            },
        }],
        &BTreeSet::new(),
        true,
    )
}

#[test]
fn tab_view_lists_one_container_per_tab_in_daemon_order() {
    let tabs = [
        named_tab("t2", "zeta", &pane("p1", Some("s1"))),
        named_tab("t1", "alpha", &pane("p2", Some("s2"))),
    ];
    let tree = tab_view(&tabs, &[session("s1"), session("s2")]);
    assert_eq!(keys(&tree), ["tab:t2", "tab:t1"], "not sorted by name");
    let first = &tree[0];
    assert_eq!(
        (first.kind, first.id.as_str(), first.name.as_str()),
        (ContainerKind::Tab, "t2", "zeta")
    );
    assert_eq!(first.kind.tag(), "TAB");
    assert_eq!(first.hover.as_deref(), Some("Tab \"zeta\""));
}

#[test]
fn tab_container_lists_its_sessions_once_in_pane_order() {
    let grid = split2(
        pane("p1", Some("s2")),
        split2(pane("p2", Some("s1")), pane("p3", Some("s2"))),
    );
    let tree = tab_view(&[tab("t1", &grid)], &[session("s1"), session("s2")]);
    assert_eq!(leaf_ids(&tree, "tab:t1"), ["s2", "s1"]);
}

#[test]
fn tabs_view_lists_a_followed_run_in_its_tab_not_unbound() {
    let grid = split2(pane("p1", Some("s1")), follow_pane("p2", "r1"));
    let runs = [
        run("r1", "X:\\w", None, 10, Run::Working),
        run("r2", "X:\\w", None, 20, Run::Working),
    ];
    let tree = tab_view_with_runs(&[tab("t1", &grid)], &[session("s1")], &runs);
    assert_eq!(
        leaf_kinds(&tree, "tab:t1"),
        kinds(&[("s1", LeafKind::Session), ("r1", LeafKind::Dispatch),]),
        "the followed run sits after the tab's sessions"
    );
    assert_eq!(
        leaf_ids(&tree, "unbound"),
        ["r2"],
        "only the run no pane follows is unbound"
    );
}

#[test]
fn tabs_view_lists_a_run_in_every_tab_that_follows_it() {
    let runs = [run("r1", "X:\\w", None, 10, Run::Working)];
    let first = split2(follow_pane("p1", "r1"), follow_pane("p2", "r1"));
    let second = follow_pane("p3", "r1");
    let tree = tab_view_with_runs(&[tab("t1", &first), tab("t2", &second)], &[], &runs);
    assert_eq!(leaf_ids(&tree, "tab:t1"), ["r1"], "t1 lists it once");
    assert_eq!(
        leaf_ids(&tree, "tab:t2"),
        ["r1"],
        "the second tab that follows it lists it too"
    );
    assert!(
        leaf_ids(&tree, "unbound").is_empty(),
        "a followed run is never unbound"
    );
}

#[test]
fn tabs_view_lists_a_remote_followed_run_by_its_pane_host() {
    let remote = remote_host(BOX);
    let wire = remote.wire().expect("a remote key").to_owned();
    let grid = GridNode::Pane {
        pane_id: "p1".to_owned(),
        session_id: None,
        host: Some(wire),
        follow: Some(PaneFollow::DispatchRun {
            run_id: "r1".to_owned(),
        }),
    };
    let local_runs = [run("r1", "X:\\w", None, 10, Run::Working)];
    let remote_runs = [run("r1", "X:\\w", None, 20, Run::Working)];
    let containers = build_tab_containers(
        &[tab("t1", &grid)],
        &[
            TabHost {
                host: &HostKey::Local,
                sessions: &[],
                runs: &local_runs,
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &HashSet::new(),
                    unseen: &HashSet::new(),
                },
            },
            TabHost {
                host: &remote,
                sessions: &[],
                runs: &remote_runs,
                label_agents: &[],
                rollups: TabRollups {
                    session_order: &HashMap::new(),
                    attention: &HashSet::new(),
                    unseen: &HashSet::new(),
                },
            },
        ],
        &BTreeSet::new(),
        true,
    );
    let in_tab = containers
        .iter()
        .find(|c| c.key == "tab:t1")
        .expect("the tab");
    assert_eq!(in_tab.leaves.len(), 1, "one run follows in the tab");
    assert_eq!(in_tab.leaves[0].id, "r1");
    assert_eq!(in_tab.leaves[0].kind, LeafKind::Dispatch);
    assert_eq!(in_tab.leaves[0].host, remote, "the pane's host lists it");
    let unbound = containers
        .iter()
        .find(|c| c.kind == ContainerKind::Unbound)
        .expect("Unbound holds This PC's run of the same id");
    assert_eq!(unbound.leaves.len(), 1);
    assert_eq!(unbound.leaves[0].id, "r1");
    assert_eq!(unbound.leaves[0].host, HostKey::Local);
}

#[test]
fn tab_display_name_reads_repo_workspace_and_filed_shell() {
    let local = crate::target::HostKey::Local;
    let mut model = SidebarModel::default();
    model.apply(
        &local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:\\r1")],
        },
    );
    let mut ws = workspace("w1", &[]);
    "ws-one".clone_into(&mut ws.name);
    model.apply(
        &local,
        &DaemonMessage::Workspaces {
            workspaces: vec![ws],
        },
    );
    let mut worktree = in_repo("s-wt", "repo-b");
    worktree.members[0].branch = "wt/x".to_owned();
    worktree.members[0].worktree_path = "C:/wt/x".to_owned();
    let mut in_ws = in_repo("s-ws", "r1");
    in_ws.kind = SessionKind::Workspace;
    in_ws.workspace_id = Some("w1".to_owned());
    let sessions = vec![
        in_repo("s-repo", "repo-a"),
        worktree,
        in_ws,
        shell("s-shell-in", Some("D:\\r1\\src"), SessionKind::Standalone),
        shell(
            "s-shell-out",
            Some("D:\\elsewhere"),
            SessionKind::Standalone,
        ),
    ];
    model.apply(&local, &DaemonMessage::Sessions { sessions });
    model.apply(
        &remote_host("box"),
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("s-remote", "repo-c")],
        },
    );
    let at = |host: &crate::target::HostKey, id: &str| {
        model.session_group_name(&SessionRef::new(host.clone(), id))
    };
    assert_eq!(at(&local, "s-shell-out"), None, "a shell in no repo");
    assert_eq!(at(&local, "gone"), None, "a session not listed yet");
    assert_eq!(
        at(&remote_host("box"), "s-remote").as_deref(),
        Some("repo-c")
    );

    let grid = split2(
        split2(pane("p1", Some("s-repo")), pane("p2", Some("s-wt"))),
        split2(
            split2(pane("p3", Some("s-ws")), pane("p4", Some("s-shell-in"))),
            split2(
                split2(pane("p5", Some("s-shell-out")), pane("p6", Some("gone"))),
                split2(
                    crate::tabs::tests::pane_on("p7", Some("s-remote"), "box"),
                    pane("p8", Some("s-repo")),
                ),
            ),
        ),
    );
    let unnamed = named_tab("t1", "Tab 2", &grid);
    assert_eq!(
        model.tab_display_name(&unnamed, std::slice::from_ref(&unnamed)),
        "repo-a, repo-b, ws-one, r1, repo-c"
    );
    let renamed = named_tab("t1", "work", &grid);
    assert_eq!(
        model.tab_display_name(&renamed, std::slice::from_ref(&renamed)),
        "work"
    );
    let empty = named_tab("t2", "Tab 3", &pane("p9", Some("s-shell-out")));
    assert_eq!(
        model.tab_display_name(&empty, std::slice::from_ref(&empty)),
        "Tab 3"
    );
}

#[test]
fn a_promoted_standalone_shell_takes_its_repo_group_name() {
    let local = crate::target::HostKey::Local;
    let mut model = SidebarModel::default();
    model.apply(
        &local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:\\r1")],
        },
    );
    // A plain shell an agent was typed into: its snapshot reports Interactive.
    let mut promoted = shell("s", Some("D:\\r1\\src"), SessionKind::Standalone);
    promoted.mode = SessionMode::Interactive;
    model.apply(
        &local,
        &DaemonMessage::Sessions {
            sessions: vec![promoted],
        },
    );
    assert_eq!(
        model
            .session_group_name(&SessionRef::new(local, "s"))
            .as_deref(),
        Some("r1")
    );
}

#[test]
fn tab_view_skips_pane_sessions_the_daemon_does_not_list() {
    let grid = split2(
        pane("p1", Some("gone")),
        split2(pane("p2", None), pane("p3", Some("s1"))),
    );
    let tree = tab_view(&[tab("t1", &grid)], &[session("s1")]);
    assert_eq!(leaf_ids(&tree, "tab:t1"), ["s1"]);
    assert_eq!(keys(&tree), ["tab:t1"], "s1 is bound, so no Unbound");
}

#[test]
fn diff_tab_gets_an_empty_container() {
    let tabs = [diff_tab("d1"), tab("t1", &pane("p1", Some("s1")))];
    let tree = tab_view(&tabs, &[session("s1")]);
    assert_eq!(keys(&tree), ["tab:d1", "tab:t1"]);
    assert_eq!(tree[0].leaves, [] as [crate::sidebar::Leaf; 0]);
    assert_eq!(tree[0].kind, ContainerKind::Tab);
}

#[test]
fn unbound_bucket_holds_unreferenced_sessions_sorted_by_label() {
    let mut beta = session("s-b");
    "Beta".clone_into(&mut beta.label);
    let mut alpha = session("s-a");
    "alpha".clone_into(&mut alpha.label);
    let tabs = [tab("t1", &pane("p1", Some("s1")))];
    let tree = tab_view(&tabs, &[beta, session("s1"), alpha]);
    assert_eq!(keys(&tree), ["tab:t1", "unbound"]);
    let unbound = &tree[1];
    assert_eq!(
        (unbound.kind, unbound.kind.tag(), unbound.name.as_str()),
        (ContainerKind::Unbound, "UNB", "Unbound")
    );
    assert_eq!(unbound.hover.as_deref(), Some(UNBOUND_HOVER));
    assert_eq!(
        leaf_ids(&tree, "unbound"),
        ["s-a", "s-b"],
        "by label, ignoring case"
    );
}

#[test]
fn unbound_bucket_is_omitted_when_empty() {
    let tree = tab_view(&[tab("t1", &pane("p1", Some("s1")))], &[session("s1")]);
    assert_eq!(keys(&tree), ["tab:t1"]);
    assert_eq!(tab_view(&[], &[]), [] as [crate::sidebar::Container; 0]);
}

#[test]
fn tab_and_unbound_containers_fold_by_their_own_keys() {
    let mut model = SidebarModel::default();
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![session("s1"), session("s2")],
        },
    );
    let tabs = [tab("t1", &pane("p1", Some("s1")))];
    let folds = |model: &SidebarModel| -> Vec<(String, bool)> {
        model
            .tab_containers(&tabs)
            .into_iter()
            .map(|c| (c.key, c.collapsed))
            .collect()
    };
    model.toggle_container("tab:t1");
    assert_eq!(
        folds(&model),
        [("tab:t1".to_owned(), true), ("unbound".to_owned(), false)]
    );
    model.toggle_container("tab:t1");
    model.toggle_container("unbound");
    assert_eq!(
        folds(&model),
        [("tab:t1".to_owned(), false), ("unbound".to_owned(), true)]
    );
}

#[test]
fn tab_container_rolls_up_attention() {
    let tabs = [
        tab("t1", &pane("p1", Some("s1"))),
        tab("t2", &pane("p2", Some("s2"))),
    ];
    let attention: HashSet<String> = ["s1".to_owned()].into();
    let tree = build_tab_containers(
        &tabs,
        &[TabHost {
            host: &HostKey::Local,
            sessions: &[session("s1"), session("s2")],
            runs: &[],
            label_agents: &[],
            rollups: TabRollups {
                session_order: &HashMap::new(),
                attention: &attention,
                unseen: &HashSet::new(),
            },
        }],
        &BTreeSet::new(),
        true,
    );
    let marks: Vec<(bool, bool)> = tree
        .iter()
        .map(|c| (c.attention, c.leaves.iter().any(|l| l.attention)))
        .collect();
    assert_eq!(marks, [(true, true), (false, false)]);
}

#[test]
fn sidebar_view_defaults_to_repos_and_round_trips() {
    assert_eq!(UiState::default().sidebar_view, SidebarView::Repos);
    let dir = TestDir::new("sidebar-view");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
    assert_eq!(
        load_ui_state(&dir.0).sidebar_view,
        SidebarView::Repos,
        "an older file shows repos"
    );

    let mut model = SidebarModel::default();
    assert!(model.set_sidebar_view(SidebarView::Tabs));
    assert!(!model.set_sidebar_view(SidebarView::Tabs), "unchanged");
    assert_eq!(model.sidebar_view(), SidebarView::Tabs);
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["sidebar_view"], "tabs");
    assert_eq!(load_ui_state(&dir.0).sidebar_view, SidebarView::Tabs);
}

#[test]
fn closed_tab_fold_key_is_pruned() {
    let mut model = SidebarModel::default();
    for key in ["tab:t1", "tab:t2", "repo:r1", "unbound"] {
        model.toggle_container(key);
    }
    let live: HashSet<&str> = ["t2"].into_iter().collect();
    assert!(model.prune_tab_folds(&live), "t1's fold went");
    let kept: Vec<&str> = model
        .ui_state()
        .collapsed_containers
        .iter()
        .map(String::as_str)
        .collect();
    assert_eq!(kept, ["repo:r1", "tab:t2", "unbound"]);
    assert!(!model.prune_tab_folds(&live), "nothing left to prune");
}

#[test]
fn unknown_sidebar_view_loads_as_repos() {
    let dir = TestDir::new("unknown-view");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "sidebar_view": "timeline", "sidebar_collapsed": true }"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.sidebar_view, SidebarView::Repos);
    assert!(loaded.sidebar_collapsed, "the rest of the file still loads");

    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_view": "repos" }"#).expect("write");
    assert_eq!(load_ui_state(&dir.0).sidebar_view, SidebarView::Repos);
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_view": "tabs" }"#).expect("write");
    assert_eq!(load_ui_state(&dir.0).sidebar_view, SidebarView::Tabs);
}

#[test]
fn activity_round_trips_needs_you() {
    let text = serde_json::to_string(&Activity::NeedsYou).expect("serialise");
    assert_eq!(text, r#""needs_you""#);
    let back: Activity = serde_json::from_str(&text).expect("deserialise");
    assert_eq!(back, Activity::NeedsYou);
    let source_control: Activity =
        serde_json::from_str(r#""source_control""#).expect("deserialise");
    assert_eq!(source_control, Activity::SourceControl);
}

#[test]
fn activity_round_trips_gates() {
    let text = serde_json::to_string(&Activity::Gates).expect("serialise");
    assert_eq!(text, r#""gates""#);
    let back: Activity = serde_json::from_str(&text).expect("deserialise");
    assert_eq!(back, Activity::Gates);
}

#[test]
fn showing_an_activity_unfolds_the_panel_and_never_folds_it() {
    let mut model = model_with(Vec::new());
    model.click_activity(Activity::Sessions);
    assert!(model.is_collapsed(), "a click on the active item folds");
    model.show_activity(Activity::Sessions);
    assert!(!model.is_collapsed());
    assert_eq!(model.activity(), Activity::Sessions);
    model.show_activity(Activity::Sessions);
    assert!(!model.is_collapsed(), "showing it again keeps it open");
    model.show_activity(Activity::NeedsYou);
    assert_eq!(model.activity(), Activity::NeedsYou);
    assert!(!model.is_collapsed());
}

#[test]
fn unknown_activity_loads_as_sessions() {
    let dir = TestDir::new("unknown-activity");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "activity": "timeline", "sidebar_width": 333.0 }"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.activity, Activity::Sessions);
    assert!(
        (loaded.sidebar_width - 333.0).abs() < f32::EPSILON,
        "the rest of the file still loads"
    );
}
