//! Dispatch runs and subagents nested under the sessions that started them.

use super::*;

#[test]
fn a_run_in_a_registered_repo_sits_in_its_repo_after_the_sessions() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![in_repo("s1", "r1")],
    );
    fixture.runs = vec![run("d1", "X:\\r1.wt\\a", Some("X:\\r1"), 10, Run::Working)];
    let tree = fixture.build();
    assert_eq!(
        leaf_kinds(&tree, "repo:r1"),
        kinds(&[("s1", LeafKind::Session), ("d1", LeafKind::Dispatch)])
    );
    let leaf = tree
        .iter()
        .flat_map(|c| &c.leaves)
        .find(|l| l.id == "d1")
        .expect("the run's leaf");
    assert_eq!(leaf.runtime.as_deref(), Some("DS"));
    assert_eq!(leaf.label, "title d1");
}

/// A pane following subagent `agent_id` of session `session_id`, showing
/// no session.
fn follow_subagent_pane(id: &str, session_id: &str, agent_id: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: None,
        host: None,
        follow: Some(PaneFollow::Subagent {
            session_id: session_id.to_owned(),
            agent_id: agent_id.to_owned(),
        }),
    }
}

#[test]
fn a_run_nests_right_after_the_session_that_dispatched_it() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
    );
    fixture.runs = vec![run_of("d1", "c1", 10)];
    assert_eq!(
        nesting(&fixture.build(), "repo:r1"),
        [
            row("s1", 0, None),
            row("d1", 1, Some("s1")),
            row("s2", 0, None)
        ]
    );
}

#[test]
fn two_runs_of_one_session_nest_oldest_first() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
    );
    fixture.runs = vec![run_of("new", "c1", 20), run_of("old", "c1", 10)];
    assert_eq!(
        nesting(&fixture.build(), "repo:r1"),
        [
            row("s1", 0, None),
            row("old", 1, Some("s1")),
            row("new", 1, Some("s1")),
            row("s2", 0, None),
        ]
    );
}

#[test]
fn a_run_whose_session_id_matches_no_session_sits_after_the_sessions() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
    );
    fixture.runs = vec![run_of("d1", "gone", 10)];
    assert_eq!(
        nesting(&fixture.build(), "repo:r1"),
        [row("s1", 0, None), row("s2", 0, None), row("d1", 0, None)]
    );
}

#[test]
fn a_run_with_no_session_id_sits_after_the_sessions() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
    );
    fixture.runs = vec![run("d1", "X:\\r1", Some("X:\\r1"), 10, Run::Working)];
    let tree = fixture.build();
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [row("s1", 0, None), row("s2", 0, None), row("d1", 0, None)]
    );
    assert_eq!(find_leaf(&tree, "s1").nested, 0);
}

#[test]
fn a_shared_conversation_id_nests_under_the_first_session() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![
            talking(in_repo("s2", "r1"), "c1"),
            talking(in_repo("s1", "r1"), "c1"),
        ],
    );
    fixture.runs = vec![run_of("d1", "c1", 10)];
    fixture
        .session_order
        .insert("r1".to_owned(), vec!["s2".to_owned(), "s1".to_owned()]);
    assert_eq!(
        nesting(&fixture.build(), "repo:r1"),
        [
            row("s2", 0, None),
            row("d1", 1, Some("s2")),
            row("s1", 0, None)
        ]
    );
}

#[test]
fn a_run_never_links_to_a_session_on_another_host() {
    let remote = remote_host(BOX);
    let mut model = SidebarModel::default();
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![talking(session("a"), "c1")],
        },
    );
    model.apply(
        &remote,
        &DaemonMessage::DispatchRuns {
            runs: vec![run_of("d1", "c1", 10)],
        },
    );
    let tree = model.containers();
    let leaf = find_leaf(&tree, "d1");
    assert_eq!((leaf.depth, leaf.host_session.as_deref()), (0, None));
    assert_eq!(leaf.host, remote);
    assert_eq!(find_leaf(&tree, "a").nested, 0);
}

