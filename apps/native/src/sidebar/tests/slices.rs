//! The per-host slices, header accents, the hovered row and the model's own
//! setters.

use super::*;

#[test]
fn swap_appearance_swaps_only_the_six_fields() {
    let mut model = SidebarModel::new(UiState {
        sidebar_width: 333.0,
        tab_font_sizes: BTreeMap::from([("t1".to_owned(), 17.0)]),
        ..UiState::default()
    });
    let live = model.look();
    let mut other = SavedAppearance {
        terminal_font: FontSettings {
            family: Some("Fira Code".to_owned()),
            size: 15.0,
            weight: 600,
        },
        ui_font_family: Some("Geist".to_owned()),
        ui_text_size: 2,
        ui_font_weight: 500,
        terminal_frame_width: Some(3),
        theme: Some("dracula".to_owned()),
    };
    let swapped_in = other.clone();

    model.swap_appearance(&mut other);

    assert_eq!(model.look(), swapped_in, "the six fields came in");
    assert_eq!(other, live, "the live six went out");
    assert!((model.ui_state().sidebar_width - 333.0).abs() < f32::EPSILON);
    assert_eq!(
        model.ui_state().tab_font_sizes.get("t1").copied(),
        Some(17.0),
        "the rest of the layout stays"
    );
}

#[test]
fn no_hovered_row_once_the_pointer_has_left_the_window() {
    assert_eq!(shown_hovered_row(Some("repo:r1"), false), None);
    assert_eq!(shown_hovered_row(None, false), None);
}

#[test]
fn the_hovered_row_shows_while_the_window_is_hovered() {
    assert_eq!(shown_hovered_row(Some("repo:r1"), true), Some("repo:r1"));
    assert_eq!(shown_hovered_row(None, true), None);
}

#[test]
fn sidebar_keeps_repos_and_workspaces_in_daemon_order() {
    let mut model = SidebarModel::default();
    assert!(model.repos().is_empty() && model.workspaces().is_empty());
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("zeta", "C:/z"), repo("alpha", "C:/a")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Workspaces {
            workspaces: vec![workspace("w2", &["zeta"]), workspace("w1", &["alpha"])],
        },
    );
    let repos: Vec<&str> = model.repos().iter().map(|r| r.id.as_str()).collect();
    let workspaces: Vec<&str> = model.workspaces().iter().map(|w| w.id.as_str()).collect();
    assert_eq!(repos, ["zeta", "alpha"], "not sorted by name");
    assert_eq!(workspaces, ["w2", "w1"]);
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos { repos: Vec::new() },
    );
    assert!(model.repos().is_empty(), "a new snapshot replaces the old");
}

#[test]
fn clear_daemon_state_keeps_the_ui_state() {
    let mut model = SidebarModel::default();
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "C:/r1")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Workspaces {
            workspaces: vec![workspace("w1", &["r1"])],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("s1", "r1")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::SessionsReordered {
            container_id: "r1".to_owned(),
            ordered_ids: vec!["s1".to_owned()],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Attention {
            session_id: "s1".to_owned(),
            reason: AttentionReason::AwaitingInput,
        },
    );
    model.set_focused_session(Some("s1"));
    assert!(model.set_active_tab(Some("t1")), "the UI value is set");

    model.clear_host(&crate::target::HostKey::Local);

    assert!(model.repos().is_empty(), "the old daemon's repos are gone");
    assert!(!model.repos_loaded(), "the next host's list is awaited");
    assert!(model.workspaces().is_empty(), "and its workspaces");
    assert!(model.local_sessions().is_empty(), "and its sessions");
    assert!(
        model.local.session_order.is_empty(),
        "and its session order"
    );
    assert!(model.local.attention.is_empty(), "and its attention marks");
    assert!(model.focused.is_none());
    assert_eq!(
        model.ui_state().active_tab_id.as_deref(),
        Some("t1"),
        "the layout is this PC's and stays"
    );
}

#[test]
fn a_hosts_session_list_replaces_only_its_own_slice() {
    let local = crate::target::HostKey::Local;
    let remote = remote_host("box");
    let mut model = SidebarModel::default();
    model.apply(&local, &sessions_msg(&["a1", "a2"]));
    model.apply(&remote, &sessions_msg(&["b1"]));
    model.apply(&remote, &sessions_msg(&["b2"]));
    model.apply(
        &remote,
        &DaemonMessage::SessionRemoved {
            session_id: "a1".to_owned(),
        },
    );

    assert_eq!(ids(model.local_sessions().iter()), ["a1", "a2"]);
    assert_eq!(ids(model.all_sessions()), ["a1", "a2", "b2"]);
}

