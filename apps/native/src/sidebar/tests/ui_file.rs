//! The saved UI file: defaults, a corrupt file, fonts, the frame width and the
//! theme key.

use super::*;

#[test]
fn missing_ui_file_gives_defaults() {
    let dir = TestDir::new("missing");
    assert_eq!(load_ui_state(&dir.0), UiState::default());
}

#[test]
fn corrupt_ui_file_gives_defaults() {
    let dir = TestDir::new("corrupt");
    let state = UiState {
        sidebar_width: 432.0,
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    std::fs::write(dir.0.join(UI_FILE), "{ not json").expect("write corrupt file");
    assert_eq!(load_ui_state(&dir.0), UiState::default());
}

#[test]
fn a_ui_file_that_is_not_utf8_keeps_a_copy() {
    let dir = TestDir::new("not-utf8");
    let raw = b"{\"a\":\"\xFF\xFE\"}".to_vec();
    std::fs::write(dir.0.join(UI_FILE), &raw).expect("write the file");

    assert_eq!(load_ui_state(&dir.0), UiState::default());

    let copies = kept_ui_copies(&dir);
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert_eq!(
        std::fs::read(&copies[0]).expect("read the copy"),
        raw,
        "the copy holds the exact bytes"
    );
    let saved = std::fs::read(dir.0.join(UI_FILE)).expect("read the file");
    assert!(
        String::from_utf8(saved).is_ok(),
        "the file is valid UTF-8 again"
    );
}

#[test]
fn partial_ui_file_fills_defaults() {
    let dir = TestDir::new("partial");
    std::fs::write(dir.0.join(UI_FILE), r#"{ "sidebar_collapsed": true }"#).expect("write");
    let loaded = load_ui_state(&dir.0);
    assert!(loaded.sidebar_collapsed);
    assert!((loaded.sidebar_width - DEFAULT_WIDTH).abs() < f32::EPSILON);
    assert!(
        loaded.quick_shell_dir.is_none(),
        "an older file has no folder"
    );
}

#[test]
fn ui_font_family_round_trips_and_defaults_to_none() {
    assert_eq!(UiState::default().ui_font_family, None);
    let dir = TestDir::new("ui-font");
    let state = UiState {
        ui_font_family: Some("Inter".to_owned()),
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(
        load_ui_state(&dir.0).ui_font_family.as_deref(),
        Some("Inter")
    );

    let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
        .expect("a file from before the UI font was saved");
    assert_eq!(older.ui_font_family, None, "absent: the default family");
}

#[test]
fn ui_state_without_ui_text_size_loads_0() {
    assert_eq!(UiState::default().ui_text_size, 0);
    let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
        .expect("a file from before the UI text size was saved");
    assert_eq!(older.ui_text_size, 0, "absent: no offset");
}

#[test]
fn ui_state_round_trips_ui_text_size() {
    let dir = TestDir::new("ui-text-size");
    let state = UiState {
        ui_text_size: -2,
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0).ui_text_size, -2);
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["ui_text_size"], -2, "saved as an integer");
}

#[test]
fn an_out_of_range_ui_text_size_clamps_on_load() {
    let load = |value: serde_json::Value| -> UiState {
        serde_json::from_value(json!({ "sidebar_width": 300.0, "ui_text_size": value }))
            .expect("a UI text size never fails the file")
    };
    assert_eq!(load(json!(9)).ui_text_size, 4, "above: the largest");
    assert_eq!(load(json!(-50)).ui_text_size, -2, "below: the smallest");
    assert_eq!(load(json!(100_000)).ui_text_size, 4, "past an i8");
    assert_eq!(load(json!(u64::MAX)).ui_text_size, 4, "past an i64");
    assert_eq!(load(json!(3)).ui_text_size, 3, "in range: kept");
    let bad = load(json!("big"));
    assert_eq!(bad.ui_text_size, 0, "not a whole number: no offset");
    assert!(
        (bad.sidebar_width - 300.0).abs() < f32::EPSILON,
        "the rest of the file loads"
    );
}

#[test]
fn ui_state_without_ui_font_weight_loads_400() {
    assert_eq!(UiState::default().ui_font_weight, 400);
    let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
        .expect("a file from before the UI weight was saved");
    assert_eq!(older.ui_font_weight, 400, "absent: Regular");
}

#[test]
fn ui_state_round_trips_ui_font_weight() {
    let dir = TestDir::new("ui-font-weight");
    let state = UiState {
        ui_font_weight: 600,
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0).ui_font_weight, 600);
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["ui_font_weight"], 600, "saved as a number");
}

