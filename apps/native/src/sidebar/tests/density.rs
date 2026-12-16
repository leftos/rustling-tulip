//! Spawn defaults, settings groups, row density, finished subagents and the
//! sessions shown under repos.

use super::*;

#[test]
fn spawn_defaults_from_released_files_still_load() {
    let dir = TestDir::new("spawn-defaults");
    let load = |text: &str| {
        std::fs::write(dir.0.join(UI_FILE), text).expect("write");
        load_ui_state(&dir.0).spawn
    };
    let v0_5_1 = load(r#"{ "sidebar_collapsed": true, "spawn": { "trusted": true } }"#);
    assert!(v0_5_1.trusted, "the v0.5.1-alpha default loads");
    assert!(v0_5_1.bypass_owed(), "a trusted default is owed");

    let v0_7_0 = load(r#"{ "spawn": { "trusted": true, "last_trusted": false } }"#);
    assert_eq!(
        v0_7_0.last_trusted,
        Some(false),
        "the v0.7.0 last choice loads"
    );
    assert!(!v0_7_0.bypass_owed(), "an untrusted last choice wins");

    let last = load(r#"{ "spawn": { "last_trusted": true } }"#);
    assert!(last.bypass_owed(), "a trusted last choice is owed");

    let retired = load(
        r#"{ "spawn": { "trusted": true, "permission_mode": "plan", "claude_provider": "deepseek" } }"#,
    );
    assert_eq!(retired, v0_5_1, "the retired Claude keys load ignored");

    let none = load(r#"{ "sidebar_collapsed": true }"#);
    assert_eq!(none, SpawnDefaults::default(), "a file without the key");
    assert!(!none.bypass_owed());

    save_ui_state(&dir.0, &UiState::default()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    assert!(
        !text.contains("\"trusted"),
        "a default save writes no trusted key: {text}"
    );

    let moved = SpawnDefaults {
        trusted: true,
        last_trusted: None,
        trusted_moved: BTreeSet::from(["@local".to_owned()]),
    };
    let state = UiState {
        spawn: moved.clone(),
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0).spawn, moved, "round trips");
}

#[test]
fn mark_trusted_moved_records_each_host_once() {
    let mut model = SidebarModel::new(UiState::default());
    assert!(model.mark_trusted_moved(&HostKey::Local));
    assert!(model.mark_trusted_moved(&HostKey::Remote("ssh:box".to_owned())));
    assert!(
        !model.mark_trusted_moved(&HostKey::Local),
        "a second call records nothing"
    );
    assert_eq!(
        model.ui_state().spawn.trusted_moved,
        BTreeSet::from(["@local".to_owned(), "ssh:box".to_owned()])
    );
}

#[test]
fn settings_groups_missing_from_an_older_file_default_on() {
    let dir = TestDir::new("settings-groups");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.general.copy_on_select);
    assert!(loaded.title.show_count);
    assert!(loaded.title.suffix);
    assert_eq!(loaded.title.count, CountMode::NeedsYou);

    std::fs::write(dir.0.join(UI_FILE), r#"{ "title": { "suffix": false } }"#).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.title.show_count, "a group missing a field fills it");
    assert!(!loaded.title.suffix);
}

#[test]
fn count_mode_loads_needs_you_when_missing_or_unknown() {
    let dir = TestDir::new("count-mode");
    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(
        model.ui_state().title.count,
        CountMode::NeedsYou,
        "the default"
    );
    for (mode, saved) in [
        (CountMode::Busy, "busy"),
        (CountMode::Idle, "idle"),
        (CountMode::NeedsYou, "needs_you"),
    ] {
        assert!(model.set_count_mode(mode), "{saved}");
        assert!(!model.set_count_mode(mode), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["title"]["count"], saved);
        assert_eq!(load_ui_state(&dir.0).title.count, mode);
    }

    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "title": { "suffix": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).title.count,
            CountMode::NeedsYou,
            "{older}"
        );
    }

    let unknown = r#"{ "title": { "suffix": false, "count": "newest" } }"#;
    std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.title.count, CountMode::NeedsYou);
    assert!(!loaded.title.suffix, "the rest of the group loads");
}

#[test]
fn viewer_markdown_rendered_defaults_on() {
    assert!(UiState::default().viewer_markdown_rendered);
}

#[test]
fn a_file_without_the_key_loads_rendered() {
    let dir = TestDir::new("viewer-markdown-rendered");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "diff_highlight": false }"#).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(
        !loaded.diff_highlight,
        "the file was read: its highlight toggle is not the default"
    );
    assert!(loaded.viewer_markdown_rendered);
}

