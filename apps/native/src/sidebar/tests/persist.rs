//! The whole UI state saved and loaded, salvaged files and files that released
//! versions wrote.

use super::*;
use crate::window_state::{MinimizedForUpdate, take_saved_start};

/// Notification settings that each differ from the default.
fn changed_notifications() -> NotificationSettings {
    NotificationSettings {
        awaiting_input: false,
        finished: false,
        skip_when: NotifySkip::Never,
        needs_you_sound: ToastSound::Off,
        finished_sound: ToastSound::Default,
        toast_style: ToastStyle::Os,
        toast_anchor: ToastAnchor::BottomRight,
        finished_grace_secs: 10,
        account_switches: false,
    }
}

/// The main window and one pop-out, minimized as an update quit the client.
fn minimized_main_and_popout() -> MinimizedForUpdate {
    MinimizedForUpdate {
        main: true,
        popouts: vec![PopoutKey::Tab {
            tab_id: "t1".to_owned(),
        }],
    }
}

/// The layout file in `dir` as JSON.
fn ui_file(dir: &TestDir) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read the layout file");
    serde_json::from_str(&text).expect("the layout file is JSON")
}

#[test]
fn a_file_without_the_minimized_windows_loads_none() {
    let dir = TestDir::new("without-minimized");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_width": 333.0 }"#).expect("write");

    let state = load_ui_state(&dir.0);

    assert!((state.sidebar_width - 333.0).abs() < f32::EPSILON);
    assert_eq!(state.minimized_for_update, None);
}

#[test]
fn a_partial_minimized_windows_field_loads() {
    let dir = TestDir::new("partial-minimized");
    let text = r#"{ "minimized_for_update": { "main": true } }"#;
    std::fs::write(dir.0.join(UI_FILE), text).expect("write");

    let expected = MinimizedForUpdate {
        main: true,
        popouts: Vec::new(),
    };
    assert_eq!(load_ui_state(&dir.0).minimized_for_update, Some(expected));
}

