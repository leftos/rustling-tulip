//! Fixtures and helpers the test files share.

use super::*;

pub(crate) fn repo(id: &str, path: &str) -> RepoEntry {
    serde_json::from_value(json!({ "id": id, "name": id, "path": path })).expect("repo fixture")
}

pub(super) fn remote_host(name: &str) -> crate::target::HostKey {
    crate::target::HostKey::Remote(name.to_owned())
}

pub(super) fn sessions_msg(ids: &[&str]) -> DaemonMessage {
    DaemonMessage::Sessions {
        sessions: ids.iter().map(|id| session(id)).collect(),
    }
}

pub(super) fn ids<'a>(sessions: impl Iterator<Item = &'a SessionSnapshot>) -> Vec<&'a str> {
    sessions.map(|s| s.id.as_str()).collect()
}

pub(crate) fn workspace(id: &str, members: &[&str]) -> WorkspaceEntry {
    serde_json::from_value(json!({ "id": id, "name": id, "member_repo_ids": members }))
        .expect("workspace fixture")
}

pub(crate) fn session(id: &str) -> SessionSnapshot {
    serde_json::from_value(json!({
        "id": id,
        "label": id,
        "kind": "single",
        "members": [],
        "status": "idle",
        "mode": "interactive",
        "started_at": "2026-01-01T00:00:00Z",
        "exit_code": null,
        "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
        "recent_actions": [],
        "agent": "claude",
    }))
    .expect("session fixture")
}

pub(crate) fn in_repo(id: &str, repo_id: &str) -> SessionSnapshot {
    let mut s = session(id);
    s.members = vec![SessionMember {
        repo_id: repo_id.to_owned(),
        repo_name: repo_id.to_owned(),
        branch: "main".to_owned(),
        worktree_path: String::new(),
        start_sha: None,
    }];
    s
}

pub(crate) fn shell(id: &str, cwd: Option<&str>, kind: SessionKind) -> SessionSnapshot {
    let mut s = session(id);
    s.mode = SessionMode::PlainShell;
    s.kind = kind;
    s.current_cwd = cwd.map(str::to_owned);
    s
}

pub(super) struct Fixture {
    pub(super) repos: Vec<RepoEntry>,
    pub(super) workspaces: Vec<WorkspaceEntry>,
    pub(super) sessions: Vec<SessionSnapshot>,
    pub(super) container_order: Vec<ContainerRef>,
    pub(super) session_order: HashMap<String, Vec<String>>,
    pub(super) runs: Vec<DispatchRunSnapshot>,
    pub(super) collapsed: BTreeSet<String>,
}

impl Fixture {
    pub(super) fn new(
        repos: Vec<RepoEntry>,
        workspaces: Vec<WorkspaceEntry>,
        sessions: Vec<SessionSnapshot>,
    ) -> Self {
        Self {
            repos,
            workspaces,
            sessions,
            container_order: Vec::new(),
            session_order: HashMap::new(),
            runs: Vec::new(),
            collapsed: BTreeSet::new(),
        }
    }

    pub(super) fn build(&self) -> Vec<Container> {
        build_containers(&TreeInputs {
            repos: &self.repos,
            workspaces: &self.workspaces,
            sessions: &self.sessions,
            agents: &[],
            label_agents: &[],
            container_order: &self.container_order,
            session_order: &self.session_order,
            attention: &HashSet::new(),
            unseen: &HashSet::new(),
            collapsed: &self.collapsed,
            runs: &self.runs,
            show_finished_subagents: true,
        })
    }
}

pub(super) fn keys(containers: &[Container]) -> Vec<&str> {
    containers.iter().map(|c| c.key.as_str()).collect()
}

pub(super) fn leaf_ids<'a>(containers: &'a [Container], key: &str) -> Vec<&'a str> {
    containers
        .iter()
        .find(|c| c.key == key)
        .map(|c| c.leaves.iter().map(|l| l.id.as_str()).collect())
        .unwrap_or_default()
}

