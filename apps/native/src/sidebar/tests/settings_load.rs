//! Notification, Dashboard and Plan settings as they load, the remembered
//! folders, the last installed version and tab font sizes.

use super::*;

#[test]
fn needs_you_toggle_defaults_on_when_missing() {
    let dir = TestDir::new("notifications");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.notifications, NotificationSettings::default());
    assert!(loaded.notifications.awaiting_input, "Needs you is on");
}

#[test]
fn finished_notification_defaults_on() {
    let dir = TestDir::new("notifications-finished-default");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "notifications": { "awaiting_input": false } }"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(
        !loaded.notifications.awaiting_input,
        "the saved choice survives"
    );
    assert!(loaded.notifications.finished, "Finished is on");
}

#[test]
fn finished_notification_round_trips() {
    let dir = TestDir::new("notifications-finished-round-trip");
    let mut model = SidebarModel::default();
    assert!(model.ui_state().notifications.finished, "on by default");
    model.set_finished_notification(false);
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["notifications"]["finished"], false);
    assert!(!load_ui_state(&dir.0).notifications.finished);
}

#[test]
fn old_stopped_and_error_keys_are_dropped_on_load() {
    let dir = TestDir::new("notifications-old-keys");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{"notifications":{"awaiting_input":false,"stopped":false,"error":true}}"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(
        !loaded.notifications.awaiting_input,
        "the saved choice survives"
    );

    save_ui_state(&dir.0, &loaded).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let notifications = &saved["notifications"];
    assert_eq!(notifications["awaiting_input"], false);
    assert!(notifications.get("stopped").is_none(), "no stopped key");
    assert!(notifications.get("error").is_none(), "no error key");
}

#[test]
fn skip_when_defaults_to_on_screen_when_absent() {
    let dir = TestDir::new("notify-skip-absent");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{"notifications":{"awaiting_input":false}}"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.notifications.skip_when, NotifySkip::OnScreen);
    assert!(!loaded.notifications.awaiting_input);
}

#[test]
fn unknown_skip_when_loads_as_on_screen_and_keeps_the_rest() {
    let dir = TestDir::new("notify-skip-unknown");
    for skip_when in [json!("sometimes"), json!(null), json!(3), json!({})] {
        let ui = json!({
            "sidebar_width": 333.0,
            "sidebar_collapsed": true,
            "notifications": { "awaiting_input": false, "skip_when": skip_when },
        });
        std::fs::write(dir.0.join(UI_FILE), ui.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert_eq!(
            loaded.notifications.skip_when,
            NotifySkip::OnScreen,
            "{skip_when} loads as on_screen"
        );
        assert!(
            !loaded.notifications.awaiting_input,
            "{skip_when}: the toggle still loads"
        );
        assert!(
            loaded.sidebar_collapsed,
            "{skip_when}: the rest of the file still loads"
        );
        assert!(
            (loaded.sidebar_width - 333.0).abs() < f32::EPSILON,
            "{skip_when}: the sidebar width still loads"
        );
    }
}

#[test]
fn each_skip_choice_round_trips() {
    let dir = TestDir::new("notify-skip-round-trip");
    let mut model = SidebarModel::default();
    for (choice, word) in [
        (NotifySkip::Focused, "focused"),
        (NotifySkip::Never, "never"),
        (NotifySkip::OnScreen, "on_screen"),
    ] {
        assert!(model.set_notify_skip(choice), "{word} is a change");
        assert!(!model.set_notify_skip(choice), "{word} again is not");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(saved["notifications"]["skip_when"], word);
        assert_eq!(load_ui_state(&dir.0).notifications.skip_when, choice);
    }
}

#[test]
fn a_released_notifications_block_without_a_sound_key_loads_as_default() {
    let dir = TestDir::new("notify-sound-released");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
    assert_eq!(ui.notifications.needs_you_sound, ToastSound::Default);
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
    assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
}

#[test]
fn the_needs_you_sound_choices_round_trip() {
    let dir = TestDir::new("notify-sound-round-trip");
    let mut model = SidebarModel::default();
    let custom = PathBuf::from("C:\\sounds\\ding.wav");
    for (choice, saved) in [
        (ToastSound::Off, json!("off")),
        (
            ToastSound::Custom(custom.clone()),
            json!({ "custom": "C:\\sounds\\ding.wav" }),
        ),
        (ToastSound::Default, json!("default")),
    ] {
        assert!(
            model.set_needs_you_sound(choice.clone()),
            "{saved} is a change"
        );
        assert!(
            !model.set_needs_you_sound(choice.clone()),
            "{saved} again is not"
        );
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(file["notifications"]["needs_you_sound"], saved);
        assert_eq!(load_ui_state(&dir.0).notifications.needs_you_sound, choice);
    }
}

#[test]
fn a_sound_saved_in_a_released_shape_loads_as_it_did() {
    let dir = TestDir::new("notify-sound-released-shapes");
    for (saved, want) in [
        (json!("default"), ToastSound::Default),
        (json!("off"), ToastSound::Off),
        (
            json!({ "custom": "x.ogg" }),
            ToastSound::Custom(PathBuf::from("x.ogg")),
        ),
    ] {
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["needs_you_sound"] = saved.clone();
        file["notifications"]["finished_sound"] = saved;
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.needs_you_sound, want);
        assert_eq!(ui.notifications.finished_sound, want);
    }
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
    assert_eq!(ui.notifications.needs_you_sound, ToastSound::Default);
    assert_eq!(ui.notifications.finished_sound, ToastSound::Default);
}