/// This PC listing `s1` (conversation `c1`, subagents `a1` and `a2`) and
/// `s2` in `r1`, and run `d1` that `s1` dispatched.
fn subagent_fixture() -> Fixture {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![
            with_subagents(
                talking(in_repo("s1", "r1"), "c1"),
                vec![subagent("a1", 1), subagent("a2", 2)],
            ),
            in_repo("s2", "r1"),
        ],
    );
    fixture.runs = vec![run_of("d1", "c1", 10)];
    fixture
}

#[test]
fn a_sessions_subagents_nest_under_it_before_its_runs() {
    let tree = subagent_fixture().build();
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [
            row("s1", 0, None),
            row("a1", 1, Some("s1")),
            row("a2", 2, Some("s1")),
            row("d1", 1, Some("s1")),
            row("s2", 0, None),
        ]
    );
    let host = find_leaf(&tree, "s1");
    assert_eq!((host.nested, host.nested_subagents), (3, 2));
    assert_eq!(find_leaf(&tree, "a1").kind, LeafKind::Subagent);
    assert_eq!(find_leaf(&tree, "s2").nested_subagents, 0);
}

/// `fixture`'s tree, with finished subagent rows shown or hidden.
fn build_with(fixture: &Fixture, show_finished: bool) -> Vec<Container> {
    build_containers(&TreeInputs {
        repos: &fixture.repos,
        workspaces: &fixture.workspaces,
        sessions: &fixture.sessions,
        agents: &[],
        label_agents: &[],
        container_order: &fixture.container_order,
        session_order: &fixture.session_order,
        attention: &HashSet::new(),
        unseen: &HashSet::new(),
        collapsed: &fixture.collapsed,
        runs: &fixture.runs,
        show_finished_subagents: show_finished,
    })
}

#[test]
fn finished_subagents_hide_when_the_setting_is_off() {
    let mut fixture = subagent_fixture();
    fixture.sessions[0].subagents = vec![subagent("a1", 1)];
    fixture.sessions[0].subagents[0].state = AgentState::Finished;
    let tree = build_with(&fixture, false);
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [
            row("s1", 0, None),
            row("d1", 1, Some("s1")),
            row("s2", 0, None),
        ]
    );
    let host = find_leaf(&tree, "s1");
    assert_eq!(
        (host.nested, host.nested_subagents),
        (1, 0),
        "only the run is nested and counted"
    );

    fixture.sessions[0].subagents[0].state = AgentState::Running;
    let tree = build_with(&fixture, false);
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [
            row("s1", 0, None),
            row("a1", 1, Some("s1")),
            row("d1", 1, Some("s1")),
            row("s2", 0, None),
        ]
    );
    let host = find_leaf(&tree, "s1");
    assert_eq!(
        (host.nested, host.nested_subagents),
        (2, 1),
        "a running one stays and is counted"
    );
}

#[test]
fn a_nested_subagent_keeps_its_depth_up_to_three() {
    let mut fixture = subagent_fixture();
    fixture.sessions[0].subagents = vec![subagent("a1", 1), subagent("a2", 2), subagent("a3", 3)];
    assert_eq!(
        nesting(&fixture.build(), "repo:r1"),
        [
            row("s1", 0, None),
            row("a1", 1, Some("s1")),
            row("a2", 2, Some("s1")),
            row("a3", 3, Some("s1")),
            row("d1", 1, Some("s1")),
            row("s2", 0, None),
        ]
    );
}

#[test]
fn a_deeper_subagent_draws_at_depth_three() {
    let mut fixture = subagent_fixture();
    fixture.sessions[0].subagents = vec![subagent("a1", 1), subagent("deep", 5)];
    assert_eq!(
        nesting(&fixture.build(), "repo:r1"),
        [
            row("s1", 0, None),
            row("a1", 1, Some("s1")),
            row("deep", 3, Some("s1")),
            row("d1", 1, Some("s1")),
            row("s2", 0, None),
        ]
    );
}

#[test]
fn the_hosts_fold_counts_and_hides_its_subagents_and_runs() {
    let mut fixture = subagent_fixture();
    fixture
        .collapsed
        .insert(session_fold_key(&HostKey::Local, "s1"));
    let tree = fixture.build();
    let host = find_leaf(&tree, "s1");
    assert_eq!((host.nested, host.nested_subagents), (3, 2));
    assert!(
        host.collapsed,
        "a folded host draws none of the rows nested under it"
    );
    assert!(
        !find_leaf(&tree, "s2").collapsed,
        "the other session stays open"
    );
    assert_eq!(
        nesting(&tree, "repo:r1").len(),
        5,
        "its subagents and its run both sit in its container"
    );
}