/// The Ctrl+click gestures replaced the `open_text_externally` setting:
/// a released file carrying it, either way, loads every other value,
/// and a save leaves it out.
#[test]
fn a_released_file_with_open_text_externally_still_loads() {
    for value in [true, false] {
        let dir = TestDir::new(&format!("open-text-externally-{value}"));
        let mut file = v0_5_1_alpha_ui_file();
        file["general"]["open_text_externally"] = serde_json::json!(value);
        let ui = load_released(&dir, &file);
        let id = ui.theme.clone().expect("the migrated theme is selected");
        assert_eq!(ui, released_values(Some(id), released_general()), "{value}");

        save_ui_state(&dir.0, &ui).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read the save");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("the save is JSON");
        assert_eq!(
            saved["general"].get("open_text_externally"),
            None,
            "a save no longer writes the key: {saved}"
        );
    }
}

#[test]
fn leaf_density_round_trips_and_loads_comfortable_when_missing_or_unknown() {
    let dir = TestDir::new("leaf-density");
    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(
        model.leaf_density(),
        LeafDensity::Comfortable,
        "the default"
    );
    assert!(model.set_leaf_density(LeafDensity::Compact));
    assert!(!model.set_leaf_density(LeafDensity::Compact), "unchanged");
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["general"]["leaf_density"], "compact");
    assert_eq!(
        load_ui_state(&dir.0).general.leaf_density,
        LeafDensity::Compact
    );

    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "general": { "copy_on_select": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(
            loaded.general.leaf_density,
            LeafDensity::Comfortable,
            "{older}"
        );
    }

    let unknown = r#"{ "general": { "copy_on_select": false, "leaf_density": "dense" } }"#;
    std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.general.leaf_density, LeafDensity::Comfortable);
    assert!(
        !loaded.general.copy_on_select,
        "the rest of the group loads"
    );
}

#[test]
fn an_old_native_ui_json_loads_with_detailed_logging_off() {
    let dir = TestDir::new("detailed-logging");
    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "general": { "copy_on_select": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        assert!(!load_ui_state(&dir.0).general.detailed_logging, "{older}");
    }

    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "general": { "detailed_logging": true } }"#,
    )
    .expect("write");
    assert!(load_ui_state(&dir.0).general.detailed_logging);
}

#[test]
fn sessions_under_repos_round_trips_and_loads_every_when_missing_or_unknown() {
    let dir = TestDir::new("sessions-under-repos");
    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(
        model.sessions_under_repos(),
        SessionsUnderRepos::Every,
        "the default"
    );
    for (mode, saved) in [
        (SessionsUnderRepos::Busy, "busy"),
        (SessionsUnderRepos::None, "none"),
        (SessionsUnderRepos::Every, "every"),
    ] {
        assert!(model.set_sessions_under_repos(mode), "{saved}");
        assert!(!model.set_sessions_under_repos(mode), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["general"]["sessions_under_repos"], saved);
        assert_eq!(load_ui_state(&dir.0).general.sessions_under_repos, mode);
    }

    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "general": { "copy_on_select": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).general.sessions_under_repos,
            SessionsUnderRepos::Every,
            "{older}"
        );
    }

    let unknown = r#"{ "general": { "copy_on_select": false, "sessions_under_repos": "all" } }"#;
    std::fs::write(dir.0.join(UI_FILE), unknown).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(
        loaded.general.sessions_under_repos,
        SessionsUnderRepos::Every
    );
    assert!(
        !loaded.general.copy_on_select,
        "the rest of the group loads"
    );
}

#[test]
fn show_finished_subagents_round_trips_and_loads_true_when_missing() {
    let dir = TestDir::new("show-finished-subagents");
    let mut model = SidebarModel::new(UiState::default());
    assert!(model.show_finished_subagents(), "the default shows them");
    assert!(model.set_show_finished_subagents(false));
    assert!(!model.set_show_finished_subagents(false), "unchanged");
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["general"]["show_finished_subagents"], json!(false));
    assert!(!load_ui_state(&dir.0).general.show_finished_subagents);

    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "general": { "copy_on_select": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        assert!(
            load_ui_state(&dir.0).general.show_finished_subagents,
            "{older}"
        );
    }
}