#[test]
fn a_bundled_sound_choice_round_trips() {
    let dir = TestDir::new("notify-sound-bundled-round-trip");
    let mut model = SidebarModel::default();
    let choice = ToastSound::Bundled(crate::sound::BundledSound::BellRisingFifth);
    assert!(model.set_finished_sound(choice.clone()));
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(
        file["notifications"]["finished_sound"],
        json!({ "bundled": "bell_rising_fifth" })
    );
    assert_eq!(load_ui_state(&dir.0).notifications.finished_sound, choice);
}

#[test]
fn an_unknown_bundled_sound_loads_as_default_and_the_rest_of_the_file_loads() {
    let dir = TestDir::new("notify-sound-unknown-bundled");
    let mut file = v0_5_1_alpha_ui_file();
    file["notifications"]["needs_you_sound"] = json!({ "bundled": "not_a_sound" });
    file["notifications"]["finished_sound"] = json!("off");
    let ui = load_released(&dir, &file);
    assert_eq!(ui.notifications.needs_you_sound, ToastSound::Default);
    assert_eq!(
        ui.notifications.finished_sound,
        ToastSound::Off,
        "the other sound survives"
    );
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
}

#[test]
fn a_file_without_finished_sound_loads_the_default() {
    let dir = TestDir::new("notify-finished-sound-released");
    let mut file = v0_5_1_alpha_ui_file();
    file["notifications"]["needs_you_sound"] = json!("off");
    assert!(
        file["notifications"].get("finished_sound").is_none(),
        "no release before this one wrote a Finished sound"
    );
    let ui = load_released(&dir, &file);
    assert_eq!(ui.notifications.finished_sound, ToastSound::Default);
    assert_eq!(
        ui.notifications.needs_you_sound,
        ToastSound::Off,
        "the saved Needs you sound survives"
    );
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
    assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
}

#[test]
fn an_unknown_finished_sound_loads_the_default() {
    let dir = TestDir::new("notify-finished-sound-unknown");
    let mut file = v0_5_1_alpha_ui_file();
    file["notifications"]["finished_sound"] = json!("chime");
    let ui = load_released(&dir, &file);
    assert_eq!(ui.notifications.finished_sound, ToastSound::Default);
}

