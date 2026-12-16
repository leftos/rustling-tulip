//! Which target the dialog opens on, the git choices it shows for it, and a
//! refused spawn submitted again.

use super::*;

#[test]
fn a_git_repo_shows_the_worktree_and_branch_choices() {
    assert!(open_repo(repo("r1")).git_choices_shown());
}

#[test]
fn a_folder_hides_the_worktree_and_branch_choices() {
    assert!(!open_repo(plain("r3")).git_choices_shown());
}

#[test]
fn a_repo_the_host_does_not_list_keeps_the_choices() {
    let mut form = open_repo(repo("r1"));
    form.hosts[0].repos.clear();
    assert!(form.git_choices_shown(), "nothing says it is a folder");
}

#[test]
fn a_workspace_shows_the_choices_while_one_member_is_git() {
    let setup = Setup {
        repos: vec![plain("r3"), repo("r1")],
        workspaces: vec![workspace("w1", &["r3", "r1"]), workspace("w2", &["r3"])],
        focused: Some(session_in(Some("r3"), Some("w1"))),
        ..Setup::repos(Vec::new())
    };
    let mut cache = BranchCache::default();
    let (mut form, _) = setup.open(&mut cache);
    assert!(form.git_choices_shown(), "r1 is a git member");
    assert_eq!(
        form.defaults_repo().map(|r| r.id.clone()),
        Some("r1".to_owned()),
        "the first git member seeds the branch fields"
    );

    form.load_target(
        Target::workspace(&HostKey::Local, "w2"),
        &mut cache,
        Instant::now(),
    );
    assert!(!form.git_choices_shown(), "no member is a git repo");
}

#[test]
fn a_folder_spawn_needs_no_branch_name() {
    let folder = open_repo(plain("r3"));
    assert_eq!(folder.branch(), "", "no branch is seeded for a folder");
    assert!(folder.can_submit(), "Spawn can go without one");

    let git = open_repo(repo("r1"));
    assert_eq!(git.branch(), "", "a git repo waits for its suggestion");
    assert!(!git.can_submit(), "and Spawn waits with it");
}

#[test]
fn a_refused_spawn_can_be_submitted_again() {
    let mut form = open_repo(repo("r1"));
    form.edit_branch("feat", &mut BranchCache::default());
    submission(press(&mut form, &Control::Submit));
    assert!(
        matches!(press(&mut form, &Control::Submit), Outcome::Stay(sent) if sent.is_empty()),
        "a spawn goes once"
    );

    form.reopen_submit();

    let again = submission(press(&mut form, &Control::Submit));
    assert!(
        matches!(&again.request.target, SpawnTarget::Single { branch_name, .. } if branch_name == "feat"),
        "the fields kept what they held"
    );
}

#[test]
fn initial_target_is_focused_panes_repo() {
    let repos = vec![repo("r1"), repo("r2")];
    let workspaces = vec![workspace("w1", &["r1", "r2"])];
    let hosts = [this_pc(repos, workspaces)];
    let focused = session_in(Some("r2"), None);
    assert_eq!(
        initial_target(None, Some((&HostKey::Local, &focused)), &hosts),
        Some(Target::repo(&HostKey::Local, "r2"))
    );
    let in_workspace = session_in(Some("r1"), Some("w1"));
    assert_eq!(
        initial_target(None, Some((&HostKey::Local, &in_workspace)), &hosts),
        Some(Target::workspace(&HostKey::Local, "w1")),
        "a workspace session preselects its workspace"
    );
}

#[test]
fn initial_target_falls_back_to_first_workspace_then_repo() {
    let repos = vec![repo("r1"), repo("r2")];
    let workspaces = vec![workspace("w1", &["r1"]), workspace("w2", &["r2"])];
    let stranger = session_in(Some("gone"), None);
    assert_eq!(
        initial_target(
            None,
            Some((&HostKey::Local, &stranger)),
            &[this_pc(repos.clone(), workspaces)]
        ),
        Some(Target::workspace(&HostKey::Local, "w1")),
        "an unregistered repo falls back"
    );
    assert_eq!(
        initial_target(None, None, &[this_pc(repos, Vec::new())]),
        Some(Target::repo(&HostKey::Local, "r1"))
    );
    assert_eq!(
        initial_target(None, None, &[this_pc(Vec::new(), Vec::new())]),
        None
    );
}