#[test]
fn no_minimized_window_is_not_written() {
    let dir = TestDir::new("empty-minimized");
    for none in [None, Some(MinimizedForUpdate::default())] {
        let state = UiState {
            minimized_for_update: none.clone(),
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");

        assert_eq!(ui_file(&dir).get("minimized_for_update"), None, "{none:?}");
    }
}

#[test]
fn a_start_takes_the_minimized_windows_and_keeps_every_other_field() {
    let dir = TestDir::new("take-minimized");
    let state = UiState {
        sidebar_width: 333.0,
        active_tab_id: Some("t1".to_owned()),
        window: Some(WindowState {
            x: 1.0,
            y: 2.0,
            width: 900.0,
            height: 600.0,
            maximized: true,
            display_uuid: None,
            frame: true,
        }),
        minimized_for_update: Some(minimized_main_and_popout()),
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");

    let (window, minimized) = take_saved_start(&dir.0);

    assert_eq!(window, state.window);
    assert_eq!(minimized, state.minimized_for_update);
    let left = UiState {
        minimized_for_update: None,
        ..state
    };
    assert_eq!(load_ui_state(&dir.0), left);
    assert_eq!(take_saved_start(&dir.0), (left.window, None), "taken once");
}

#[test]
fn ui_state_round_trips() {
    let dir = TestDir::new("round-trip");
    let state = UiState {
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
        ui_text_size: 3,
        ui_font_weight: 500,
        terminal_frame_width: Some(2),
        theme: Some("my-theme".to_owned()),
        phone_agent_replies: None,
        phone_shell_replies: None,
        phone_keys: None,
        phone_order: PhoneOrder::Manual,
        phone_needs_you_first: false,
        phone_list_collapsed: false,
        tab_font_sizes: [("t1".to_owned(), 20.0)].into(),
        source_control: ScUiState {
            pinned_repo: Some("r1".to_owned()),
            ..ScUiState::default()
        },
        app_appearance: AppColors {
            accent_color: Some("#38bdf8".to_owned()),
            terminal_background_color: Some("#f6f4ef".to_owned()),
            terminal_frame_color: None,
        },
        recent_colors: vec!["#abcdef".to_owned()],
        diff_include_whitespace: false,
        diff_highlight: false,
        diff_wrap: true,
        viewer_markdown_rendered: false,
        window: None,
        popouts: Vec::new(),
        minimized_for_update: Some(minimized_main_and_popout()),
        general: GeneralSettings {
            copy_on_select: false,
            click_through_inactive_pane: false,
            focus_follows_pointer: true,
            leaf_density: LeafDensity::Compact,
            show_finished_subagents: false,
            subagent_rows: SubagentRows::FinishedCompact,
            sessions_under_repos: SessionsUnderRepos::Busy,
            repo_sort: RepoSort::Active,
            check_updates: false,
            detailed_logging: false,
        },
        title: TitleSettings {
            show_count: false,
            suffix: false,
            count: CountMode::Idle,
        },
        notifications: changed_notifications(),
        spawn: SpawnDefaults {
            trusted: true,
            last_trusted: None,
            trusted_moved: BTreeSet::new(),
        },
        saved_hosts: Vec::new(),
        host_session_counts: BTreeMap::new(),
        dashboard: DashboardSettings {
            view: DashboardView::ByStatus,
        },
        plan: PlanFilter::default(),
        session_views: SessionViews {
            hosts: BTreeMap::from([(
                "local".to_owned(),
                BTreeMap::from([("s1".to_owned(), PaneView::Summary)]),
            )]),
        },
        transcript_views: TranscriptViews {
            panes: BTreeMap::from([("f2".to_owned(), TranscriptView::Log)]),
        },
        chat_mode: ChatMode::Comfortable,
        chat_max_width: 720,
        last_installed_version: Some("0.8.1-alpha".to_owned()),
        perf_tracked: Some(vec!["box.tail1234.ts.net".to_owned()]),
    };
    save_ui_state(&dir.0, &state).expect("first save");
    save_ui_state(&dir.0, &state).expect("save over the existing file");
    assert_eq!(load_ui_state(&dir.0), state);
    assert!(!dir.0.join(format!("{UI_FILE}.tmp")).exists());
}

#[test]
fn a_file_without_focus_follows_pointer_loads_it_off_and_keeps_the_rest() {
    let dir = TestDir::new("without-focus-follows-pointer");
    std::fs::write(
        dir.0.join(UI_FILE),
        json!({
            "sidebar_width": 333.0,
            "general": { "copy_on_select": false, "click_through_inactive_pane": false },
        })
        .to_string(),
    )
    .expect("write");

    let state = load_ui_state(&dir.0);

    assert!(!state.general.focus_follows_pointer);
    assert!(!state.general.copy_on_select);
    assert!(!state.general.click_through_inactive_pane);
    assert!((state.sidebar_width - 333.0).abs() < f32::EPSILON);
}

#[test]
fn a_file_without_diff_wrap_loads_it_off_and_keeps_the_rest() {
    let dir = TestDir::new("without-diff-wrap");
    std::fs::write(
        dir.0.join(UI_FILE),
        json!({
            "sidebar_width": 333.0,
            "diff_include_whitespace": false,
            "diff_highlight": false,
        })
        .to_string(),
    )
    .expect("write");

    let state = load_ui_state(&dir.0);

    assert!(!state.diff_wrap);
    assert!(!state.diff_include_whitespace);
    assert!(!state.diff_highlight);
    assert!((state.sidebar_width - 333.0).abs() < f32::EPSILON);
    assert_eq!(kept_ui_copies(&dir).len(), 0, "read whole, not salvaged");
}

#[test]
fn a_malformed_ui_file_gives_the_defaults_and_keeps_a_copy() {
    let dir = TestDir::new("malformed");
    std::fs::write(dir.0.join(UI_FILE), "{ not json").expect("write");

    assert_eq!(load_ui_state(&dir.0), UiState::default());

    let copies = kept_ui_copies(&dir);
    assert_eq!(copies.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&copies[0]).expect("read the copy"),
        "{ not json"
    );
}

#[test]
fn a_wrong_typed_field_keeps_the_other_fields() {
    let dir = TestDir::new("wrong-type");
    std::fs::write(
        dir.0.join(UI_FILE),
        json!({"sidebar_width": "wide", "active_tab_id": "t1", "sidebar_collapsed": true})
            .to_string(),
    )
    .expect("write");

    let state = load_ui_state(&dir.0);

    assert_eq!(state.active_tab_id.as_deref(), Some("t1"));
    assert!(state.sidebar_collapsed);
    assert!((state.sidebar_width - UiState::default().sidebar_width).abs() < f32::EPSILON);
    assert_eq!(kept_ui_copies(&dir).len(), 1);
}

#[test]
fn a_salvaged_file_reads_the_same_twice() {
    let dir = TestDir::new("twice");
    std::fs::write(
        dir.0.join(UI_FILE),
        json!({"sidebar_width": "wide", "active_tab_id": "t1"}).to_string(),
    )
    .expect("write");

    let first = load_ui_state(&dir.0);
    let second = load_ui_state(&dir.0);

    assert_eq!(first, second);
    assert_eq!(first.active_tab_id.as_deref(), Some("t1"));
    assert_eq!(kept_ui_copies(&dir).len(), 1);
}

#[test]
fn a_salvaged_file_keeps_its_unc_hosts() {
    let dir = TestDir::new("unc");
    std::fs::write(
        dir.0.join(UI_FILE),
        json!({"sidebar_width": "wide", "unc_hosts": ["nas"]}).to_string(),
    )
    .expect("write");

    let _ = load_ui_state(&dir.0);

    assert_eq!(load_unc_hosts(&dir.0), ["nas"]);
    assert_eq!(kept_ui_copies(&dir).len(), 1, "the file was salvaged");
}

#[test]
fn an_old_release_ui_file_is_not_salvaged() {
    let dir = TestDir::new("released");
    let text = v0_5_1_alpha_ui_file().to_string();
    std::fs::write(dir.0.join(UI_FILE), &text).expect("write");

    let state = load_ui_state(&dir.0);

    assert!(state.sidebar_collapsed);
    assert_eq!(kept_ui_copies(&dir), Vec::<PathBuf>::new());
    assert_eq!(
        std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read the file"),
        text
    );
}

#[test]
fn ui_file_written_by_v0_5_1_alpha_loads_with_every_set_value_kept() {
    let dir = TestDir::new("v0-5-1-alpha");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
    let id = ui.theme.clone().expect("the migrated theme is selected");
    assert_eq!(ui, released_values(Some(id.clone()), released_general()));
    assert_eq!(ui.terminal_font.weight, 700, "bold: true reads as Bold");
    assert_eq!(
        ui.chat_mode,
        ChatMode::Compact,
        "a file without the mode is Compact"
    );

    let store = crate::theme_store::ThemeStore::new(dir.0.join(crate::theme_store::THEMES_DIR));
    assert_eq!(store.name_of(&id).as_deref(), Some("My colours"));
    let theme = store.load(&id).expect("the migrated theme loads");
    assert_eq!(theme.accent, 0x38_bdf8);
    assert_eq!(appearance::packed(theme.terminal.bg), 0xf6_f4ef);

    save_ui_state(&dir.0, &ui).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert!(saved.get("app_appearance").is_none(), "{saved}");
    assert_eq!(saved["theme"], id.as_str());
}

#[test]
fn places_written_by_v0_5_1_alpha_load_unmarked_and_new_ones_save_marked() {
    let dir = TestDir::new("v0-5-1-alpha-places");
    let mut file = v0_5_1_alpha_ui_file();
    file["window"] = json!({
        "x": 100.0, "y": 110.0, "width": 1200.0, "height": 800.0,
        "maximized": true, "display_uuid": "primary"
    });
    file["popouts"] = json!([{
        "key": { "kind": "session", "session_id": "s1" },
        "window": {
            "x": 40.0, "y": 50.0, "width": 900.0, "height": 600.0,
            "maximized": false, "display_uuid": null
        }
    }]);

    let mut ui = load_released(&dir, &file);

    let main = WindowState {
        x: 100.0,
        y: 110.0,
        width: 1200.0,
        height: 800.0,
        maximized: true,
        display_uuid: Some("primary".to_owned()),
        frame: false,
    };
    let popout = SavedPopout {
        key: PopoutKey::Session {
            session_id: "s1".to_owned(),
            host: None,
        },
        window: Some(WindowState {
            x: 40.0,
            y: 50.0,
            width: 900.0,
            height: 600.0,
            maximized: false,
            display_uuid: None,
            frame: false,
        }),
    };
    assert_eq!(ui.window, Some(main));
    assert_eq!(ui.popouts, std::slice::from_ref(&popout));

    let rect = gpui::Bounds {
        origin: gpui::point(gpui::px(99.0), gpui::px(81.0)),
        size: gpui::size(gpui::px(1202.0), gpui::px(832.0)),
    };
    ui.window = crate::window_state::to_window_state(gpui::WindowBounds::Windowed(rect), None);
    save_ui_state(&dir.0, &ui).expect("save");
    let back = load_ui_state(&dir.0);

    assert_eq!(back.window, ui.window);
    assert!(
        back.window.is_some_and(|place| place.frame),
        "a place saved now is marked"
    );
    assert_eq!(
        back.popouts,
        [popout],
        "a pop-out not reopened stays unmarked"
    );
}

#[test]
fn ui_file_written_by_v0_5_2_alpha_keeps_its_update_check_choice() {
    let dir = TestDir::new("v0-5-2-alpha");
    let mut file = v0_5_1_alpha_ui_file();
    file["general"]["check_updates"] = serde_json::Value::Bool(false);
    let ui = load_released(&dir, &file);
    let general = GeneralSettings {
        check_updates: false,
        ..released_general()
    };
    assert_eq!(ui, released_values(ui.theme.clone(), general));
    assert!(ui.theme.is_some());
}