/// This PC listing `s1` (conversation `c1`, subagents `a1` and `a2`) and
/// `s2`, and run `d1` that `s1` dispatched.
fn subagent_tabs_model() -> SidebarModel {
    let mut model = SidebarModel::default();
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![
                with_subagents(
                    talking(session("s1"), "c1"),
                    vec![subagent("a1", 1), subagent("a2", 1)],
                ),
                session("s2"),
            ],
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
fn in_the_tabs_view_a_subagent_nests_under_its_bound_host() {
    let model = subagent_tabs_model();
    let tree = model.tab_containers(&[
        tab("t1", &pane("p1", Some("s1"))),
        tab("t2", &pane("p2", Some("s1"))),
    ]);
    let want = [
        row("s1", 0, None),
        row("a1", 1, Some("s1")),
        row("a2", 1, Some("s1")),
        row("d1", 1, Some("s1")),
    ];
    assert_eq!(nesting(&tree, "tab:t1"), want, "each tab that shows it");
    assert_eq!(nesting(&tree, "tab:t2"), want);
    assert_eq!(nesting(&tree, "unbound"), [row("s2", 0, None)]);
    let host = find_leaf(&tree, "s1");
    assert_eq!((host.nested, host.nested_subagents), (3, 2));
}

#[test]
fn in_the_tabs_view_a_subagent_of_an_unbound_host_is_not_listed() {
    let model = subagent_tabs_model();
    let grid = split2(
        pane("p1", Some("s2")),
        follow_subagent_pane("p2", "s1", "a1"),
    );
    let tree = model.tab_containers(&[tab("t1", &grid)]);
    assert!(
        tree.iter().flat_map(|c| &c.leaves).all(|l| l.id != "a1"),
        "the subagent is in no container, even while a pane follows it"
    );
    assert_eq!(nesting(&tree, "tab:t1"), [row("s2", 0, None)]);
    assert_eq!(nesting(&tree, "unbound"), [row("s1", 0, None)]);
}

/// This PC listing `s1` (conversation `c1`) and `s2` in `r1`, and run
/// `d1` that `s1` dispatched, carrying `subagents`.
fn run_subagent_fixture(subagents: Vec<SubagentSnapshot>) -> Fixture {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![talking(in_repo("s1", "r1"), "c1"), in_repo("s2", "r1")],
    );
    let mut run = run_of("d1", "c1", 10);
    run.subagents = subagents;
    fixture.runs = vec![run];
    fixture
}

#[test]
fn a_hosted_runs_subagents_follow_its_run_one_level_deeper() {
    let tree = run_subagent_fixture(vec![subagent("r1a", 1), subagent("r1b", 2)]).build();
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [
            row("s1", 0, None),
            row("d1", 1, Some("s1")),
            row("r1a", 2, Some("s1")),
            row("r1b", 3, Some("s1")),
            row("s2", 0, None),
        ]
    );
    for id in ["r1a", "r1b"] {
        let leaf = find_leaf(&tree, id);
        assert_eq!(leaf.kind, LeafKind::Subagent);
        assert_eq!(leaf.run_id.as_deref(), Some("d1"));
        assert_eq!(leaf.host_session.as_deref(), Some("s1"));
    }
    assert_eq!(
        find_leaf(&tree, "d1").run_id,
        None,
        "the run's own row is no run's subagent"
    );
}

#[test]
fn a_run_subagent_deeper_than_the_clamp_draws_at_three() {
    let tree = run_subagent_fixture(vec![subagent("deep", 3)]).build();
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [
            row("s1", 0, None),
            row("d1", 1, Some("s1")),
            row("deep", 3, Some("s1")),
            row("s2", 0, None),
        ]
    );
}

