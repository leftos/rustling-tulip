//! The local order before the daemon's echo, two hosts in the tabs view, and
//! the host groups.

use super::*;

/// Repos `r1` and `r2` holding sessions `a`, `b` (in `r1`) and the empty
/// workspace `w1`.
fn ordered_model() -> SidebarModel {
    let mut model = SidebarModel::new(UiState::default());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:\\r1"), repo("r2", "D:\\r2")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Workspaces {
            workspaces: vec![workspace("w1", &[])],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("a", "r1"), in_repo("b", "r1")],
        },
    );
    model
}

#[test]
fn local_order_of_containers_shows_before_any_echo() {
    let mut model = ordered_model();
    assert_eq!(keys(&model.containers()), ["ws:w1", "repo:r1", "repo:r2"]);

    model.reorder_containers_local(
        &crate::target::HostKey::Local,
        &refs(&[("r2", true), ("w1", false), ("r1", true)]),
    );
    assert_eq!(
        keys(&model.containers()),
        ["repo:r2", "ws:w1", "repo:r1"],
        "the new order shows with no broadcast"
    );

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("a", "r1"), in_repo("b", "r1")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:\\r1"), repo("r2", "D:\\r2")],
        },
    );
    assert_eq!(
        keys(&model.containers()),
        ["repo:r2", "ws:w1", "repo:r1"],
        "unrelated messages leave the local order"
    );
}

#[test]
fn local_order_of_sessions_shows_before_any_echo() {
    let mut model = ordered_model();
    assert_eq!(leaf_ids(&model.containers(), "repo:r1"), ["a", "b"]);

    model.reorder_sessions_local(
        &crate::target::HostKey::Local,
        "r1",
        &["b".to_owned(), "a".to_owned()],
    );
    assert_eq!(
        leaf_ids(&model.containers(), "repo:r1"),
        ["b", "a"],
        "the new order shows with no broadcast"
    );

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionUpdated {
            session: in_repo("a", "r1"),
            request_id: None,
        },
    );
    assert_eq!(
        leaf_ids(&model.containers(), "repo:r1"),
        ["b", "a"],
        "a session update leaves the local order"
    );
}

#[test]
fn local_order_echo_with_the_same_order_changes_nothing() {
    let mut model = ordered_model();
    let ordered = refs(&[("r2", true), ("r1", true), ("w1", false)]);
    model.reorder_containers_local(&crate::target::HostKey::Local, &ordered);
    model.reorder_sessions_local(
        &crate::target::HostKey::Local,
        "r1",
        &["b".to_owned(), "a".to_owned()],
    );
    let before = model.containers();

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::ContainersReordered { ordered },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionsReordered {
            container_id: "r1".to_owned(),
            ordered_ids: vec!["b".to_owned(), "a".to_owned()],
        },
    );
    assert_eq!(model.containers(), before);
}

#[test]
fn local_order_gives_way_to_an_echo_that_disagrees() {
    let mut model = ordered_model();
    model.reorder_containers_local(
        &crate::target::HostKey::Local,
        &refs(&[("r2", true), ("r1", true)]),
    );
    model.reorder_sessions_local(
        &crate::target::HostKey::Local,
        "r1",
        &["b".to_owned(), "a".to_owned()],
    );

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::ContainersReordered {
            ordered: refs(&[("r1", true), ("w1", false)]),
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionsReordered {
            container_id: "r1".to_owned(),
            ordered_ids: vec!["a".to_owned(), "b".to_owned()],
        },
    );
    let containers = model.containers();
    assert_eq!(keys(&containers), ["repo:r1", "ws:w1", "repo:r2"]);
    assert_eq!(leaf_ids(&containers, "repo:r1"), ["a", "b"]);
}

#[test]
fn local_order_tab_view_honours_the_session_order() {
    let mut model = ordered_model();
    let tabs = [tab(
        "t1",
        &crate::tabs::tests::split(
            SplitDirection::Horizontal,
            0.5,
            pane("p1", Some("a")),
            pane("p2", Some("b")),
        ),
    )];
    assert_eq!(
        leaf_ids(&model.tab_containers(&tabs), "tab:t1"),
        ["a", "b"],
        "pane order without a manual order"
    );

    model.reorder_sessions_local(
        &crate::target::HostKey::Local,
        "t1",
        &["b".to_owned(), "a".to_owned()],
    );
    assert_eq!(leaf_ids(&model.tab_containers(&tabs), "tab:t1"), ["b", "a"]);

    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionsReordered {
            container_id: "t1".to_owned(),
            ordered_ids: vec!["a".to_owned(), "b".to_owned()],
        },
    );
    assert_eq!(
        leaf_ids(&model.tab_containers(&tabs), "tab:t1"),
        ["a", "b"],
        "the daemon's order applies by tab id"
    );
}

