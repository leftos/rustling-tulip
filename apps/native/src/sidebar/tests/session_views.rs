//! Chat mode and width, and the saved views of sessions and transcripts.

use super::*;

#[test]
fn a_v0_5_1_alpha_file_without_a_chat_mode_loads_compact() {
    let dir = TestDir::new("chat-mode-v0-5-1-alpha");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
    assert_eq!(ui.chat_mode, ChatMode::Compact);
}

#[test]
fn a_v0_5_1_alpha_file_without_a_chat_max_width_loads_960() {
    let dir = TestDir::new("chat-max-width-v0-5-1-alpha");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());
    assert_eq!(ui.chat_max_width, 960);
}

#[test]
fn a_chat_max_width_round_trips_and_an_invalid_one_loads_960() {
    let dir = TestDir::new("chat-max-width");
    for width in [0, 1200] {
        let state = UiState {
            chat_max_width: width,
            ..UiState::default()
        };
        save_ui_state(&dir.0, &state).expect("save");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
                .expect("JSON");
        assert_eq!(file["chat_max_width"], width);
        assert_eq!(load_ui_state(&dir.0).chat_max_width, width);
    }
    for width in [
        json!("wide"),
        json!(-5),
        json!(800.5),
        json!(null),
        json!(u64::from(u32::MAX) + 1),
        json!([960]),
    ] {
        let file = json!({ "sidebar_collapsed": true, "chat_max_width": width });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            loaded.sidebar_collapsed,
            "{width}: the rest of the file loads"
        );
        assert_eq!(loaded.chat_max_width, 960, "{width}");
    }
}

#[test]
fn a_chat_mode_round_trips_and_an_unknown_one_loads_compact() {
    let dir = TestDir::new("chat-mode");
    let state = UiState {
        chat_mode: ChatMode::Comfortable,
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(file["chat_mode"], "comfortable");
    assert_eq!(load_ui_state(&dir.0).chat_mode, ChatMode::Comfortable);
    for mode in [json!("dense"), json!(3), json!(null), json!(["compact"])] {
        let file = json!({ "sidebar_collapsed": true, "chat_mode": mode });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            loaded.sidebar_collapsed,
            "{mode}: the rest of the file loads"
        );
        assert_eq!(loaded.chat_mode, ChatMode::Compact, "{mode}");
    }
}

#[test]
fn session_views_without_the_key_or_with_a_malformed_one_load_empty() {
    let older: UiState = serde_json::from_value(json!({ "sidebar_collapsed": true }))
        .expect("a file from before views were remembered");
    assert_eq!(older.session_views, SessionViews::default());
    let dir = TestDir::new("bad-session-views");
    for views in [json!(null), json!(5), json!("s1"), json!(["s1"])] {
        let file = json!({ "sidebar_collapsed": true, "session_views": views });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            loaded.sidebar_collapsed,
            "{views}: the rest of the file loads"
        );
        assert_eq!(
            loaded.session_views,
            SessionViews::default(),
            "{views}: no view is remembered"
        );
    }
}

#[test]
fn session_views_keep_only_chat_and_summary_entries_of_well_formed_hosts() {
    let loaded: UiState = serde_json::from_value(json!({
        "session_views": {
            "local": { "s1": "chat", "s2": "terminal", "s3": "summary", "s4": 7, "s6": "Summary" },
            "box.tail.ts.net": { "s9": "chat" },
            "ssh:dev": "chat",
            "ssh:old": ["s1"],
        },
    }))
    .expect("a layout");
    let views = &loaded.session_views;
    assert_eq!(views.get("local", "s1"), PaneView::Chat);
    assert_eq!(views.get("local", "s3"), PaneView::Summary);
    for other in ["s2", "s4", "s5", "s6", "s9"] {
        assert_eq!(views.get("local", other), PaneView::Terminal, "{other}");
    }
    assert_eq!(views.get("box.tail.ts.net", "s9"), PaneView::Chat);
    assert_eq!(views.get("box.tail.ts.net", "s1"), PaneView::Terminal);
    assert_eq!(
        serde_json::to_value(views).expect("serialize"),
        json!({ "box.tail.ts.net": { "s9": "chat" }, "local": { "s1": "chat", "s3": "summary" } })
    );
}

#[test]
fn a_remembered_summary_replaces_the_chat_and_a_terminal_forgets_it() {
    let mut views = SessionViews::default();
    assert!(views.remember("local", "s1", PaneView::Chat));
    assert!(views.remember("local", "s1", PaneView::Summary));
    assert!(
        !views.remember("local", "s1", PaneView::Summary),
        "no change"
    );
    assert_eq!(views.get("local", "s1"), PaneView::Summary);
    assert_eq!(
        serde_json::to_value(&views).expect("serialize"),
        json!({ "local": { "s1": "summary" } })
    );
    assert!(views.remember("local", "s1", PaneView::Terminal));
    assert_eq!(
        views,
        SessionViews::default(),
        "a host with none is left out"
    );
}