#[test]
fn subagent_rows_round_trips_and_never_writes_the_old_key() {
    let dir = TestDir::new("subagent-rows");
    let mut model = SidebarModel::new(UiState::default());
    assert_eq!(
        model.subagent_rows(),
        SubagentRows::Comfortable,
        "the default"
    );
    for (rows, saved) in [
        (SubagentRows::Compact, "compact"),
        (SubagentRows::FinishedCompact, "finished_compact"),
        (SubagentRows::Comfortable, "comfortable"),
    ] {
        assert!(model.set_subagent_rows(rows), "{saved}");
        assert!(!model.set_subagent_rows(rows), "unchanged");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let written: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(written["general"]["subagent_rows"], saved);
        assert!(
            written["general"].get("finished_subagent_rows").is_none(),
            "the old key is not written: {text}"
        );
        assert_eq!(load_ui_state(&dir.0).general.subagent_rows, rows);
    }
}

#[test]
fn a_file_with_neither_rows_key_loads_comfortable() {
    let dir = TestDir::new("subagent-rows-missing");
    for older in [
        r#"{ "sidebar_collapsed": true }"#,
        r#"{ "general": { "copy_on_select": false } }"#,
    ] {
        std::fs::write(dir.0.join(UI_FILE), older).expect("write");
        assert_eq!(
            load_ui_state(&dir.0).general.subagent_rows,
            SubagentRows::Comfortable,
            "{older}"
        );
    }
}

/// `native-ui.json` as v0.15.0-alpha wrote it, its General group holding
/// `leaf_density` and, when `Some`, `finished_subagent_rows`; every other
/// General key away from its default.
fn v0_15_0_alpha_ui_file(leaf_density: &str, rows: Option<&str>) -> serde_json::Value {
    let mut general = serde_json::json!({
        "copy_on_select": false,
        "click_through_inactive_pane": false,
        "leaf_density": leaf_density,
        "show_finished_subagents": false,
        "sessions_under_repos": "busy",
        "repo_sort": "active",
        "check_updates": false,
        "detailed_logging": true
    });
    if let Some(rows) = rows {
        general["finished_subagent_rows"] = serde_json::json!(rows);
    }
    serde_json::json!({ "sidebar_collapsed": true, "general": general })
}

/// The General group the v0.15.0-alpha file of `leaf_density` and `rows`
/// loads as; the rest of the group is checked to load too.
fn loaded_v0_15_0_alpha(name: &str, leaf_density: &str, rows: Option<&str>) -> SubagentRows {
    let dir = TestDir::new(name);
    let file = v0_15_0_alpha_ui_file(leaf_density, rows);
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let ui = load_ui_state(&dir.0);
    assert!(ui.sidebar_collapsed, "the rest of the file loads");
    let general = ui.general;
    assert!(!general.copy_on_select, "the rest of the group loads");
    assert!(!general.click_through_inactive_pane);
    assert!(!general.show_finished_subagents);
    assert_eq!(general.sessions_under_repos, SessionsUnderRepos::Busy);
    assert_eq!(general.repo_sort, RepoSort::Active);
    assert!(!general.check_updates);
    assert!(general.detailed_logging);
    general.subagent_rows
}

#[test]
fn a_v0_15_0_alpha_comfortable_follow_file_loads_comfortable() {
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-comfortable-follow", "comfortable", Some("follow")),
        SubagentRows::Comfortable
    );
}

#[test]
fn a_v0_15_0_alpha_comfortable_compact_file_loads_finished_compact() {
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-comfortable-compact", "comfortable", Some("compact")),
        SubagentRows::FinishedCompact
    );
}

#[test]
fn a_v0_15_0_alpha_compact_follow_file_loads_compact() {
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-compact-follow", "compact", Some("follow")),
        SubagentRows::Compact
    );
}

#[test]
fn a_v0_15_0_alpha_compact_compact_file_loads_compact() {
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-compact-compact", "compact", Some("compact")),
        SubagentRows::Compact
    );
}

#[test]
fn a_v0_15_0_alpha_comfortable_file_without_the_rows_key_loads_comfortable() {
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-comfortable-missing", "comfortable", None),
        SubagentRows::Comfortable
    );
}