pub(super) struct TestDir(pub(super) PathBuf);

impl TestDir {
    pub(super) fn new(tag: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rt-native-ui-{}-{tag}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test dir");
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Dispatch run `id` working in `worktree` of `main_checkout`, started
/// `started_secs` after the epoch, titled `title {id}`.
pub(crate) fn run(
    id: &str,
    worktree: &str,
    main_checkout: Option<&str>,
    started_secs: i64,
    status: protocol::DispatchRunStatus,
) -> DispatchRunSnapshot {
    DispatchRunSnapshot {
        run_id: id.to_owned(),
        title: format!("title {id}"),
        backend: "backend-x".to_owned(),
        tier: None,
        worktree: worktree.to_owned(),
        main_checkout: main_checkout.map(str::to_owned),
        run_dir: format!("X:\\runs\\{id}"),
        started_at: chrono::DateTime::from_timestamp(started_secs, 0).expect("run start"),
        status,
        metrics: protocol::SessionMetrics::default(),
        recent_actions: Vec::new(),
        agent_session_id: None,
        session_id: None,
        resumed_from: None,
        auto_resume: false,
        subagents: Vec::new(),
    }
}

pub(super) fn model_with(sessions: Vec<SessionSnapshot>) -> SidebarModel {
    let mut model = SidebarModel::new(UiState::default());
    model.set_agents(&crate::target::HostKey::Local, vec![claude_descriptor()]);
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Repos {
            repos: vec![repo("r1", "D:\\r1")],
        },
    );
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Sessions { sessions },
    );
    model
}

pub(super) fn flag(model: &mut SidebarModel, id: &str) {
    model.apply(
        &crate::target::HostKey::Local,
        &DaemonMessage::Attention {
            session_id: id.to_owned(),
            reason: AttentionReason::AwaitingInput,
        },
    );
}

/// The kept copies of the layout file in `dir`.
pub(super) fn kept_ui_copies(dir: &TestDir) -> Vec<PathBuf> {
    std::fs::read_dir(&dir.0)
        .expect("list the config dir")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(crate::start_guard::UI_COPY_PREFIX))
        })
        .collect()
}

/// `native-ui.json` as v0.5.1-alpha wrote it for the state its
/// `ui_state_round_trips` built: every key that release saved, each
/// away from its default, with a custom app accent and background.
pub(super) fn v0_5_1_alpha_ui_file() -> serde_json::Value {
    serde_json::json!({
        "sidebar_width": 333.0,
        "sidebar_collapsed": true,
        "activity": "source_control",
        "sidebar_view": "tabs",
        "repo_filter": "active",
        "collapsed_containers": ["detached", "repo:r1"],
        "active_tab_id": "t1",
        "quick_shell_dir": "C:\\work",
        "last_repo_dir": "D:\\src",
        "last_vscode_dir": "E:\\workspaces",
        "terminal_font": { "family": "JetBrains Mono", "size": 15.0, "bold": true },
        "ui_font_family": "Inter",
        "tab_font_sizes": { "t1": 20.0 },
        "source_control": {
            "pinned_repo": "r1",
            "collapsed": {},
            "changes_height": null,
            "history_list_height": {}
        },
        "app_appearance": {
            "accent_color": "#38bdf8",
            "terminal_background_color": "#f6f4ef",
            "terminal_frame_color": null
        },
        "recent_colors": ["#abcdef"],
        "diff_include_whitespace": false,
        "diff_highlight": false,
        "viewer_markdown_rendered": false,
        "window": null,
        "popouts": [],
        "general": {
            "copy_on_select": false,
            "leaf_density": "compact",
            "sessions_under_repos": "busy",
            "repo_sort": "active",
            "open_text_externally": true
        },
        "title": { "show_count": false, "suffix": false },
        "notifications": { "awaiting_input": false, "finished": false, "skip_when": "never" },
        "spawn": { "trusted": true },
        "last_target": null,
        "saved_hosts": [],
        "host_session_counts": {}
    })
}

