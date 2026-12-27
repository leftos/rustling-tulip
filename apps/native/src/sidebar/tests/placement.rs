//! Which container a session lands in, and the order of the containers.

use super::*;

#[test]
fn workspace_member_repo_gets_no_container() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\src\\r1"), repo("r2", "D:\\src\\r2")],
        vec![workspace("w1", &["r1"])],
        vec![],
    )
    .build();
    assert_eq!(keys(&tree), ["ws:w1", "repo:r2"]);
}

#[test]
fn a_plain_folder_repo_is_tagged_dir() {
    let mut plain = repo("r3", "D:\\src\\r3");
    plain.is_git = false;
    let tree = Fixture::new(vec![repo("r1", "D:\\src\\r1"), plain], vec![], vec![]).build();
    let tag = |key: &str| {
        tree.iter()
            .find(|c| c.key == key)
            .map(|c| (c.kind, c.tag()))
    };
    assert_eq!(tag("repo:r1"), Some((ContainerKind::Repo, "REPO")));
    assert_eq!(
        tag("repo:r3"),
        Some((ContainerKind::Repo, "DIR")),
        "a plain folder keeps the repo kind but reads DIR"
    );
}

#[test]
fn plain_shell_in_repo_cwd_lands_in_repo() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\src\\r1")],
        vec![],
        vec![shell(
            "s",
            Some("D:\\src\\r1\\sub"),
            SessionKind::Standalone,
        )],
    )
    .build();
    assert_eq!(keys(&tree), ["repo:r1"]);
    assert_eq!(leaf_ids(&tree, "repo:r1"), ["s"]);
}

#[test]
fn plain_shell_in_member_repo_cwd_lands_in_workspace() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\src\\r1")],
        vec![workspace("w1", &["r1"])],
        vec![shell("s", Some("D:\\src\\r1"), SessionKind::Single)],
    )
    .build();
    assert_eq!(leaf_ids(&tree, "ws:w1"), ["s"]);
}

#[test]
fn promoted_standalone_shell_in_repo_cwd_lands_in_repo() {
    // A plain shell an agent was typed into: its snapshot reports Interactive.
    let mut s = shell(
        "s",
        Some("X:\\dev\\fm27-commentary"),
        SessionKind::Standalone,
    );
    s.mode = SessionMode::Interactive;
    let tree = Fixture::new(
        vec![repo("r1", "X:\\dev\\fm27-commentary")],
        vec![],
        vec![s],
    )
    .build();
    assert_eq!(leaf_ids(&tree, "repo:r1"), ["s"]);
    assert_eq!(keys(&tree), ["repo:r1"], "no SH header is left behind");
}

#[test]
fn promoted_standalone_shell_in_member_repo_cwd_lands_in_workspace() {
    let mut s = shell("s", Some("D:\\src\\r1"), SessionKind::Standalone);
    s.mode = SessionMode::Interactive;
    let tree = Fixture::new(
        vec![repo("r1", "D:\\src\\r1")],
        vec![workspace("w1", &["r1"])],
        vec![s],
    )
    .build();
    assert_eq!(leaf_ids(&tree, "ws:w1"), ["s"]);
}

#[test]
fn promoted_standalone_shell_in_unregistered_cwd_keeps_its_shell_header() {
    let mut s = shell("s", Some("C:\\elsewhere"), SessionKind::Standalone);
    s.mode = SessionMode::Interactive;
    let tree = Fixture::new(vec![repo("r1", "D:\\src\\r1")], vec![], vec![s]).build();
    assert_eq!(keys(&tree), ["repo:r1", "standalone:s"]);
    assert_eq!(leaf_ids(&tree, "standalone:s"), ["s"]);
}

#[test]
fn longest_repo_prefix_wins() {
    let repos = [repo("outer", "D:\\src"), repo("inner", "D:\\src\\inner")];
    let home = find_container_for_cwd("D:\\src\\inner\\x", &repos, &[], &HashSet::new());
    assert_eq!(home, CwdHome::Repo("inner".to_owned()));
    let sibling = find_container_for_cwd("D:\\src\\innerx", &repos, &[], &HashSet::new());
    assert_eq!(sibling, CwdHome::Repo("outer".to_owned()));
}

#[test]
fn cwd_match_ignores_case_and_separator_style() {
    let repos = [repo("r1", "D:\\Src\\R1")];
    let home = find_container_for_cwd("d:/src/r1/deep", &repos, &[], &HashSet::new());
    assert_eq!(home, CwdHome::Repo("r1".to_owned()));
}