#[test]
fn the_finished_sound_choices_round_trip() {
    let dir = TestDir::new("notify-finished-sound-round-trip");
    let mut model = SidebarModel::default();
    let custom = PathBuf::from("C:\\sounds\\done.ogg");
    for (choice, saved) in [
        (ToastSound::Off, json!("off")),
        (
            ToastSound::Custom(custom.clone()),
            json!({ "custom": "C:\\sounds\\done.ogg" }),
        ),
        (ToastSound::Default, json!("default")),
    ] {
        assert!(
            model.set_finished_sound(choice.clone()),
            "{saved} is a change"
        );
        assert!(
            !model.set_finished_sound(choice.clone()),
            "{saved} again is not"
        );
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(file["notifications"]["finished_sound"], saved);
        assert_eq!(load_ui_state(&dir.0).notifications.finished_sound, choice);
    }
}

#[test]
fn a_file_without_toast_style_loads_os_toasts() {
    let dir = TestDir::new("notify-toast-style-released");
    let file = v0_5_1_alpha_ui_file();
    for key in ["needs_you_sound", "finished_sound", "toast_style"] {
        assert!(
            file["notifications"].get(key).is_none(),
            "no release before this one wrote {key}"
        );
    }
    let ui = load_released(&dir, &file);
    assert_eq!(ui.notifications.toast_style, ToastStyle::Os);
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
    assert!(!ui.notifications.finished, "the saved toggle survives");
    assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
}

#[test]
fn a_file_without_toast_anchor_loads_bottom_right() {
    let dir = TestDir::new("notify-toast-anchor-released");
    let file = v0_5_1_alpha_ui_file();
    assert!(
        file["notifications"].get("toast_anchor").is_none(),
        "no release before this one wrote toast_anchor"
    );
    let ui = load_released(&dir, &file);
    assert_eq!(ui.notifications.toast_anchor, ToastAnchor::BottomRight);
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
    assert!(!ui.notifications.finished, "the saved toggle survives");
    assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
}

#[test]
fn an_unknown_toast_anchor_reads_as_bottom_right() {
    let dir = TestDir::new("notify-toast-anchor-unknown");
    for value in [
        json!("centre"),
        json!("middle_middle"),
        json!(7),
        serde_json::Value::Null,
    ] {
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["toast_anchor"] = value.clone();
        let ui = load_released(&dir, &file);
        assert_eq!(
            ui.notifications.toast_anchor,
            ToastAnchor::BottomRight,
            "{value}"
        );
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never, "{value}");
        assert!(!ui.notifications.finished, "{value}");
    }
}

#[test]
fn a_missing_dashboard_view_loads_as_by_repo() {
    let dir = TestDir::new("dashboard-view-missing");
    let file = v0_5_1_alpha_ui_file();
    assert!(file.get("dashboard").is_none(), "no release wrote it");
    let ui = load_released(&dir, &file);
    assert_eq!(ui.dashboard.view, DashboardView::ByRepo);
    assert_eq!(ui.sidebar_view, SidebarView::Tabs, "the rest still loads");
    for dashboard in [json!({}), json!(3)] {
        let mut file = v0_5_1_alpha_ui_file();
        file["dashboard"] = dashboard.clone();
        let ui = load_released(&dir, &file);
        assert_eq!(ui.dashboard.view, DashboardView::ByRepo, "{dashboard}");
        assert_eq!(ui.sidebar_view, SidebarView::Tabs, "{dashboard}");
    }
}

#[test]
fn an_unknown_dashboard_view_loads_as_by_repo() {
    let dir = TestDir::new("dashboard-view-unknown");
    for view in [
        json!("by_repo"),
        json!("lanes"),
        json!(7),
        serde_json::Value::Null,
    ] {
        let mut file = v0_5_1_alpha_ui_file();
        file["dashboard"] = json!({ "view": view });
        let ui = load_released(&dir, &file);
        assert_eq!(ui.dashboard.view, DashboardView::ByRepo, "{view}");
        assert_eq!(ui.sidebar_view, SidebarView::Tabs, "{view}");
    }
}