#[test]
fn an_unknown_ui_font_weight_loads_400() {
    let load = |value: serde_json::Value| -> UiState {
        serde_json::from_value(json!({ "sidebar_width": 300.0, "ui_font_weight": value }))
            .expect("a UI weight never fails the file")
    };
    assert_eq!(load(json!(500)).ui_font_weight, 500, "offered: kept");
    for bad in [
        json!(450),
        json!(700),
        json!(-400),
        json!(100_000),
        json!(500.5),
        json!("bold"),
        serde_json::Value::Null,
    ] {
        assert_eq!(load(bad.clone()).ui_font_weight, 400, "{bad}");
    }
    assert!(
        (load(json!("bold")).sidebar_width - 300.0).abs() < f32::EPSILON,
        "the rest of the file loads"
    );
}

#[test]
fn ui_state_round_trips_terminal_frame_width() {
    let dir = TestDir::new("frame-width");
    let state = UiState {
        terminal_frame_width: Some(2),
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0).terminal_frame_width, Some(2));
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["terminal_frame_width"], 2, "saved as a number");
}

#[test]
fn set_terminal_frame_width_stores_only_an_offered_width_other_than_the_default() {
    let mut model = SidebarModel::default();
    model.set_terminal_frame_width(Some(4));
    assert_eq!(model.ui_state().terminal_frame_width, Some(4));
    model.set_terminal_frame_width(Some(0));
    assert_eq!(
        model.ui_state().terminal_frame_width,
        Some(0),
        "Off is kept"
    );
    model.set_terminal_frame_width(Some(appearance::DEFAULT_FRAME_WIDTH));
    assert_eq!(
        model.ui_state().terminal_frame_width,
        None,
        "the default width stores nothing, so it reads as built-in"
    );
    assert_eq!(model.app_frame_width(), appearance::DEFAULT_FRAME_WIDTH);
    model.set_terminal_frame_width(Some(4));
    model.set_terminal_frame_width(Some(7));
    assert_eq!(model.ui_state().terminal_frame_width, None, "out of range");
    model.set_terminal_frame_width(Some(4));
    model.set_terminal_frame_width(None);
    assert_eq!(model.ui_state().terminal_frame_width, None);
}

#[test]
fn ui_state_without_terminal_frame_width_loads_none() {
    assert_eq!(UiState::default().terminal_frame_width, None);
    let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
        .expect("a file from before the frame width was saved");
    assert_eq!(older.terminal_frame_width, None, "absent: the default");
    let null: UiState =
        serde_json::from_value(json!({ "sidebar_width": 300.0, "terminal_frame_width": null }))
            .expect("a null frame width");
    assert_eq!(null.terminal_frame_width, None);
}

#[test]
fn an_unoffered_terminal_frame_width_loads_none() {
    let load = |value: serde_json::Value| -> UiState {
        serde_json::from_value(json!({ "sidebar_width": 300.0, "terminal_frame_width": value }))
            .expect("a frame width never fails the file")
    };
    assert_eq!(
        load(json!(0)).terminal_frame_width,
        Some(0),
        "offered: kept"
    );
    assert_eq!(
        load(json!(6)).terminal_frame_width,
        Some(6),
        "offered: kept"
    );
    for bad in [json!(7), json!(-1), json!("x"), json!(2.5), json!(100_000)] {
        let loaded = load(bad.clone());
        assert_eq!(loaded.terminal_frame_width, None, "{bad}");
        assert!(
            (loaded.sidebar_width - 300.0).abs() < f32::EPSILON,
            "the rest of the file loads: {bad}"
        );
    }
}

#[test]
fn ui_state_without_a_theme_key_loads_none() {
    assert_eq!(UiState::default().theme, None);
    let older: UiState = serde_json::from_value(json!({ "sidebar_width": 300.0 }))
        .expect("a file without a theme key");
    assert_eq!(older.theme, None, "absent: the built-in theme");
}

#[test]
fn ui_state_round_trips_its_theme_key() {
    let dir = TestDir::new("theme-key");
    let state = UiState {
        theme: Some("late-night".to_owned()),
        ..UiState::default()
    };
    save_ui_state(&dir.0, &state).expect("save");
    assert_eq!(load_ui_state(&dir.0).theme.as_deref(), Some("late-night"));
    let text = std::fs::read_to_string(dir.0.join(UI_FILE)).expect("the saved layout");
    let saved: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(saved["theme"], "late-night");
}