#[test]
fn unmatched_standalone_shell_gets_sh() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\src\\r1")],
        vec![],
        vec![shell("s", Some("C:\\elsewhere"), SessionKind::Standalone)],
    )
    .build();
    let sh = tree.iter().find(|c| c.key == "standalone:s").expect("SH");
    assert_eq!(sh.kind, ContainerKind::Shell);
    assert_eq!(sh.name, "elsewhere");
}

#[test]
fn standalone_session_without_cwd_gets_sh() {
    let tree = Fixture::new(
        vec![],
        vec![],
        vec![shell("s", None, SessionKind::Standalone)],
    )
    .build();
    assert_eq!(keys(&tree), ["standalone:s"]);
}

#[test]
fn unmatched_non_standalone_shell_gets_dir() {
    let tree = Fixture::new(
        vec![],
        vec![],
        vec![shell("s", Some("C:/elsewhere/proj/"), SessionKind::Single)],
    )
    .build();
    let dir = tree.first().expect("DIR");
    assert_eq!(dir.key, "cwd:C:\\elsewhere\\proj");
    assert_eq!(dir.kind, ContainerKind::Dir);
    assert_eq!(dir.name, "proj");
    assert_eq!(dir.id, "C:\\elsewhere\\proj");
}

#[test]
fn dir_container_banner_path_is_its_normalized_id() {
    let tree = Fixture::new(
        vec![],
        vec![],
        vec![shell("s", Some("C:/elsewhere/proj/"), SessionKind::Single)],
    )
    .build();
    let dir = tree.first().expect("DIR");
    assert_eq!(dir.kind, ContainerKind::Dir);
    assert_eq!(dir.path.as_deref(), Some("C:\\elsewhere\\proj"));
}

#[test]
fn shell_container_banner_path_is_its_session_cwd() {
    let tree = Fixture::new(
        vec![],
        vec![],
        vec![shell("s", Some("C:\\elsewhere"), SessionKind::Standalone)],
    )
    .build();
    let sh = tree.first().expect("SH");
    assert_eq!(sh.kind, ContainerKind::Shell);
    assert_eq!(sh.path.as_deref(), Some("C:\\elsewhere"));

    let forward = Fixture::new(
        vec![],
        vec![],
        vec![shell(
            "s",
            Some("C:/elsewhere/proj"),
            SessionKind::Standalone,
        )],
    )
    .build();
    assert_eq!(
        forward.first().expect("SH").path.as_deref(),
        Some("C:\\elsewhere\\proj"),
        "a forward-slash cwd is normalized like a DIR's id"
    );
}

#[test]
fn shell_container_without_a_cwd_has_no_banner_path() {
    let tree = Fixture::new(
        vec![],
        vec![],
        vec![shell("s", None, SessionKind::Standalone)],
    )
    .build();
    assert_eq!(tree.first().expect("SH").path, None);
}

#[test]
fn repo_workspace_and_tab_containers_have_no_banner_path() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\src\\r1")],
        vec![workspace("w1", &[])],
        vec![],
    )
    .build();
    assert_eq!(keys(&tree), ["ws:w1", "repo:r1"]);
    assert!(tree.iter().all(|c| c.path.is_none()));

    let tabs = [tab("t1", &pane("p1", Some("s1")))];
    let tab_tree = build_tab_containers(
        &tabs,
        &[TabHost {
            host: &HostKey::Local,
            sessions: &[session("s1")],
            runs: &[],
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
    let tab_container = tab_tree.first().expect("TAB");
    assert_eq!(tab_container.kind, ContainerKind::Tab);
    assert_eq!(tab_container.path, None);
}

#[test]
fn unregistered_workspace_goes_to_detached() {
    let mut s = session("s");
    s.kind = SessionKind::Workspace;
    s.workspace_id = Some("gone".to_owned());
    let tree = Fixture::new(vec![], vec![workspace("w1", &[])], vec![s]).build();
    assert_eq!(keys(&tree), ["ws:w1", "detached"]);
    assert_eq!(leaf_ids(&tree, "detached"), ["s"]);
}

#[test]
fn registered_workspace_session_lands_in_workspace() {
    let mut s = session("s");
    s.workspace_id = Some("w1".to_owned());
    let tree = Fixture::new(vec![], vec![workspace("w1", &[])], vec![s]).build();
    assert_eq!(leaf_ids(&tree, "ws:w1"), ["s"]);
}

#[test]
fn unregistered_repo_goes_to_detached() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\r1")],
        vec![],
        vec![in_repo("a", "r1"), in_repo("b", "gone")],
    )
    .build();
    assert_eq!(leaf_ids(&tree, "repo:r1"), ["a"]);
    assert_eq!(leaf_ids(&tree, "detached"), ["b"]);
}