#[test]
fn tab_view_lists_a_remote_panes_session_with_its_host() {
    let model = two_host_model(&["a"], &["b"]);
    let t1 = tab(
        "t1",
        &split2(
            pane("p1", Some("a")),
            crate::tabs::tests::pane_on("p2", Some("b"), BOX),
        ),
    );
    let tree = model.tab_containers(&[t1]);
    assert_eq!(
        leaf_hosts(&tree, "tab:t1"),
        [
            ("a".to_owned(), HostKey::Local),
            ("b".to_owned(), remote_host(BOX))
        ]
    );
}

#[test]
fn tab_view_keeps_two_hosts_sessions_with_one_id() {
    let model = two_host_model(&["a"], &["a"]);
    let t1 = tab(
        "t1",
        &split2(
            pane("p1", Some("a")),
            crate::tabs::tests::pane_on("p2", Some("a"), BOX),
        ),
    );
    let tree = model.tab_containers(&[t1]);
    assert_eq!(
        leaf_hosts(&tree, "tab:t1"),
        [
            ("a".to_owned(), HostKey::Local),
            ("a".to_owned(), remote_host(BOX))
        ],
        "one leaf per host"
    );
}

#[test]
fn tab_container_rolls_up_a_remote_sessions_attention() {
    let mut model = two_host_model(&["a"], &["b"]);
    model.apply(
        &remote_host(BOX),
        &DaemonMessage::Attention {
            session_id: "b".to_owned(),
            reason: AttentionReason::AwaitingInput,
        },
    );
    let t1 = tab(
        "t1",
        &split2(
            pane("p1", Some("a")),
            crate::tabs::tests::pane_on("p2", Some("b"), BOX),
        ),
    );
    let tree = model.tab_containers(&[t1]);
    let t1 = tree.iter().find(|c| c.key == "tab:t1").expect("tab:t1");
    assert!(t1.attention, "the remote b's attention marks its tab");
}

#[test]
fn tab_order_orders_local_leaves_and_puts_remote_ones_after() {
    let mut model = two_host_model(&["a", "c"], &["b"]);
    model.reorder_sessions_local(&HostKey::Local, "t1", &["c".to_owned(), "a".to_owned()]);
    let t1 = tab(
        "t1",
        &split2(
            crate::tabs::tests::pane_on("p1", Some("b"), BOX),
            split2(pane("p2", Some("a")), pane("p3", Some("c"))),
        ),
    );
    assert_eq!(
        leaf_hosts(&model.tab_containers(&[t1]), "tab:t1"),
        [
            ("c".to_owned(), HostKey::Local),
            ("a".to_owned(), HostKey::Local),
            ("b".to_owned(), remote_host(BOX))
        ]
    );
}

#[test]
fn unbound_keeps_only_this_pcs_sessions() {
    let model = two_host_model(&["a", "u"], &["b", "r"]);
    let t1 = tab(
        "t1",
        &split2(
            pane("p1", Some("a")),
            crate::tabs::tests::pane_on("p2", Some("b"), BOX),
        ),
    );
    let tree = model.tab_containers(&[t1]);
    assert_eq!(leaf_ids(&tree, "unbound"), ["u"]);
    assert!(
        tree.iter()
            .flat_map(|c| &c.leaves)
            .all(|l| !(l.id == "r" && l.host == remote_host(BOX))),
        "the remote r no pane shows is in no container"
    );
}

fn group_names(groups: &[HostGroup]) -> Vec<(HostKey, &str)> {
    groups
        .iter()
        .map(|group| (group.host.clone(), group.label.as_str()))
        .collect()
}

fn repos_msg(ids: &[&str]) -> DaemonMessage {
    DaemonMessage::Repos {
        repos: ids.iter().map(|id| repo(id, &format!("C:/{id}"))).collect(),
    }
}

#[test]
fn host_groups_are_empty_with_this_pc_alone() {
    let mut model = SidebarModel::default();
    model.apply(&HostKey::Local, &repos_msg(&["r1"]));
    assert!(model.host_groups().is_empty(), "no saved host: no groups");

    model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));
    assert!(
        model.host_groups().is_empty(),
        "a connected host that is not saved does not make a second configured host"
    );
}

#[test]
fn host_groups_leave_this_pc_out_once_it_is_hidden() {
    let mut model = SidebarModel::default();
    model.set_saved_hosts(vec![saved(BOX)]);
    model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));
    model.apply(&HostKey::Local, &repos_msg(&["r1"]));
    model.hide_this_pc();

    assert_eq!(
        group_names(&model.host_groups()),
        [(remote_host(BOX), "box")]
    );
}

