//! Saved pop-outs: new keys, round trips and entries that do not decode.

use super::*;

fn pane_popout(tab_id: &str, pane_id: &str) -> SavedPopout {
    SavedPopout {
        key: PopoutKey::Pane {
            tab_id: tab_id.to_owned(),
            pane_id: pane_id.to_owned(),
        },
        window: None,
    }
}

fn placed_at(x: f32) -> WindowState {
    WindowState {
        x,
        y: 50.0,
        width: 900.0,
        height: 600.0,
        maximized: false,
        display_uuid: None,
        frame: true,
    }
}

#[test]
fn rekeying_onto_a_saved_key_drops_the_old_one() {
    let old = SavedPopout {
        window: Some(placed_at(40.0)),
        ..pane_popout("t1", "p1")
    };
    let new = SavedPopout {
        window: Some(placed_at(700.0)),
        ..pane_popout("t2", "p1")
    };
    let mut model = SidebarModel::default();
    model.set_saved_popouts(vec![old.clone(), new.clone()]);

    assert!(model.rekey_saved_popout(&old.key, new.key.clone(), SavedKeyClash::KeepMoved));

    assert_eq!(
        model.take_saved_popouts(),
        [SavedPopout {
            key: new.key,
            window: old.window,
        }],
        "the key is saved once, with the moved window's placement"
    );
}

#[test]
fn a_waiting_popout_rekeyed_onto_an_open_window_keeps_the_open_windows_place() {
    let open = SavedPopout {
        key: PopoutKey::session(&crate::target::HostKey::Remote("e".to_owned()), "s"),
        window: Some(placed_at(40.0)),
    };
    let waiting = SavedPopout {
        key: PopoutKey::session(&crate::target::HostKey::Remote("k".to_owned()), "s"),
        window: Some(placed_at(700.0)),
    };
    let mut model = SidebarModel::default();
    model.set_saved_popouts(vec![open.clone(), waiting.clone()]);

    assert!(model.rekey_saved_popout(&waiting.key, open.key.clone(), SavedKeyClash::KeepExisting));

    assert_eq!(
        model.take_saved_popouts(),
        [open],
        "the open window's saved place stays; the waiting entry goes"
    );
}

#[test]
fn rekeying_a_key_onto_itself_changes_nothing() {
    let saved = SavedPopout {
        window: Some(placed_at(40.0)),
        ..pane_popout("t1", "p1")
    };
    let mut model = SidebarModel::default();
    model.set_saved_popouts(vec![saved.clone()]);

    for clash in [SavedKeyClash::KeepMoved, SavedKeyClash::KeepExisting] {
        assert!(!model.rekey_saved_popout(&saved.key, saved.key.clone(), clash));
    }

    assert_eq!(model.take_saved_popouts(), [saved]);
}

#[test]
fn ui_state_round_trips_its_popouts() {
    let dir = TestDir::new("popouts");
    let state = UiState {
        popouts: vec![
            SavedPopout {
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
                    display_uuid: Some("secondary".to_owned()),
                    frame: true,
                }),
            },
            pane_popout("t1", "p1"),
        ],
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0), state);
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(UI_FILE)).expect("read"))
            .expect("JSON");
    assert_eq!(
        file["popouts"][1],
        json!({ "key": { "kind": "pane", "tab_id": "t1", "pane_id": "p1" }, "window": null })
    );
}

#[test]
fn ui_state_without_popouts_loads_empty() {
    let older: UiState = serde_json::from_value(json!({ "sidebar_collapsed": true }))
        .expect("a file from before pop-outs were saved");
    assert_eq!(older.popouts, Vec::<SavedPopout>::new());
    let null: UiState = serde_json::from_value(json!({ "popouts": null })).expect("a null list");
    assert_eq!(null.popouts, Vec::<SavedPopout>::new());
}

#[test]
fn ui_state_skips_an_undecodable_popout() {
    let dir = TestDir::new("bad-popouts");
    let file = json!({
        "sidebar_collapsed": true,
        "popouts": [
            { "key": { "kind": "pane", "tab_id": "t1", "pane_id": "p1" }, "window": null },
            { "key": { "kind": "window", "id": "w1" } },
            { "key": { "kind": "tab" } },
            "not a pop-out",
            { "key": { "kind": "pane", "tab_id": "t2", "pane_id": "p2" } },
        ],
    });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.sidebar_collapsed, "the rest of the file still loads");
    assert_eq!(
        loaded.popouts,
        vec![pane_popout("t1", "p1"), pane_popout("t2", "p2")],
        "only the entries that decode stay, in their order"
    );
}

#[test]
fn ui_state_with_a_non_list_popouts_keeps_every_other_setting() {
    let dir = TestDir::new("non-list-popouts");
    let not_lists = [
        json!(5),
        json!("t1"),
        json!(true),
        json!({ "key": { "kind": "tab", "tab_id": "t1" } }),
    ];
    for popouts in not_lists {
        let file = json!({ "sidebar_collapsed": true, "popouts": popouts });
        std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
        let loaded = load_ui_state(&dir.0);
        assert!(
            loaded.sidebar_collapsed,
            "{popouts}: the rest of the file loads"
        );
        assert_eq!(
            loaded.popouts,
            Vec::<SavedPopout>::new(),
            "{popouts}: no pop-out reopens"
        );
    }
}

#[test]
fn a_saved_popout_with_a_bad_place_keeps_its_key() {
    let dir = TestDir::new("bad-popout-place");
    let file = json!({
        "popouts": [
            { "key": { "kind": "pane", "tab_id": "t1", "pane_id": "p1" }, "window": "nowhere" },
            { "key": { "kind": "pane", "tab_id": "t2", "pane_id": "p2" }, "window": { "x": "left" } },
            { "key": { "kind": "nowhere" }, "window": null },
        ],
    });
    std::fs::write(dir.0.join(UI_FILE), file.to_string()).expect("write");
    assert_eq!(
        load_ui_state(&dir.0).popouts,
        vec![pane_popout("t1", "p1"), pane_popout("t2", "p2")],
        "a bad place loads as none; only the entry whose key does not decode is dropped"
    );
}