/// The state `file` loads and migrates to, with its themes in `dir`.
pub(super) fn load_released(dir: &TestDir, file: &serde_json::Value) -> UiState {
    std::fs::create_dir_all(&dir.0).expect("create the config dir");
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let mut ui = load_ui_state(&dir.0);
    let store = crate::theme_store::ThemeStore::new(dir.0.join(crate::theme_store::THEMES_DIR));
    assert!(
        crate::theme_store::migrate_app_colors(&mut ui, &store),
        "the colours move"
    );
    ui
}

/// Every value v0.5.1-alpha's file sets, as main holds it once the app
/// colours moved into the theme `theme`.
pub(super) fn released_values(theme: Option<String>, general: GeneralSettings) -> UiState {
    UiState {
        sidebar_width: 333.0,
        sidebar_collapsed: true,
        activity: Activity::SourceControl,
        sidebar_view: SidebarView::Tabs,
        repo_filter: RepoFilter::Active,
        collapsed_containers: ["repo:r1".to_owned(), "detached".to_owned()].into(),
        active_tab_id: Some("t1".to_owned()),
        quick_shell_dir: Some("C:\\work".to_owned()),
        last_repo_dir: Some("D:\\src".to_owned()),
        last_vscode_dir: Some("E:\\workspaces".to_owned()),
        terminal_font: FontSettings {
            family: Some("JetBrains Mono".to_owned()),
            size: 15.0,
            weight: 700,
        },
        ui_font_family: Some("Inter".to_owned()),
        theme,
        tab_font_sizes: [("t1".to_owned(), 20.0)].into(),
        source_control: ScUiState {
            pinned_repo: Some("r1".to_owned()),
            ..ScUiState::default()
        },
        recent_colors: vec!["#abcdef".to_owned()],
        diff_include_whitespace: false,
        diff_highlight: false,
        viewer_markdown_rendered: false,
        general,
        title: TitleSettings {
            show_count: false,
            suffix: false,
            ..TitleSettings::default()
        },
        notifications: NotificationSettings {
            awaiting_input: false,
            finished: false,
            skip_when: NotifySkip::Never,
            needs_you_sound: ToastSound::Default,
            finished_sound: ToastSound::Default,
            toast_style: ToastStyle::Os,
            toast_anchor: ToastAnchor::BottomRight,
            finished_grace_secs: DEFAULT_FINISHED_GRACE_SECS,
            account_switches: true,
        },
        spawn: SpawnDefaults {
            trusted: true,
            last_trusted: None,
            trusted_moved: BTreeSet::new(),
        },
        ..UiState::default()
    }
}

pub(super) fn released_general() -> GeneralSettings {
    GeneralSettings {
        copy_on_select: false,
        leaf_density: LeafDensity::Compact,
        subagent_rows: SubagentRows::Compact,
        sessions_under_repos: SessionsUnderRepos::Busy,
        repo_sort: RepoSort::Active,
        ..GeneralSettings::default()
    }
}

/// The container keys in `active`, sorted.
pub(super) fn sorted_keys(active: &HashSet<String>) -> Vec<&str> {
    let mut keys: Vec<&str> = active.iter().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

pub(super) fn split2(first: GridNode, second: GridNode) -> GridNode {
    GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(first),
        second: Box::new(second),
    }
}

/// The registry's Claude descriptor, as the daemon sends it.
pub(super) fn claude_descriptor() -> AgentDescriptor {
    agent_registry::descriptors()
        .into_iter()
        .find(|descriptor| descriptor.id.0 == "claude")
        .expect("the registry has Claude")
}

/// The test agent's descriptor: label `Test agent`, tag `test`, no accent.
pub(super) fn test_descriptor() -> AgentDescriptor {
    agent_api::test_agent::DESCRIPTOR.clone()
}