#[test]
fn a_saved_compact_or_by_status_view_still_loads() {
    let dir = TestDir::new("dashboard-view-released-values");
    std::fs::create_dir_all(&dir.0).expect("create the config dir");
    for (text, view) in [
        (
            r#"{"dashboard":{"view":"compact"}}"#,
            DashboardView::Compact,
        ),
        (
            r#"{"dashboard":{"view":"by_status"}}"#,
            DashboardView::ByStatus,
        ),
    ] {
        std::fs::write(dir.0.join(UI_FILE), text).expect("write");
        assert_eq!(load_ui_state(&dir.0).dashboard.view, view, "{text}");
    }
}

#[test]
fn by_repo_saves_as_repo() {
    let dir = TestDir::new("dashboard-view-saves-repo");
    let mut model = SidebarModel::default();
    assert_eq!(model.dashboard_view(), DashboardView::ByRepo, "the default");
    assert!(model.set_dashboard_view(DashboardView::Compact));
    assert!(model.set_dashboard_view(DashboardView::ByRepo));
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("the file is JSON");
    assert_eq!(saved["dashboard"]["view"], json!("repo"));
    assert_eq!(load_ui_state(&dir.0).dashboard.view, DashboardView::ByRepo);
}

/// The `plan` a v0.5.1-alpha file loads with once it holds `plan`; the
/// rest of the file must still load.
fn loaded_plan(dir: &TestDir, plan: &serde_json::Value) -> PlanFilter {
    let mut file = v0_5_1_alpha_ui_file();
    file["plan"] = plan.clone();
    let ui = load_released(dir, &file);
    assert_eq!(ui.sidebar_view, SidebarView::Tabs, "{plan}");
    ui.plan
}

#[test]
fn a_v0_5_1_alpha_file_without_a_plan_loads_all_repos() {
    let dir = TestDir::new("plan-v0-5-1-alpha");
    let file = v0_5_1_alpha_ui_file();
    assert!(file.get("plan").is_none(), "no release wrote it");
    let ui = load_released(&dir, &file);
    assert_eq!(ui.plan.repo, None);
    assert!(!ui.plan.active_only);
}

#[test]
fn a_plan_that_is_not_an_object_loads_as_the_default() {
    let dir = TestDir::new("plan-not-an-object");
    for plan in [
        json!(3),
        json!("r1"),
        json!(["r1", true]),
        serde_json::Value::Null,
    ] {
        assert_eq!(loaded_plan(&dir, &plan), PlanFilter::default(), "{plan}");
    }
}

#[test]
fn a_plan_repo_that_is_not_text_loads_as_none_and_keeps_active_only() {
    let dir = TestDir::new("plan-bad-repo");
    for repo in [json!(7), json!(["r1"]), serde_json::Value::Null] {
        let plan = json!({ "repo": repo, "active_only": true });
        let loaded = loaded_plan(&dir, &plan);
        assert_eq!(loaded.repo, None, "{plan}");
        assert!(loaded.active_only, "{plan}");
    }
}

#[test]
fn a_plan_active_only_that_is_not_a_bool_loads_off_and_keeps_the_repo() {
    let dir = TestDir::new("plan-bad-active-only");
    for active_only in [json!("yes"), json!(1), serde_json::Value::Null] {
        let plan = json!({ "repo": "r1", "active_only": active_only });
        let loaded = loaded_plan(&dir, &plan);
        assert_eq!(loaded.repo.as_deref(), Some("r1"), "{plan}");
        assert!(!loaded.active_only, "{plan}");
    }
}

#[test]
fn a_plan_filter_round_trips() {
    let dir = TestDir::new("plan-round-trip");
    let state = UiState {
        plan: PlanFilter {
            repo: Some("r1".to_owned()),
            active_only: true,
            detail_width: Some(512.0),
        },
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0).plan, state.plan);
}