#[test]
fn a_hosts_repo_list_leaves_the_other_hosts_repos() {
    let remote = remote_host("box");
    let mut model = SidebarModel::default();
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "C:/r1")],
        },
    );
    model.apply(
        &remote,
        &DaemonMessage::Repos {
            repos: vec![repo("r2", "C:/r2")],
        },
    );

    assert_eq!(model.repos().len(), 1, "This PC's list stays");
    assert_eq!(
        model.find_repo("r1").map(|(host, _)| host),
        Some(crate::target::HostKey::Local)
    );
    assert_eq!(model.find_repo("r2").map(|(host, _)| host), Some(remote));
    assert!(model.find_repo("r3").is_none());
}

#[test]
fn a_remote_hosts_repos_are_loaded_only_once_its_list_arrives() {
    let remote = remote_host("box");
    let mut model = SidebarModel::default();
    model.apply(&remote, &sessions_msg(&["b1"]));

    assert!(
        !model.repos_loaded_of(&remote),
        "a slice made by its session list awaits its repo list"
    );
    model.apply(&remote, &DaemonMessage::Repos { repos: Vec::new() });
    assert!(
        model.repos_loaded_of(&remote),
        "an empty list is still a list that arrived"
    );
    assert!(
        !model.repos_loaded_of(&remote_host("other")),
        "a host that sent nothing has loaded nothing"
    );
}

#[test]
fn find_names_the_host_that_lists_the_item() {
    let remote = remote_host("box");
    let mut model = SidebarModel::default();
    model.apply(&crate::target::HostKey::Local, &sessions_msg(&["a1"]));
    model.apply(&remote, &sessions_msg(&["b1"]));
    model.apply(
        &remote,
        &DaemonMessage::Workspaces {
            workspaces: vec![workspace("w2", &["r2"])],
        },
    );

    assert_eq!(
        model
            .find_session("a1")
            .map(|(host, s)| (host, s.id.as_str())),
        Some((crate::target::HostKey::Local, "a1"))
    );
    assert_eq!(
        model.find_session("b1").map(|(host, _)| host),
        Some(remote.clone())
    );
    assert_eq!(model.session("b1").map(|s| s.id.as_str()), Some("b1"));
    assert_eq!(
        model.find_workspace("w2").map(|(host, _)| host),
        Some(remote)
    );
    assert!(model.find_session("zz").is_none());
}

#[test]
fn all_sessions_go_local_first_then_remotes_in_the_order_they_came() {
    let mut model = SidebarModel::default();
    model.apply(&remote_host("second"), &sessions_msg(&["c1"]));
    model.apply(&remote_host("third"), &sessions_msg(&["d1"]));
    model.apply(&crate::target::HostKey::Local, &sessions_msg(&["a1"]));
    model.apply(&remote_host("second"), &sessions_msg(&["c2"]));

    assert_eq!(ids(model.all_sessions()), ["a1", "c2", "d1"]);
}

#[test]
fn clear_host_forgets_only_that_hosts_slice() {
    let remote = remote_host("box");
    let mut model = SidebarModel::default();
    model.apply(&crate::target::HostKey::Local, &sessions_msg(&["a1"]));
    model.apply(&remote, &sessions_msg(&["b1"]));
    model.apply(&remote_host("other"), &sessions_msg(&["c1"]));
    model.set_agents(&remote, agent_registry::descriptors());

    model.clear_host(&remote);

    assert_eq!(ids(model.all_sessions()), ["a1", "c1"]);
    assert_eq!(model.agents(&remote), [], "its agents went too");
    model.apply(&remote, &sessions_msg(&["b2"]));
    assert_eq!(
        ids(model.all_sessions()),
        ["a1", "b2", "c1"],
        "it keeps its place"
    );
}

#[test]
fn each_host_keeps_its_own_agents() {
    let mut model = SidebarModel::default();
    model.set_agents(
        &crate::target::HostKey::Local,
        agent_registry::descriptors(),
    );

    assert_ne!(model.agents(&crate::target::HostKey::Local), []);
    assert_eq!(model.agents(&remote_host("box")), []);
}

#[test]
fn label_agents_keeps_the_last_list_across_a_disconnect() {
    let host = remote_host("box");
    let mut model = SidebarModel::default();
    let claude = claude_descriptor();
    let test = test_descriptor();

    model.set_agents(&host, vec![claude.clone()]);
    model.set_agents(&host, Vec::new());
    assert_eq!(model.agents(&host), [], "the connection's list is empty");
    assert_eq!(
        model.label_agents(&host),
        [claude],
        "labels keep the last list"
    );

    model.set_agents(&host, vec![test.clone()]);
    assert_eq!(
        model.label_agents(&host),
        [test],
        "a new connection's list wins"
    );

    model.clear_host(&host);
    assert_eq!(model.agents(&host), [], "its agents went too");
    assert_eq!(model.label_agents(&host), [], "and the last list with them");
}