pub(super) fn refs(ids: &[(&str, bool)]) -> Vec<ContainerRef> {
    ids.iter()
        .map(|(id, is_repo)| {
            if *is_repo {
                ContainerRef::Repo((*id).to_owned())
            } else {
                ContainerRef::Workspace((*id).to_owned())
            }
        })
        .collect()
}

/// This PC listing `local` and [`BOX`] listing `remote`.
pub(super) fn two_host_model(local: &[&str], remote: &[&str]) -> SidebarModel {
    let mut model = SidebarModel::default();
    model.apply(&HostKey::Local, &sessions_msg(local));
    model.apply(&remote_host(BOX), &sessions_msg(remote));
    model
}

/// Each leaf of container `key` as its session id and host.
pub(super) fn leaf_hosts(containers: &[Container], key: &str) -> Vec<(String, HostKey)> {
    containers
        .iter()
        .find(|c| c.key == key)
        .map(|c| {
            c.leaves
                .iter()
                .map(|l| (l.id.clone(), l.host.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// The tailnet host the host-group tests save.
pub(super) const BOX: &str = "box.tail1234.ts.net";

pub(super) fn saved(name: &str) -> SavedHost {
    SavedHost::from_target(&Target::tailnet(name, Some(8787))).expect("a tailnet host")
}

/// Each leaf of container `key` as its id and kind.
pub(super) fn leaf_kinds(containers: &[Container], key: &str) -> Vec<(String, LeafKind)> {
    containers
        .iter()
        .find(|c| c.key == key)
        .map(|c| c.leaves.iter().map(|l| (l.id.clone(), l.kind)).collect())
        .unwrap_or_default()
}

pub(super) fn kinds(list: &[(&str, LeafKind)]) -> Vec<(String, LeafKind)> {
    list.iter()
        .map(|(id, kind)| ((*id).to_owned(), *kind))
        .collect()
}

/// Dispatch run `id` in `X:\r1`, dispatched by the session whose
/// conversation is `session_id`, started `started_secs` after the epoch.
pub(super) fn run_of(id: &str, session_id: &str, started_secs: i64) -> DispatchRunSnapshot {
    DispatchRunSnapshot {
        session_id: Some(session_id.to_owned()),
        ..run(id, "X:\\r1", Some("X:\\r1"), started_secs, Run::Working)
    }
}

/// `s` running the agent conversation `conversation`.
pub(super) fn talking(mut s: SessionSnapshot, conversation: &str) -> SessionSnapshot {
    s.conversation_id = Some(conversation.to_owned());
    s
}

/// Subagent `id` at `depth`, described as `task {id}`.
pub(super) fn subagent(id: &str, depth: u8) -> SubagentSnapshot {
    SubagentSnapshot {
        agent_id: id.to_owned(),
        depth,
        description: Some(format!("task {id}")),
        ..SubagentSnapshot::default()
    }
}

/// `s` listing `subagents`.
pub(super) fn with_subagents(
    mut s: SessionSnapshot,
    subagents: Vec<SubagentSnapshot>,
) -> SessionSnapshot {
    s.subagents = subagents;
    s
}

/// Each leaf of container `key` as its id, depth and host session.
pub(super) fn nesting(containers: &[Container], key: &str) -> Vec<(String, u8, Option<String>)> {
    containers
        .iter()
        .find(|c| c.key == key)
        .map(|c| {
            c.leaves
                .iter()
                .map(|l| (l.id.clone(), l.depth, l.host_session.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn row(id: &str, depth: u8, host: Option<&str>) -> (String, u8, Option<String>) {
    (id.to_owned(), depth, host.map(str::to_owned))
}

pub(super) fn find_leaf<'a>(containers: &'a [Container], id: &str) -> &'a Leaf {
    containers
        .iter()
        .flat_map(|c| &c.leaves)
        .find(|l| l.id == id)
        .expect("the leaf")
}