#[test]
fn an_unknown_old_rows_value_reads_as_follow() {
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-comfortable-dense", "comfortable", Some("dense")),
        SubagentRows::Comfortable
    );
    assert_eq!(
        loaded_v0_15_0_alpha("v0-15-compact-dense", "compact", Some("dense")),
        SubagentRows::Compact
    );
}

#[test]
fn an_unknown_new_rows_value_derives_from_the_old_key() {
    let dir = TestDir::new("subagent-rows-unknown");
    let file = r#"{ "general": { "copy_on_select": false, "subagent_rows": "dense",
            "finished_subagent_rows": "compact" } }"#;
    std::fs::write(dir.0.join(UI_FILE), file).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.general.subagent_rows, SubagentRows::FinishedCompact);
    assert!(
        !loaded.general.copy_on_select,
        "the rest of the group loads"
    );
}

#[test]
fn a_saved_new_rows_value_wins_over_the_old_key() {
    let dir = TestDir::new("subagent-rows-both");
    let file = r#"{ "general": { "leaf_density": "compact", "subagent_rows": "comfortable",
            "finished_subagent_rows": "compact" } }"#;
    std::fs::write(dir.0.join(UI_FILE), file).expect("write");
    assert_eq!(
        load_ui_state(&dir.0).general.subagent_rows,
        SubagentRows::Comfortable
    );
}

#[test]
fn a_v0_5_1_alpha_ui_file_loads_show_finished_subagents_and_compact_rows() {
    let dir = TestDir::new("released-subagent-rows");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
    assert!(ui.general.show_finished_subagents, "it shows them");
    assert_eq!(
        ui.general.subagent_rows,
        SubagentRows::Compact,
        "its compact leaf density drew every subagent row compact"
    );
}

/// The leaf of a session with `status`, `background`, `unseen` and
/// `attention` set.
fn busy_leaf(status: SessionStatus, background: bool, unseen: bool, attention: bool) -> Leaf {
    let mut s = session("s1");
    s.status = status;
    s.background = background;
    let id = s.id.clone();
    let marked = |on: bool| -> HashSet<String> { on.then(|| id.clone()).into_iter().collect() };
    leaf(&s, &marked(attention), &marked(unseen), false, &[])
}

#[test]
fn sessions_under_repos_every_shows_every_leaf() {
    for status in [
        SessionStatus::Working,
        SessionStatus::AwaitingInput,
        SessionStatus::Idle,
        SessionStatus::Stopped,
    ] {
        assert!(SessionsUnderRepos::Every.shows(&busy_leaf(status, false, false, false)));
    }
}

#[test]
fn sessions_under_repos_busy_shows_only_the_sessions_still_at_work() {
    let busy = SessionsUnderRepos::Busy;
    assert!(busy.shows(&busy_leaf(SessionStatus::Working, false, false, false)));
    assert!(busy.shows(&busy_leaf(
        SessionStatus::AwaitingInput,
        false,
        false,
        false
    )));
    assert!(busy.shows(&busy_leaf(SessionStatus::Spawning, false, false, false)));
    assert!(busy.shows(&busy_leaf(SessionStatus::Error, false, false, false)));
    assert!(
        busy.shows(&busy_leaf(SessionStatus::Idle, true, false, false)),
        "background work still runs"
    );
    assert!(
        busy.shows(&busy_leaf(SessionStatus::Idle, false, true, false)),
        "its finish is unseen"
    );
    assert!(
        busy.shows(&busy_leaf(SessionStatus::Idle, false, false, true)),
        "it needs the owner"
    );
    assert!(
        !busy.shows(&busy_leaf(SessionStatus::Idle, false, false, false)),
        "an idle session"
    );
    assert!(
        !busy.shows(&busy_leaf(SessionStatus::Stopped, false, false, false)),
        "an ended one"
    );
    assert!(
        busy.shows(&busy_leaf(SessionStatus::Stopped, false, false, true)),
        "an ended one still needing the owner"
    );
}

#[test]
fn sessions_under_repos_none_hides_every_leaf() {
    for status in [
        SessionStatus::Working,
        SessionStatus::AwaitingInput,
        SessionStatus::Idle,
        SessionStatus::Stopped,
        SessionStatus::Error,
    ] {
        assert!(
            !SessionsUnderRepos::None.shows(&busy_leaf(status, true, true, true)),
            "no leaf shows"
        );
    }
}