#[test]
fn a_remote_hosts_container_keys_carry_its_host_key() {
    let remote = remote_host("box");
    let mut model = SidebarModel::default();
    let detached = DaemonMessage::Sessions {
        sessions: vec![in_repo("a1", "gone")],
    };
    model.apply(&crate::target::HostKey::Local, &detached);
    model.apply(
        &remote,
        &DaemonMessage::Sessions {
            sessions: vec![in_repo("b1", "gone")],
        },
    );
    model.toggle_container("box::detached");

    let containers = model.containers();
    assert_eq!(keys(&containers), ["detached", "box::detached"]);
    let folded: Vec<bool> = containers.iter().map(|c| c.collapsed).collect();
    assert_eq!(
        folded,
        [false, true],
        "each host's row folds by its own key"
    );
    assert_eq!(
        host_container_key(&crate::target::HostKey::Local, "cwd:C:/x"),
        "cwd:C:/x"
    );
    assert_eq!(host_container_key(&remote, "cwd:C:/x"), "box::cwd:C:/x");
}

/// A Repos-view header of `kind` for This PC's container `id`.
fn header(kind: ContainerKind, id: &str) -> Container {
    Container {
        key: format!("{kind:?}:{id}"),
        id: id.to_owned(),
        kind,
        plain: false,
        name: id.to_owned(),
        summary: None,
        hover: None,
        path: None,
        leaves: Vec::new(),
        attention: false,
        collapsed: false,
        host: crate::target::HostKey::Local,
    }
}

/// Repo `r1` tinted `#38bdf8`, plain repo `r2`, workspace `w1` tinted
/// `#f472b6`, and session `s1` in neither, which draws the app accent.
fn tinted_model() -> SidebarModel {
    let tinted: RepoEntry = serde_json::from_value(json!({
        "id": "r1", "name": "r1", "path": "D:/r1",
        "appearance": { "accent_color": "#38bdf8" },
    }))
    .expect("repo fixture");
    let tinted_workspace: WorkspaceEntry = serde_json::from_value(json!({
        "id": "w1", "name": "w1", "member_repo_ids": ["r1"],
        "appearance": { "accent_color": "#f472b6" },
    }))
    .expect("workspace fixture");
    let local = crate::target::HostKey::Local;
    let mut model = SidebarModel::default();
    model.apply(
        &local,
        &DaemonMessage::Repos {
            repos: vec![tinted, repo("r2", "D:/r2")],
        },
    );
    model.apply(
        &local,
        &DaemonMessage::Workspaces {
            workspaces: vec![tinted_workspace],
        },
    );
    model.apply(
        &local,
        &DaemonMessage::Sessions {
            sessions: vec![session("s1")],
        },
    );
    model
}

#[test]
fn a_repo_header_takes_its_own_accent_else_the_apps() {
    let model = tinted_model();
    let app = model.session_accents()["s1"];
    assert_eq!(
        model.container_accent(&header(ContainerKind::Repo, "r1")),
        Some(0x0038_bdf8)
    );
    assert_eq!(
        model.container_accent(&header(ContainerKind::Repo, "r2")),
        Some(app),
        "a repo with no accent of its own takes the app's"
    );
}

#[test]
fn a_repo_with_a_header_has_that_headers_accent() {
    let model = tinted_model();
    let local = crate::target::HostKey::Local;
    let containers = model.containers();
    let header = containers
        .iter()
        .find(|c| c.kind == ContainerKind::Repo && c.id == "r2")
        .expect("r2 has a container of its own");
    let accent = model.repo_accent(&local, "r2");
    assert!(accent.is_some());
    assert_eq!(accent, model.container_accent(header));
    assert_eq!(model.repo_accent(&local, "gone"), None);
}

#[test]
fn a_repo_only_a_workspace_holds_has_its_own_accent() {
    let model = tinted_model();
    assert!(
        !model
            .containers()
            .iter()
            .any(|c| c.kind == ContainerKind::Repo && c.id == "r1"),
        "w1 holds r1"
    );
    let local = crate::target::HostKey::Local;
    assert_eq!(model.repo_accent(&local, "r1"), Some(0x0038_bdf8));
}

#[test]
fn the_plan_filter_reports_only_a_change() {
    let mut model = SidebarModel::default();
    let filter = PlanFilter {
        repo: Some("r1".to_owned()),
        active_only: true,
        detail_width: None,
    };
    assert!(model.set_plan_filter(filter.clone()));
    assert!(!model.set_plan_filter(filter.clone()));
    assert_eq!(model.plan_filter(), &filter);
}

#[test]
fn a_workspace_header_takes_its_own_accent() {
    let model = tinted_model();
    assert_eq!(
        model.container_accent(&header(ContainerKind::Workspace, "w1")),
        Some(0x00f4_72b6)
    );
}

#[test]
fn a_plain_folder_or_an_unlisted_container_has_no_header_accent() {
    let model = tinted_model();
    let plain = Container {
        plain: true,
        ..header(ContainerKind::Repo, "r2")
    };
    assert_eq!(model.container_accent(&plain), None, "a plain folder");
    assert_eq!(
        model.container_accent(&header(ContainerKind::Repo, "gone")),
        None,
        "a repo the registry does not list"
    );
    assert_eq!(
        model.container_accent(&header(ContainerKind::Workspace, "gone")),
        None,
        "a workspace the registry does not list"
    );
}