#[test]
fn a_remembered_view_round_trips_through_the_file() {
    let dir = TestDir::new("session-views");
    let mut model = model_with(vec![session("s1"), session("s2")]);
    assert!(model.remember_session_view("local", "s1", PaneView::Chat));
    assert!(
        !model.remember_session_view("local", "s1", PaneView::Chat),
        "no change"
    );
    assert!(model.remember_session_view("local", "s2", PaneView::Chat));
    assert!(model.remember_session_view("local", "s2", PaneView::Terminal));
    assert!(model.remember_session_view("local", "s3", PaneView::Summary));
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.session_views.get("local", "s1"), PaneView::Chat);
    assert_eq!(loaded.session_views.get("local", "s2"), PaneView::Terminal);
    assert_eq!(loaded.session_views.get("local", "s3"), PaneView::Summary);
}

#[test]
fn dropping_ended_sessions_forgets_only_the_current_hosts() {
    let mut model = model_with(vec![session("s1")]);
    model.remember_session_view("local", "s1", PaneView::Chat);
    model.remember_session_view("local", "gone", PaneView::Chat);
    model.remember_session_view("ssh:dev", "gone", PaneView::Chat);
    assert!(model.drop_ended_session_views(&HostKey::Local));
    assert!(
        !model.drop_ended_session_views(&HostKey::Local),
        "nothing more to drop"
    );
    assert_eq!(model.session_view("local", "s1"), PaneView::Chat);
    assert_eq!(model.session_view("local", "gone"), PaneView::Terminal);
    assert_eq!(
        model.session_view("ssh:dev", "gone"),
        PaneView::Chat,
        "another host's sessions are not judged by this host's list"
    );
    assert_eq!(
        serde_json::to_value(&model.ui_state().session_views).expect("serialize"),
        json!({ "local": { "s1": "chat" }, "ssh:dev": { "gone": "chat" } })
    );
}

#[test]
fn transcript_views_load_empty_from_a_file_without_them() {
    let older: UiState = serde_json::from_value(json!({
        "sidebar_collapsed": true,
        "session_views": { "local": { "s1": "chat" } },
    }))
    .expect("a file from before transcript views were saved");
    assert!(older.sidebar_collapsed, "the rest of the file loads");
    assert_eq!(older.transcript_views, TranscriptViews::default());
    assert_eq!(older.transcript_views.get("p1"), TranscriptView::Chat);
}

#[test]
fn a_malformed_transcript_views_value_or_entry_is_dropped() {
    let dir = TestDir::new("bad-transcript-views");
    for views in [
        json!("x"),
        json!([1]),
        json!({ "p1": "chat" }),
        json!({ "p1": 3 }),
    ] {
        let file = json!({ "sidebar_collapsed": true, "transcript_views": views });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            loaded.sidebar_collapsed,
            "{views}: the rest of the file loads"
        );
        assert_eq!(
            loaded.transcript_views,
            TranscriptViews::default(),
            "{views}: no view is remembered"
        );
    }
    let loaded: UiState = serde_json::from_value(json!({
        "transcript_views": { "p1": "log", "p2": "Log", "p3": null },
    }))
    .expect("a layout");
    assert_eq!(loaded.transcript_views.get("p1"), TranscriptView::Log);
    assert_eq!(
        serde_json::to_value(&loaded.transcript_views).expect("serialize"),
        json!({ "p1": "log" })
    );
}

#[test]
fn a_log_choice_round_trips_and_chat_is_never_written() {
    let dir = TestDir::new("transcript-views");
    let mut model = model_with(vec![session("s1")]);
    assert!(model.remember_transcript_view("p1", TranscriptView::Log));
    assert!(
        !model.remember_transcript_view("p1", TranscriptView::Log),
        "no change"
    );
    assert!(
        !model.remember_transcript_view("p2", TranscriptView::Chat),
        "Chat is what a pane not named opens in"
    );
    assert!(model.remember_transcript_view("p3", TranscriptView::Log));
    assert!(model.remember_transcript_view("p3", TranscriptView::Chat));
    save_ui_state(&dir.0, model.ui_state()).expect("save");
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read");
    let file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(file["transcript_views"], json!({ "p1": "log" }));
    let loaded = load_ui_state(&dir.0);
    assert_eq!(loaded.transcript_views.get("p1"), TranscriptView::Log);
    for pane in ["p2", "p3"] {
        assert_eq!(
            loaded.transcript_views.get(pane),
            TranscriptView::Chat,
            "{pane}"
        );
    }
}