#[test]
fn the_hosts_counts_include_its_runs_subagents() {
    let tree = run_subagent_fixture(vec![subagent("r1a", 1), subagent("r1b", 2)]).build();
    let host = find_leaf(&tree, "s1");
    assert_eq!((host.nested, host.nested_subagents), (3, 2));
    assert_eq!(find_leaf(&tree, "s2").nested, 0);
}

#[test]
fn folding_the_host_hides_its_runs_subagents() {
    let mut fixture = run_subagent_fixture(vec![subagent("r1a", 1), subagent("r1b", 2)]);
    fixture
        .collapsed
        .insert(session_fold_key(&HostKey::Local, "s1"));
    let tree = fixture.build();
    assert!(
        find_leaf(&tree, "s1").collapsed,
        "a folded host draws none of the rows nested under it"
    );
    let nested: Vec<&str> = tree
        .iter()
        .flat_map(|c| &c.leaves)
        .filter(|leaf| leaf.host_session.as_deref() == Some("s1"))
        .map(|leaf| leaf.id.as_str())
        .collect();
    assert_eq!(
        nested,
        ["d1", "r1a", "r1b"],
        "the run's subagents nest under the host's fold with its run"
    );
}

#[test]
fn an_unhosted_runs_subagents_follow_it_at_depth_one() {
    let mut fixture = Fixture::new(
        vec![repo("r1", "X:\\r1")],
        Vec::new(),
        vec![in_repo("s1", "r1"), in_repo("s2", "r1")],
    );
    let mut run = run("d1", "X:\\r1", Some("X:\\r1"), 10, Run::Working);
    run.subagents = vec![subagent("r1a", 1), subagent("r1b", 2)];
    fixture.runs = vec![run];
    let tree = fixture.build();
    assert_eq!(
        nesting(&tree, "repo:r1"),
        [
            row("s1", 0, None),
            row("s2", 0, None),
            row("d1", 0, None),
            row("r1a", 1, None),
            row("r1b", 2, None),
        ]
    );
    let leaf = find_leaf(&tree, "r1a");
    assert_eq!(leaf.run_id.as_deref(), Some("d1"));
    assert_eq!(leaf.host_session, None);
}

#[test]
fn the_tabs_view_nests_a_runs_subagents_under_a_bound_host() {
    let mut model = SidebarModel::default();
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![talking(session("s1"), "c1"), session("s2")],
        },
    );
    let mut run = run_of("d1", "c1", 10);
    run.subagents = vec![subagent("r1a", 1), subagent("r1b", 2)];
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns { runs: vec![run] },
    );
    let tree = model.tab_containers(&[
        tab("t1", &pane("p1", Some("s1"))),
        tab("t2", &pane("p2", Some("s1"))),
    ]);
    let want = [
        row("s1", 0, None),
        row("d1", 1, Some("s1")),
        row("r1a", 2, Some("s1")),
        row("r1b", 3, Some("s1")),
    ];
    assert_eq!(nesting(&tree, "tab:t1"), want, "each tab that shows it");
    assert_eq!(nesting(&tree, "tab:t2"), want);
    assert_eq!(nesting(&tree, "unbound"), [row("s2", 0, None)]);
    assert_eq!(find_leaf(&tree, "r1a").run_id.as_deref(), Some("d1"));
}

#[test]
fn a_followed_unhosted_run_lists_its_subagents_in_its_tab() {
    let mut model = SidebarModel::default();
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![session("s1")],
        },
    );
    let mut run = run("d1", "X:\\r1", Some("X:\\r1"), 10, Run::Working);
    run.subagents = vec![subagent("r1a", 1), subagent("r1b", 2)];
    model.apply(
        &HostKey::Local,
        &DaemonMessage::DispatchRuns { runs: vec![run] },
    );
    let grid = GridNode::Pane {
        pane_id: "p1".to_owned(),
        session_id: None,
        host: None,
        follow: Some(PaneFollow::DispatchRun {
            run_id: "d1".to_owned(),
        }),
    };
    let tree = model.tab_containers(&[tab("t1", &grid)]);
    assert_eq!(
        nesting(&tree, "tab:t1"),
        [row("d1", 0, None), row("r1a", 1, None), row("r1b", 2, None),],
        "a followed run's subagents follow it in its tab"
    );
}
