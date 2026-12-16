//! The saved quick replies and key grid of the phone.

use super::*;

/// Reply groups as the phone's Quick reply tests write them.
fn reply_groups(entries: &[(&str, &[&str])]) -> Vec<ReplyGroup> {
    entries
        .iter()
        .map(|(title, replies)| ReplyGroup {
            title: (*title).to_owned(),
            replies: replies.iter().map(|reply| (*reply).to_owned()).collect(),
        })
        .collect()
}

#[test]
fn phone_replies_absent_from_a_v0_5_1_alpha_file_load_as_defaults() {
    let dir = TestDir::new("phone-replies-absent");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());

    assert_eq!(
        ui.phone_agent_replies, None,
        "absent: the agent defaults show"
    );
    assert_eq!(
        ui.phone_shell_replies, None,
        "absent: the shell defaults show"
    );
}

#[test]
fn phone_replies_round_trip() {
    let dir = TestDir::new("phone-replies-round-trip");
    let state = UiState {
        phone_agent_replies: Some(reply_groups(&[("mine", &["run the tests"])])),
        phone_shell_replies: Some(Vec::new()),
        ..UiState::default()
    };

    save_ui_state(&dir.0, &state).expect("save");

    assert_eq!(load_ui_state(&dir.0), state);
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["phone_agent_replies"][0]["title"], "mine");
    assert_eq!(
        saved["phone_shell_replies"],
        json!([]),
        "an empty set is kept"
    );
}

#[test]
fn phone_replies_null_loads_as_absent() {
    let state: UiState = serde_json::from_value(json!({
        "phone_agent_replies": null,
        "phone_shell_replies": null,
    }))
    .expect("null reply sets");

    assert_eq!(state.phone_agent_replies, None);
    assert_eq!(state.phone_shell_replies, None);
}

#[test]
fn phone_replies_that_are_not_a_list_load_as_absent() {
    for bad in [
        json!(5),
        json!("yes"),
        json!(true),
        json!({ "title": "confirm" }),
    ] {
        let state: UiState = serde_json::from_value(json!({
            "sidebar_collapsed": true,
            "phone_agent_replies": bad,
        }))
        .expect("a reply set never fails the file");

        assert_eq!(state.phone_agent_replies, None, "{bad}");
        assert!(state.sidebar_collapsed, "{bad}: the rest of the file loads");
    }
}

#[test]
fn phone_reply_group_that_does_not_decode_is_dropped() {
    let state: UiState = serde_json::from_value(json!({
        "phone_agent_replies": [
            { "title": "mine", "replies": ["ok"] },
            { "title": "bad", "replies": "yes" },
            "not a group",
            { "replies": ["no title"] },
            { "title": "more" },
        ],
    }))
    .expect("a group never fails the file");

    assert_eq!(
        state.phone_agent_replies,
        Some(reply_groups(&[("mine", &["ok"]), ("more", &[])])),
        "only the groups that decode stay, in their order"
    );
}

#[test]
fn phone_replies_load_normalised() {
    let state: UiState = serde_json::from_value(json!({
        "phone_agent_replies": [
            { "title": "  mine ", "replies": ["run the tests", " ", "a\nb"] },
            { "title": "mine", "replies": ["again"] },
            { "title": "", "replies": [] },
        ],
    }))
    .expect("a reply set loads");

    assert_eq!(
        state.phone_agent_replies,
        Some(reply_groups(&[
            ("mine", &["run the tests"]),
            ("mine 2", &["again"]),
            ("Group", &[]),
        ]))
    );
}

/// Every named key this build's key grid knows, in the picker's order.
const EVERY_NAMED: [NamedKey; 24] = [
    NamedKey::Esc,
    NamedKey::Tab,
    NamedKey::Enter,
    NamedKey::Backspace,
    NamedKey::Up,
    NamedKey::Down,
    NamedKey::Left,
    NamedKey::Right,
    NamedKey::Home,
    NamedKey::End,
    NamedKey::PageUp,
    NamedKey::PageDown,
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
];

/// The grid the phone key tests save: a chord, a sequence, every named
/// key, and the three protected kinds.
fn phone_keys_fixture() -> Vec<GridKey> {
    let press = |key: StepKey| Step {
        ctrl: false,
        alt: false,
        shift: false,
        key,
    };
    let sequence = EVERY_NAMED
        .iter()
        .map(|name| press(StepKey::Named { name: *name }))
        .collect();
    vec![
        GridKey {
            id: "ctrl-b".to_owned(),
            label: "Ctrl+B".to_owned(),
            action: KeyAction::Send {
                steps: vec![Step {
                    ctrl: true,
                    alt: false,
                    shift: false,
                    key: StepKey::Char { value: 'b' },
                }],
            },
        },
        GridKey {
            id: "vim-save".to_owned(),
            label: "vim save".to_owned(),
            action: KeyAction::Send {
                steps: vec![
                    press(StepKey::Named {
                        name: NamedKey::Esc,
                    }),
                    press(StepKey::Char { value: ':' }),
                    press(StepKey::Char { value: 'w' }),
                    press(StepKey::Named {
                        name: NamedKey::Enter,
                    }),
                ],
            },
        },
        GridKey {
            id: "all-named".to_owned(),
            label: "All".to_owned(),
            action: KeyAction::Send { steps: sequence },
        },
        GridKey {
            id: "ctrl".to_owned(),
            label: "Ctrl".to_owned(),
            action: KeyAction::Ctrl,
        },
        GridKey {
            id: "paste".to_owned(),
            label: "Paste".to_owned(),
            action: KeyAction::Paste,
        },
        GridKey {
            id: "quick".to_owned(),
            label: "Quick".to_owned(),
            action: KeyAction::Quick,
        },
    ]
}

