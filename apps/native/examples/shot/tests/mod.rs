//! The shot's tests: every view builds its fixture, and the saved layout is seeded and cleared.

use std::path::{Path, PathBuf};

use chrono::Utc;
use serde_json::{Value, json};

use crate::fixture::{Fixture, parse_message};
use crate::shot::Shot;
use crate::view::View;

#[test]
fn every_view_has_a_fixture() {
    for view in View::ALL {
        let built = Fixture::build(view, Utc::now());
        assert!(
            built.is_ok(),
            "the {} fixture: {:?}",
            view.name(),
            built.err()
        );
    }
}

#[test]
fn a_message_that_is_malformed_does_not_parse() {
    let malformed = parse_message(json!({ "type": "repos" }));
    assert!(
        malformed.is_err(),
        "a repos message without its repos field parsed"
    );
}

#[test]
fn main_compact_seeds_compact_density() {
    let dir = scratch_dir("main-compact");
    shot(View::MainCompact, dir.clone())
        .prepare()
        .expect("preparing the main-compact shot");
    let file = dir.join("native-ui.json");
    let text = std::fs::read_to_string(&file).expect("the layout the shot saved");
    let layout: Value = serde_json::from_str(&text).expect("the saved layout parses");
    assert_eq!(
        layout
            .pointer("/general/leaf_density")
            .and_then(Value::as_str),
        Some("compact"),
        "the shot saved {text}"
    );
}

#[test]
fn main_clears_saved_ui_state() {
    let dir = scratch_dir("main-clears");
    shot(View::MainCompact, dir.clone())
        .prepare()
        .expect("preparing the main-compact shot");
    let file = dir.join("native-ui.json");
    assert!(file.exists(), "the main-compact shot saved no layout");
    shot(View::Main, dir.clone())
        .prepare()
        .expect("preparing the main shot");
    assert!(!file.exists(), "the main shot left a saved layout behind");
}

/// A shot whose layout file lands in a `.ui` folder of its own under the
/// repo's `.tmp/`, named after the test that asked for it.
fn shot(view: View, ui_dir: PathBuf) -> Shot {
    Shot {
        view,
        out: ui_dir.join("shot.png"),
        ui_dir,
    }
}

/// `.tmp/shot-tests/<name>/.ui` under the repo root.
fn scratch_dir(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the native client's folder has no repo root two levels up");
    root.join(".tmp").join("shot-tests").join(name).join(".ui")
}