#[test]
fn the_toast_style_choices_round_trip() {
    let dir = TestDir::new("notify-toast-style-round-trip");
    let mut model = SidebarModel::default();
    for (choice, saved) in [
        (ToastStyle::App, json!("app")),
        (ToastStyle::Os, json!("os")),
    ] {
        assert!(model.set_toast_style(choice), "{saved} is a change");
        assert!(!model.set_toast_style(choice), "{saved} again is not");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(file["notifications"]["toast_style"], saved);
        assert_eq!(load_ui_state(&dir.0).notifications.toast_style, choice);
    }
}

#[test]
fn an_unknown_toast_style_loads_os_toasts() {
    let dir = TestDir::new("notify-toast-style-unknown");
    for value in [json!("banner"), json!(7), serde_json::Value::Null] {
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["toast_style"] = value.clone();
        let ui = load_released(&dir, &file);
        assert_eq!(ui.notifications.toast_style, ToastStyle::Os, "{value}");
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never, "{value}");
        assert!(!ui.notifications.finished, "{value}");
    }
}

#[test]
fn a_file_without_a_finished_grace_loads_five_seconds() {
    let dir = TestDir::new("notify-finished-grace-released");
    let file = v0_5_1_alpha_ui_file();
    assert!(
        file["notifications"].get("finished_grace_secs").is_none(),
        "no release before this one wrote finished_grace_secs"
    );
    let ui = load_released(&dir, &file);
    assert_eq!(
        ui.notifications.finished_grace_secs,
        DEFAULT_FINISHED_GRACE_SECS
    );
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
    assert!(!ui.notifications.finished, "the saved toggle survives");
    assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
}

#[test]
fn notification_settings_without_account_switches_reads_on() {
    let dir = TestDir::new("notify-account-switches-released");
    let mut file = v0_5_1_alpha_ui_file();
    file["notifications"] = json!({
        "awaiting_input": false,
        "finished": false,
        "skip_when": "never",
        "needs_you_sound": "off",
        "finished_sound": "off",
        "toast_style": "app",
        "finished_grace_secs": 2,
    });
    let ui = load_released(&dir, &file);
    assert!(
        ui.notifications.account_switches,
        "no release before this one wrote account_switches"
    );
    assert!(
        !ui.notifications.awaiting_input,
        "the saved toggle survives"
    );
    assert!(!ui.notifications.finished, "the saved toggle survives");
    assert_eq!(ui.notifications.skip_when, NotifySkip::Never);
    assert_eq!(ui.notifications.needs_you_sound, ToastSound::Off);
    assert_eq!(ui.notifications.finished_sound, ToastSound::Off);
    assert_eq!(ui.notifications.toast_style, ToastStyle::App);
    assert_eq!(ui.notifications.finished_grace_secs, 2);
}

#[test]
fn an_unknown_finished_grace_loads_five_seconds() {
    let dir = TestDir::new("notify-finished-grace-unknown");
    for value in [json!(7), json!(-1), json!("5"), serde_json::Value::Null] {
        let mut file = v0_5_1_alpha_ui_file();
        file["notifications"]["finished_grace_secs"] = value.clone();
        let ui = load_released(&dir, &file);
        assert_eq!(
            ui.notifications.finished_grace_secs, DEFAULT_FINISHED_GRACE_SECS,
            "{value}"
        );
        assert_eq!(ui.notifications.skip_when, NotifySkip::Never, "{value}");
        assert!(!ui.notifications.finished, "{value}");
    }
}