#[test]
fn session_of_workspace_member_repo_goes_to_detached() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\r1")],
        vec![workspace("w1", &["r1"])],
        vec![in_repo("a", "r1")],
    )
    .build();
    assert_eq!(leaf_ids(&tree, "detached"), ["a"]);
}

#[test]
fn sessions_sort_by_label_then_manual_order() {
    let mut beta = in_repo("b", "r1");
    beta.label = "beta".to_owned();
    let mut alpha = in_repo("a", "r1");
    alpha.label = "Alpha".to_owned();
    let mut gamma = in_repo("g", "r1");
    gamma.label = "gamma".to_owned();
    let mut fixture = Fixture::new(vec![repo("r1", "D:\\r1")], vec![], vec![beta, alpha, gamma]);
    assert_eq!(leaf_ids(&fixture.build(), "repo:r1"), ["a", "b", "g"]);
    fixture
        .session_order
        .insert("r1".to_owned(), vec!["g".to_owned(), "stale".to_owned()]);
    assert_eq!(leaf_ids(&fixture.build(), "repo:r1"), ["g", "a", "b"]);
}

#[test]
fn default_container_order_is_workspaces_then_repos_alphabetically() {
    let tree = Fixture::new(
        vec![repo("rb", "D:\\rb"), repo("Ra", "D:\\ra")],
        vec![workspace("wz", &[]), workspace("wa", &[])],
        vec![],
    )
    .build();
    assert_eq!(keys(&tree), ["ws:wa", "ws:wz", "repo:Ra", "repo:rb"]);
}

#[test]
fn manual_container_order_then_unlisted_appended() {
    let mut fixture = Fixture::new(
        vec![repo("ra", "D:\\ra"), repo("rb", "D:\\rb")],
        vec![workspace("wz", &[])],
        vec![],
    );
    fixture.container_order = vec![
        ContainerRef::Repo("rb".to_owned()),
        ContainerRef::Workspace("wz".to_owned()),
        ContainerRef::Repo("rb".to_owned()),
        ContainerRef::Repo("gone".to_owned()),
    ];
    assert_eq!(keys(&fixture.build()), ["repo:rb", "ws:wz", "repo:ra"]);
}

#[test]
fn sh_then_dir_then_detached_come_last() {
    let tree = Fixture::new(
        vec![repo("r1", "D:\\r1")],
        vec![],
        vec![
            in_repo("gone", "missing"),
            shell("d1", Some("C:\\z\\bbb"), SessionKind::Single),
            shell("d2", Some("C:\\a\\ccc"), SessionKind::Single),
            shell("d3", Some("C:\\m\\aaa"), SessionKind::Single),
            shell("sz", Some("C:\\x\\zed"), SessionKind::Standalone),
            shell("sa", Some("C:\\x\\abc"), SessionKind::Standalone),
            in_repo("a", "r1"),
        ],
    )
    .build();
    assert_eq!(
        keys(&tree),
        [
            "repo:r1",
            "standalone:sa",
            "standalone:sz",
            "cwd:C:\\m\\aaa",
            "cwd:C:\\z\\bbb",
            "cwd:C:\\a\\ccc",
            "detached",
        ]
    );
}

#[test]
fn detached_is_omitted_when_empty() {
    let tree = Fixture::new(vec![repo("r1", "D:\\r1")], vec![], vec![in_repo("a", "r1")]).build();
    assert!(tree.iter().all(|c| c.kind != ContainerKind::Detached));
}

/// A repo registered at a drive or filesystem root, and where folders land
/// under it: the registered paths, the folder, the repo that takes it and
/// every repo it counts for.
type RootCase = (
    &'static [&'static str],
    &'static str,
    Option<usize>,
    &'static [usize],
);