/// The steps one press of `key` can make of a save the tests load.
fn loaded_step(key: StepKey) -> Step {
    Step {
        ctrl: false,
        alt: false,
        shift: false,
        key,
    }
}

#[test]
fn phone_keys_absent_from_a_v0_5_1_alpha_file_load_as_defaults() {
    let dir = TestDir::new("phone-keys-absent");
    let ui = load_released(&dir, &v0_5_1_alpha_ui_file());

    assert_eq!(ui.phone_keys, None, "absent: the built-in grid shows");
}

#[test]
fn phone_keys_round_trip() {
    let dir = TestDir::new("phone-keys-round-trip");
    let state = UiState {
        phone_keys: Some(phone_keys_fixture()),
        ..UiState::default()
    };

    save_ui_state(&dir.0, &state).expect("save");

    assert_eq!(load_ui_state(&dir.0), state);
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["phone_keys"][0]["id"], "ctrl-b");
    assert_eq!(saved["phone_keys"][0]["action"]["kind"], "send");
    assert_eq!(saved["phone_keys"][3]["action"]["kind"], "ctrl");
    assert_eq!(saved["phone_keys"][5]["action"]["kind"], "quick");
}

#[test]
fn phone_keys_with_an_unknown_kind_load_as_unknown() {
    let state: UiState = serde_json::from_value(json!({
        "phone_keys": [
            { "id": "macro", "label": "Macro", "action": { "kind": "macro" } },
            { "id": "mouse", "label": "Mouse", "action": { "kind": "send", "steps": [
                { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "mouse" } }
            ] } },
            { "id": "f13", "label": "F13", "action": { "kind": "send", "steps": [
                { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "named", "name": "f13" } }
            ] } },
        ],
    }))
    .expect("a key kind never fails the file");
    let keys = state.phone_keys.expect("the grid loads");

    assert_eq!(keys[0].action, KeyAction::Unknown);
    assert_eq!(keys[0].label, "Macro", "kept, drawn dimmed");
    assert_eq!(
        keys[1].action,
        KeyAction::Send {
            steps: vec![loaded_step(StepKey::Unknown)]
        }
    );
    assert_eq!(
        keys[2].action,
        KeyAction::Send {
            steps: vec![loaded_step(StepKey::Named {
                name: NamedKey::Unknown
            })]
        }
    );
    assert_eq!(keys.len(), 6, "Ctrl, Paste and Quick join them");
}

#[test]
fn phone_keys_that_are_not_a_list_load_as_absent() {
    for bad in [json!(5), json!("esc"), json!(true), json!({ "id": "esc" })] {
        let state: UiState = serde_json::from_value(json!({
            "sidebar_collapsed": true,
            "phone_keys": bad,
        }))
        .expect("a key grid never fails the file");

        assert_eq!(state.phone_keys, None, "{bad}");
        assert!(state.sidebar_collapsed, "{bad}: the rest of the file loads");
    }
}

#[test]
fn phone_key_that_does_not_decode_is_dropped() {
    let state: UiState = serde_json::from_value(json!({
        "phone_keys": [
            { "id": "esc", "label": "Esc", "action": { "kind": "send", "steps": [
                { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "char", "value": "ab" } }
            ] } },
            { "id": "tab", "label": "Tab", "action": { "kind": "send", "steps": [
                { "ctrl": false, "alt": false, "shift": false, "key": { "kind": "named", "name": "tab" } }
            ] } },
            { "label": "No action" },
        ],
    }))
    .expect("a key never fails the file");

    let keys = state.phone_keys.expect("the grid loads");
    assert_eq!(keys[0].id, "tab", "only the key that decodes stays");
}

#[test]
fn phone_keys_load_normalised() {
    let state: UiState = serde_json::from_value(json!({
        "phone_keys": [
            { "id": "esc", "label": " ", "action": { "kind": "send", "steps": [
                { "ctrl": true, "alt": false, "shift": false, "key": { "kind": "char", "value": "b" } }
            ] } },
            { "id": "Bad Id", "label": "Bad", "action": { "kind": "unknown" } },
            { "id": "esc", "label": "Again", "action": { "kind": "unknown" } },
            { "id": "paste", "label": "Paste", "action": { "kind": "paste" } },
            { "id": "paste-2", "label": "Paste again", "action": { "kind": "paste" } },
        ],
    }))
    .expect("a key grid loads");

    let keys = state.phone_keys.expect("the grid loads");
    let ids: Vec<&str> = keys.iter().map(|key| key.id.as_str()).collect();
    assert_eq!(ids, ["esc", "key-1", "key-2", "paste", "ctrl", "quick"]);
    assert_eq!(
        keys[0].label, "Ctrl+B",
        "a blank label takes the derived one"
    );
    assert_eq!(keys[3].action, KeyAction::Paste, "the first Paste stays");
}