#[test]
fn retain_transcript_views_drops_panes_it_refuses() {
    let mut model = model_with(vec![session("s1")]);
    model.remember_transcript_view("p1", TranscriptView::Log);
    model.remember_transcript_view("p2", TranscriptView::Log);
    assert!(model.retain_transcript_views(|pane| pane == "p1"));
    assert!(
        !model.retain_transcript_views(|pane| pane == "p1"),
        "nothing more to drop"
    );
    assert_eq!(model.transcript_view("p1"), TranscriptView::Log);
    assert_eq!(model.transcript_view("p2"), TranscriptView::Chat);
}

#[test]
fn move_sessions_moves_a_view_to_the_target_host() {
    let mut views = SessionViews::default();
    assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
    assert!(views.remember("ssh:dev", "d2", PaneView::Summary));
    assert!(views.move_sessions("ssh:dev", "box.tail.ts.net", &["d1".to_owned()]));
    assert_eq!(views.get("box.tail.ts.net", "d1"), PaneView::Chat);
    assert_eq!(
        views.get("ssh:dev", "d1"),
        PaneView::Terminal,
        "moved, not copied"
    );
    assert_eq!(
        views.get("ssh:dev", "d2"),
        PaneView::Summary,
        "an id not named stays under its host"
    );
    assert_eq!(
        serde_json::to_value(&views).expect("serialize"),
        json!({
            "box.tail.ts.net": { "d1": "chat" },
            "ssh:dev": { "d2": "summary" },
        })
    );
}

#[test]
fn move_sessions_keeps_the_targets_own_view() {
    let mut views = SessionViews::default();
    assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
    assert!(views.remember("box.tail.ts.net", "d1", PaneView::Summary));
    assert!(views.move_sessions("ssh:dev", "box.tail.ts.net", &["d1".to_owned()]));
    assert_eq!(views.get("box.tail.ts.net", "d1"), PaneView::Summary);
    assert_eq!(
        serde_json::to_value(&views).expect("serialize"),
        json!({ "box.tail.ts.net": { "d1": "summary" } }),
        "the target's own view wins and the old one is dropped"
    );
}

#[test]
fn move_sessions_leaves_ids_not_named_under_the_old_host() {
    let mut views = SessionViews::default();
    assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
    assert!(
        !views.move_sessions("ssh:dev", "local", &["s9".to_owned()]),
        "an id the old host does not hold moves nothing"
    );
    assert!(
        !views.move_sessions("gone", "local", &["d1".to_owned()]),
        "a host with no views moves nothing"
    );
    assert!(
        !views.move_sessions("ssh:dev", "ssh:dev", &["d1".to_owned()]),
        "moving a host onto itself changes nothing"
    );
    assert_eq!(
        serde_json::to_value(&views).expect("serialize"),
        json!({ "ssh:dev": { "d1": "chat" } })
    );
}

#[test]
fn move_sessions_drops_an_emptied_host() {
    let mut views = SessionViews::default();
    assert!(views.remember("ssh:dev", "d1", PaneView::Chat));
    assert!(views.move_sessions("ssh:dev", "local", &["d1".to_owned()]));
    assert_eq!(
        serde_json::to_value(&views).expect("serialize"),
        json!({ "local": { "d1": "chat" } }),
        "the emptied host key is not written"
    );
}

#[test]
fn a_hosts_views_survive_a_switch_to_another_host_and_a_save_there() {
    let dir = TestDir::new("session-views-hosts");
    let mut model = model_with(vec![session("a1")]);
    model.remember_session_view("local", "a1", PaneView::Chat);
    let remote = HostKey::Remote("ssh:dev".to_owned());
    model.apply(
        &remote,
        &DaemonMessage::Sessions {
            sessions: vec![session("b1")],
        },
    );
    model.remember_session_view("ssh:dev", "b1", PaneView::Chat);
    model.drop_ended_session_views(&remote);
    save_ui_state(&dir.0, model.ui_state()).expect("save on host B");
    let mut back = SidebarModel::new(load_ui_state(&dir.0));
    back.apply(
        &HostKey::Local,
        &DaemonMessage::Sessions {
            sessions: vec![session("a1")],
        },
    );
    back.drop_ended_session_views(&HostKey::Local);
    assert_eq!(back.session_view("local", "a1"), PaneView::Chat);
    assert_eq!(back.session_view("ssh:dev", "b1"), PaneView::Chat);
}