#[test]
fn host_groups_put_this_pc_first_then_saved_order() {
    let den = "den.tail1234.ts.net";
    let mut off = saved("off.tail1234.ts.net");
    off.enabled = false;
    let mut model = SidebarModel::default();
    model.set_saved_hosts(vec![saved(den), saved(BOX), off]);
    model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));
    model.apply(&remote_host(den), &sessions_msg(&["d1"]));

    let groups = model.host_groups();
    assert_eq!(
        group_names(&groups),
        [
            (HostKey::Local, "This PC"),
            (remote_host(den), "den"),
            (remote_host(BOX), "box"),
            (remote_host("off.tail1234.ts.net"), "off"),
        ],
        "saved order, not the order the hosts first sent a list"
    );
    assert!(
        groups[3].containers.is_empty(),
        "a switched-off host that never sent a list still has its header"
    );
}

#[test]
fn an_unsaved_connected_host_comes_last_by_key() {
    let mut model = SidebarModel::default();
    model.set_saved_hosts(vec![saved(BOX)]);
    model.apply(&remote_host("zed.tail1234.ts.net"), &sessions_msg(&["z1"]));
    model.apply(
        &remote_host("alpha.tail1234.ts.net"),
        &sessions_msg(&["a1"]),
    );
    model.apply(&remote_host(BOX), &sessions_msg(&["b1"]));

    assert_eq!(
        group_names(&model.host_groups()),
        [
            (HostKey::Local, "This PC"),
            (remote_host(BOX), "box"),
            (remote_host("alpha.tail1234.ts.net"), "alpha"),
            (remote_host("zed.tail1234.ts.net"), "zed"),
        ]
    );
}

#[test]
fn the_repo_sort_applies_within_each_host() {
    let remote = remote_host(BOX);
    let mut model = SidebarModel::default();
    model.set_saved_hosts(vec![saved(BOX)]);
    model.set_repo_sort(RepoSort::Active);
    model.apply(&HostKey::Local, &repos_msg(&["ra", "rb"]));
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("a1", "rb")],
        },
    );
    model.apply(&remote, &repos_msg(&["rc", "rd"]));
    model.apply(
        &remote,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("b1", "rd")],
        },
    );

    let groups = model.host_groups();
    let shown: Vec<Vec<&str>> = groups.iter().map(|group| keys(&group.containers)).collect();
    let rd = format!("{BOX}::repo:rd");
    let rc = format!("{BOX}::repo:rc");
    assert_eq!(
        shown,
        [vec!["repo:rb", "repo:ra"], vec![rd.as_str(), rc.as_str()]],
        "each host's active repo leads its own group; no host's row moves into another's"
    );
}

#[test]
fn a_folded_host_keeps_its_container_folds() {
    let remote = remote_host(BOX);
    let detached = format!("{BOX}::detached");
    let mut model = SidebarModel::default();
    model.set_saved_hosts(vec![saved(BOX)]);
    model.apply(
        &remote,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("b1", "gone")],
        },
    );
    model.toggle_container(&detached);

    model.toggle_host(&remote);
    let groups = model.host_groups();
    assert_eq!(
        groups
            .iter()
            .map(|group| group.collapsed)
            .collect::<Vec<_>>(),
        [false, true],
        "only the folded host's header folds"
    );
    assert!(
        model
            .ui_state()
            .collapsed_containers
            .contains(&format!("host:{BOX}")),
        "the fold is kept by the host's key"
    );
    assert!(
        groups[1].containers[0].collapsed,
        "its container stays folded"
    );

    model.toggle_host(&remote);
    let groups = model.host_groups();
    assert!(!groups[1].collapsed, "unfolded again");
    assert_eq!(
        groups[1]
            .containers
            .iter()
            .map(|c| (c.key.as_str(), c.collapsed))
            .collect::<Vec<_>>(),
        [(detached.as_str(), true)],
        "the container's own fold survived the host's"
    );

    model.toggle_host(&HostKey::Local);
    assert!(model.ui_state().collapsed_containers.contains("host:local"));
}

#[test]
fn the_active_filter_keeps_an_empty_hosts_header() {
    let remote = remote_host(BOX);
    let mut model = SidebarModel::default();
    model.set_saved_hosts(vec![saved(BOX)]);
    model.apply(&HostKey::Local, &repos_msg(&["r1"]));
    model.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("a1", "r1")],
        },
    );
    model.apply(&remote, &repos_msg(&["r2"]));
    model.set_repo_filter(RepoFilter::Active);

    let groups = model.host_groups();
    assert_eq!(group_names(&groups).len(), 2, "both headers show");
    assert_eq!(keys(&groups[0].containers), ["repo:r1"]);
    assert_eq!(groups[1].host, remote);
    assert!(
        groups[1].containers.is_empty(),
        "the remote host's idle repo is filtered out, its header stays"
    );
}