#[test]
fn a_preselected_target_wins_over_the_focused_session() {
    let hosts = [
        this_pc(vec![repo("r1"), repo("r2")], vec![workspace("w1", &["r1"])]),
        box_inputs(&["r9"], agent_registry::descriptors(), BTreeMap::new()),
    ];
    let focused = session_in(Some("r1"), None);
    let focused = Some((&HostKey::Local, &focused));
    for preselected in [
        Target::repo(&HostKey::Local, "r2"),
        Target::workspace(&HostKey::Local, "w1"),
        Target::repo(&box_host(), "r9"),
    ] {
        assert_eq!(
            initial_target(Some(&preselected), focused, &hosts),
            Some(preselected.clone())
        );
    }
    assert_eq!(
        initial_target(None, focused, &hosts),
        Some(Target::repo(&HostKey::Local, "r1")),
        "with no preselection, the focused session's repo"
    );
}

#[test]
fn an_offline_or_unregistered_preselection_falls_back() {
    let mut offline = box_inputs(&["r9"], agent_registry::descriptors(), BTreeMap::new());
    offline.offline = true;
    let hosts = [this_pc(vec![repo("r1")], Vec::new()), offline];
    let focused = session_in(Some("r1"), None);
    let focused = Some((&HostKey::Local, &focused));
    let today = Some(Target::repo(&HostKey::Local, "r1"));
    for preselected in [
        Target::repo(&box_host(), "r9"),
        Target::repo(&HostKey::Local, "gone"),
        Target::workspace(&HostKey::Local, "gone"),
    ] {
        assert_eq!(
            initial_target(Some(&preselected), focused, &hosts),
            today,
            "{preselected:?} falls back to today's order"
        );
    }
}

#[test]
fn a_lock_ignores_the_preselection() {
    let hosts = [this_pc(vec![repo("r1"), repo("r2")], Vec::new())];
    let preselected = Target::repo(&HostKey::Local, "r2");
    let pinned = Lock::for_target(Target::repo(&HostKey::Local, "r1"));
    let opened = opening_lock(Some(&preselected), None, &hosts, Some(pinned));
    assert_eq!(
        opened.map(|(target, ..)| target),
        Some(Target::repo(&HostKey::Local, "r1")),
        "a target lock wins"
    );
    let tab = Lock::for_tab("t1".to_owned());
    let opened = opening_lock(Some(&preselected), None, &hosts, Some(tab));
    assert_eq!(
        opened.map(|(target, ..)| target),
        Some(Target::repo(&HostKey::Local, "r1")),
        "a tab lock opens on today's order"
    );
    let opened = opening_lock(Some(&preselected), None, &hosts, None);
    assert_eq!(opened.map(|(target, ..)| target), Some(preselected));
}

#[test]
fn initial_target_follows_the_focused_panes_host() {
    let hosts = [
        this_pc(vec![repo("r1")], Vec::new()),
        box_inputs(&["r1"], agent_registry::descriptors(), BTreeMap::new()),
    ];
    let focused = session_in(Some("r1"), None);
    assert_eq!(
        initial_target(None, Some((&box_host(), &focused)), &hosts),
        Some(Target::repo(&box_host(), "r1")),
        "the remote pane's repo, on the remote host, though This PC holds the same id"
    );
    assert_eq!(
        initial_target(None, Some((&HostKey::Local, &focused)), &hosts),
        Some(Target::repo(&HostKey::Local, "r1"))
    );
    let only_remote = [
        this_pc(Vec::new(), Vec::new()),
        box_inputs(&["r9"], agent_registry::descriptors(), BTreeMap::new()),
    ];
    assert_eq!(
        initial_target(None, None, &only_remote),
        Some(Target::repo(&box_host(), "r9")),
        "with no repo on This PC, the first target of another host"
    );
}