const ROOT_CASES: [RootCase; 7] = [
    (&["D:\\"], "D:\\src\\x", Some(0), &[0]),
    (&["D:/"], "d:\\src", Some(0), &[0]),
    (&["D:\\"], "D:\\", Some(0), &[0]),
    (&["D:\\"], "E:\\src", None, &[]),
    (&["/"], "/home/me", Some(0), &[0]),
    (&["D:\\", "D:\\src"], "D:\\src\\x", Some(1), &[0, 1]),
    (&["D:\\src"], "D:\\srcx", None, &[]),
];

fn root_repos(paths: &[&str]) -> Vec<RepoEntry> {
    paths
        .iter()
        .enumerate()
        .map(|(at, path)| repo(&format!("r{at}"), path))
        .collect()
}

#[test]
fn a_folder_under_a_repo_at_a_root_lands_in_it() {
    for (paths, cwd, expected, _) in ROOT_CASES {
        let repos = root_repos(paths);
        let home = find_container_for_cwd(cwd, &repos, &[], &HashSet::new());
        match expected {
            Some(at) => assert_eq!(home, CwdHome::Repo(format!("r{at}")), "{paths:?} {cwd}"),
            None => assert!(matches!(home, CwdHome::Dir(_)), "{paths:?} {cwd}: {home:?}"),
        }
    }
}

#[test]
fn a_shell_under_a_repo_at_a_root_counts_for_it() {
    for (paths, cwd, _, counted) in ROOT_CASES {
        let repos = root_repos(paths);
        let session = shell("s", Some(cwd), SessionKind::Standalone);
        let active = active_container_keys(&repos, &[], &[session], &[]);
        let expected: Vec<String> = counted.iter().map(|at| format!("repo:r{at}")).collect();
        assert_eq!(sorted_keys(&active), expected, "{paths:?} {cwd}");
    }
}

/// A plain shell and where the tree files it: the registered repos, the
/// worktree of its member `r1` (`None` for a standalone shell with no
/// member), its folder and the container it lands in.
type MemberCase = (
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
    &'static str,
    &'static str,
);

const DRIVE: &[(&str, &str)] = &[("root", "C:\\"), ("r1", "D:\\src\\r1")];

const MEMBER_CASES: [MemberCase; 5] = [
    (
        DRIVE,
        Some("C:\\wt\\r1\\feat"),
        "C:\\wt\\r1\\feat\\sub",
        "repo:r1",
    ),
    (DRIVE, Some("C:\\wt\\r1\\feat"), "C:\\tools", "repo:root"),
    (
        &[("root", "C:\\Users\\me"), ("r1", "D:\\src\\r1")],
        Some("C:\\Users\\me\\wt\\r1"),
        "C:\\Users\\me\\wt\\r1",
        "repo:r1",
    ),
    (
        &[("r1", "D:\\src\\r1"), ("sub", "D:\\src\\r1\\sub")],
        Some("D:\\src\\r1"),
        "D:\\src\\r1\\sub\\x",
        "repo:sub",
    ),
    (&[("root", "D:\\")], None, "D:\\x", "repo:root"),
];

fn member_shell(worktree_path: &str, cwd: &str) -> SessionSnapshot {
    let mut session = in_repo("s", "r1");
    session.mode = SessionMode::PlainShell;
    session.members[0].worktree_path = worktree_path.to_owned();
    session.current_cwd = Some(cwd.to_owned());
    session
}

#[test]
fn a_member_holding_the_cwd_more_deeply_than_the_repo_keeps_the_leaf() {
    for (registered, worktree_path, cwd, expected) in MEMBER_CASES {
        let repos = registered.iter().map(|(id, path)| repo(id, path)).collect();
        let session = match worktree_path {
            Some(path) => member_shell(path, cwd),
            None => shell("s", Some(cwd), SessionKind::Standalone),
        };
        let tree = Fixture::new(repos, vec![], vec![session]).build();
        assert_eq!(leaf_ids(&tree, expected), ["s"], "{registered:?} {cwd}");
    }
}

#[test]
fn a_workspace_shell_in_its_own_worktree_under_a_root_repo_stays_in_the_workspace() {
    let mut session = member_shell("C:\\wt\\r1\\feat", "C:\\wt\\r1\\feat\\sub");
    session.kind = SessionKind::Workspace;
    session.workspace_id = Some("w1".to_owned());
    let repos = DRIVE.iter().map(|(id, path)| repo(id, path)).collect();
    let tree = Fixture::new(repos, vec![workspace("w1", &["r1"])], vec![session]).build();
    assert_eq!(leaf_ids(&tree, "ws:w1"), ["s"]);
}