#[test]
fn the_finished_grace_round_trips() {
    let dir = TestDir::new("notify-finished-grace-round-trip");
    let mut model = SidebarModel::default();
    for secs in FINISHED_GRACE_CHOICES {
        assert!(model.set_finished_grace(secs), "{secs} s is a change");
        assert!(!model.set_finished_grace(secs), "{secs} s again is not");
        save_ui_state(&dir.0, model.ui_state()).expect("save");
        let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
        let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(file["notifications"]["finished_grace_secs"], json!(secs));
        assert_eq!(
            load_ui_state(&dir.0).notifications.finished_grace_secs,
            secs
        );
    }
}

#[test]
fn quick_shell_dir_is_set_and_round_trips() {
    let mut model = SidebarModel::default();
    assert_eq!(model.quick_shell_dir(), None);
    assert!(model.set_quick_shell_dir(Some("C:\\work\\deep")));
    assert!(
        !model.set_quick_shell_dir(Some("C:\\work\\deep")),
        "unchanged"
    );
    assert_eq!(model.quick_shell_dir(), Some("C:\\work\\deep"));

    let dir = TestDir::new("quick-shell");
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    assert_eq!(&load_ui_state(&dir.0), model.ui_state());

    assert!(model.set_quick_shell_dir(None));
    assert_eq!(model.quick_shell_dir(), None);
}

#[test]
fn last_repo_dir_round_trips_through_native_ui_json() {
    let mut model = SidebarModel::default();
    assert_eq!(model.last_repo_dir(), None);
    assert!(model.set_last_repo_dir("D:\\src"));
    assert!(!model.set_last_repo_dir("D:\\src"), "unchanged");
    assert_eq!(model.last_vscode_dir(), None);
    assert!(model.set_last_vscode_dir("E:\\workspaces"));
    assert!(!model.set_last_vscode_dir("E:\\workspaces"), "unchanged");

    let dir = TestDir::new("last-repo-dir");
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.last_repo_dir.as_deref(), Some("D:\\src"));
    assert_eq!(
        loaded.last_vscode_dir.as_deref(),
        Some("E:\\workspaces"),
        "the file picker's own folder round-trips too"
    );
    assert_eq!(&loaded, model.ui_state());
}

#[test]
fn an_old_ui_file_has_no_last_installed_version() {
    let dir = TestDir::new("no-last-installed-version");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "sidebar_collapsed": true, "quick_shell_dir": "C:\\work" }"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
    assert_eq!(
        loaded.last_installed_version, None,
        "an older file names no last installed version"
    );
}

#[test]
fn an_old_ui_file_without_last_repo_dir_loads() {
    let dir = TestDir::new("no-last-repo-dir");
    std::fs::write(
        dir.0.join(UI_FILE),
        r#"{ "sidebar_collapsed": true, "quick_shell_dir": "C:\\work" }"#,
    )
    .expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
    assert_eq!(loaded.quick_shell_dir.as_deref(), Some("C:\\work"));
    assert_eq!(
        loaded.last_repo_dir, None,
        "an older file has no repo folder"
    );
    assert_eq!(
        loaded.last_vscode_dir, None,
        "an older file has no VS Code folder either"
    );
}

#[test]
fn tab_font_sizes_clamp_clear_and_prune() {
    let mut model = SidebarModel::default();
    assert_eq!(model.tab_font_size("t1"), None);
    model.set_tab_font_size("t1", 20.4);
    model.set_tab_font_size("t2", 100.0);
    assert_eq!(model.tab_font_size("t1"), Some(20.0), "stored rounded");
    assert_eq!(model.tab_font_size("t2"), Some(32.0), "stored clamped");

    let live: std::collections::HashSet<&str> = ["t2"].into_iter().collect();
    assert!(model.prune_tab_font_sizes(&live), "t1's override went");
    assert_eq!(model.tab_font_size("t1"), None);
    assert!(!model.prune_tab_font_sizes(&live), "nothing left to prune");

    assert!(model.clear_tab_font_size("t2"));
    assert_eq!(model.tab_font_size("t2"), None);
    assert!(!model.clear_tab_font_size("t2"), "already clear");
}
