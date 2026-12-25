//! The driver's requests (feature `driver`), answered in-process against the
//! harness window: version, state, the registry's names and keys.
#![cfg(feature = "driver")]

use crate::support;

use std::path::{Path, PathBuf};

use gpui::{Capslock, Modifiers, ModifiersChangedEvent, PlatformInput, TestAppContext};
use protocol::ClientMessage;
use rustling_tulip_native::clipboard;
use rustling_tulip_native::driver::handlers::{handle, wait_read};
use rustling_tulip_native::driver::protocol::{ErrorCode, Failure, Outcome, Reply, Request};
use rustling_tulip_native::driver::wait::parse_predicate;
use rustling_tulip_native::{ToastAction, ToastKind, ToastSpec};
use serde_json::{Value, json};
use support::{Fixture, Harness, Opened, TestDir, pane, repo, session, tab};

/// Repos `r1` and `r2`, one session of `r1` alone in pane `p1` of tab `t1`.
fn two_repos() -> Fixture {
    let mut fixture = Fixture::single(session("s1").in_repo("r1").build());
    fixture.repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    fixture
}

/// Sessions `s1` and `s2` in panes `p1` of tab `t1` and `p2` of tab `t2`.
fn two_tabs() -> Fixture {
    Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ],
        ..Fixture::default()
    }
}

/// The folder and name of every `AddRepo` in `sent`.
fn added(sent: &[ClientMessage]) -> Vec<(String, Option<String>)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::AddRepo { path, name } => Some((path.clone(), name.clone())),
            _ => None,
        })
        .collect()
}

/// `two_repos`, `s1`'s scrollback answered, its pane clicked so it holds
/// the keyboard, and everything sent so far drained.
fn focused_pane<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, &two_repos());
    h.answer_scrollback("s1", b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h
}

/// The reply to `method` with `params`, sent once the window has settled.
fn call(h: &mut Harness<'_>, method: &str, params: Value) -> Reply {
    h.cx.run_until_parked_with_frame();
    let request = Request {
        id: 7,
        method: method.to_owned(),
        params,
    };
    let root = h.root.clone();
    let reply =
        h.cx.update(|window, cx| handle(&request, &root, window, cx));
    h.cx.run_until_parked_with_frame();
    assert_eq!(reply.id, 7, "the reply answers the request's id");
    reply
}

/// The result of `method`, failing the spec with the error it got instead.
#[expect(
    clippy::panic,
    reason = "an error reply fails the spec with the failure it carries"
)]
fn result(h: &mut Harness<'_>, method: &str, params: Value) -> Value {
    match call(h, method, params).outcome {
        Outcome::Result(result) => result,
        Outcome::Error(failure) => panic!("{method} failed: {failure:?}"),
    }
}

/// The failure of `method`, failing the spec when it succeeded instead.
#[expect(
    clippy::panic,
    reason = "a result fails the spec with the result it carries"
)]
fn failure(h: &mut Harness<'_>, method: &str, params: Value) -> Failure {
    match call(h, method, params).outcome {
        Outcome::Error(failure) => failure,
        Outcome::Result(result) => panic!("{method} succeeded: {result}"),
    }
}

#[gpui::test]
fn driver_ping_answers_the_version(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    assert_eq!(
        result(&mut h, "ping", Value::Null),
        json!({"version": env!("CARGO_PKG_VERSION")})
    );
}

#[gpui::test]
fn driver_unknown_method_lists_methods(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(&mut h, "nope", json!({}));
    assert_eq!(failed.code, ErrorCode::UnknownMethod);
    assert_eq!(failed.message, "unknown method: nope");
    assert_eq!(
        failed.hint.as_deref(),
        Some(
            "methods: action, cancel, click, clipboard, drag, find, key, move, pane_text, panic, paste, ping, \
             release, screenshot, state, type_text, wait_for, wheel"
        )
    );
}

/// What a drag or wheel request with `modifiers` is refused with.
const MODIFIERS_HINT: &str = "only click and move take modifiers: drag and wheel are posted, and posted input cannot carry them";

#[gpui::test]
fn driver_pointer_with_modifiers_is_refused(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    let row = json!({"element": "container-repo:r1"});

    for (method, params) in [
        (
            "wheel",
            json!({"element": "container-repo:r1", "notches": 1, "modifiers": {"shift": true}}),
        ),
        (
            "drag",
            json!({"from": row, "to": {"element": "container-repo:r2"}, "modifiers": {}}),
        ),
    ] {
        let failed = failure(&mut h, method, params.clone());
        assert_eq!(failed.code, ErrorCode::Refused, "{method} {params}");
        assert_eq!(
            failed.hint.as_deref(),
            Some(MODIFIERS_HINT),
            "{method} {params}"
        );
    }
    let moved = result(
        &mut h,
        "move",
        json!({"element": "container-repo:r1", "modifiers": {"shift": true}}),
    );
    assert_eq!(
        moved["dispatched"],
        json!(true),
        "move takes modifiers: {moved}"
    );
}

/// A shell session whose folder is `dir`, alone in pane `p1`, its scrollback
/// answered, the pane focused, and its pty printing a link to
/// `docs/notes.md`, which `dir` holds; returns the harness and the file.
fn notes_link<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, PathBuf) {
    let file = write_file(dir.path(), "docs/notes.md");
    let shell = session("s1").shell(&dir.path().to_string_lossy()).build();
    let mut h = Harness::with(cx, dir, &Fixture::single(shell));
    h.answer_scrollback("s1", b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h.pty("s1", b"wrote docs/notes.md");
    (h, file)
}

/// Writes `rel` under `root`; returns the path a link to it resolves to.
#[expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the step it lost"
)]
fn write_file(root: &Path, rel: &str) -> PathBuf {
    let path = root.join(rel);
    let parent = path.parent().expect("a file has a parent folder");
    std::fs::create_dir_all(parent).expect("create the file's folder");
    std::fs::write(&path, "x\n").expect("write the file");
    let resolved = std::fs::canonicalize(&path).expect("canonicalize the file");
    let text = resolved.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

/// Clicks the link to `docs/notes.md` through the driver with `modifiers`.
fn driver_click_notes(h: &mut Harness<'_>, modifiers: &Value) -> Value {
    let on = h.cell_center("p1", 9, 0);
    let (x, y) = (f32::from(on.x), f32::from(on.y));
    result(h, "click", json!({"x": x, "y": y, "modifiers": modifiers}))
}

#[gpui::test]
fn driver_click_with_ctrl_shift_on_a_terminal_path_opens_the_link_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _file) = notes_link(cx, &dir);

    let reply = driver_click_notes(&mut h, &json!({"control": true, "shift": true}));
    assert_eq!(reply["dispatched"], json!(true), "{reply}");
    assert!(
        h.in_model("link-menu"),
        "Ctrl+Shift+click opens the link menu"
    );
}

#[gpui::test]
fn driver_click_with_modifiers_leaves_no_modifier_held(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _file) = notes_link(cx, &dir);

    // Caps lock on first: the harness starts with it off, which is also
    // what a click that dropped it would leave.
    let capslock_before = h.cx.update(|window, cx| {
        let on = Capslock { on: true };
        let changed = ModifiersChangedEvent {
            modifiers: Modifiers::none(),
            capslock: on,
        };
        window.dispatch_event(PlatformInput::ModifiersChanged(changed), cx);
        window.capslock()
    });
    assert!(capslock_before.on, "caps lock is on before the click");
    driver_click_notes(&mut h, &json!({"control": true, "shift": true}));
    let (held, capslock) =
        h.cx.update(|window, _| (window.modifiers(), window.capslock()));
    assert_eq!(held, Modifiers::none(), "the click lets every modifier go");
    assert_eq!(
        capslock, capslock_before,
        "the click leaves caps lock as it was"
    );
}

#[gpui::test]
fn driver_click_with_an_unknown_modifier_is_bad_params(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    for params in [
        json!({"element": "container-repo:r1", "modifiers": {"ctrl": true}}),
        json!({"element": "container-repo:r1", "modifiers": {"control": "yes"}}),
    ] {
        let failed = failure(&mut h, "click", params.clone());
        assert_eq!(failed.code, ErrorCode::BadParams, "{params}");
    }
}

#[gpui::test]
fn driver_move_with_ctrl_underlines_the_link_under_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _file) = notes_link(cx, &dir);

    let on = h.cell_center("p1", 9, 0);
    let (x, y) = (f32::from(on.x), f32::from(on.y));
    let reply = result(
        &mut h,
        "move",
        json!({"x": x, "y": y, "modifiers": {"control": true}}),
    );
    assert_eq!(reply["dispatched"], json!(true), "{reply}");
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("docs/notes.md"),
        "Ctrl+hover underlines the path"
    );
}

#[gpui::test]
fn driver_key_ctrl_holds_control_without_typing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _file) = notes_link(cx, &dir);

    assert_eq!(
        result(&mut h, "key", json!({"keys": "ctrl"})),
        json!({"held": "ctrl"})
    );
    assert!(
        h.sent_input("s1").is_empty(),
        "holding Ctrl types nothing: {:?}",
        String::from_utf8_lossy(&h.sent_input("s1"))
    );
    // gpui's Windows layer reads a posted move's modifiers from the UI
    // thread's key state, which `key` writes; the test platform has no such
    // state, so the move here carries the modifiers the window holds.
    let on = h.cell_center("p1", 9, 0);
    let held = h.cx.update(|window, _| window.modifiers());
    h.cx.simulate_mouse_move(on, None, held);
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("docs/notes.md"),
        "link mode is on while Ctrl is held"
    );

    assert_eq!(
        result(&mut h, "release", json!({})),
        json!({"released": true})
    );
    assert_eq!(h.hovered_link("p1"), None, "release turns link mode off");
}

#[gpui::test]
fn driver_clipboard_holds_a_driven_copy(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _file) = notes_link(cx, &dir);
    // As `driver::endpoint::start` does in a driven run.
    h.cx.update(|_, cx| clipboard::use_in_process(cx));

    let at = |h: &mut Harness<'_>, col: usize, dx: f32| {
        let centre = h.cell_center("p1", col, 0);
        gpui::point(centre.x + gpui::px(dx), centre.y)
    };
    let (from, to) = (at(&mut h, 0, -2.0), at(&mut h, 4, 2.0));
    h.drag(from, to, [Modifiers::none(); 2]);

    assert_eq!(
        result(&mut h, "clipboard", json!({})),
        json!({"text": "wrote"})
    );
    assert_eq!(
        h.clipboard(),
        None,
        "the test platform's clipboard holds nothing"
    );
}

#[gpui::test]
fn driver_click_with_ctrl_on_a_terminal_path_opens_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file) = notes_link(cx, &dir);

    driver_click_notes(&mut h, &json!({"control": true}));
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
    assert!(!h.in_model("link-menu"), "Ctrl+click opens no menu");
}

#[gpui::test]
fn driver_pointer_unknown_element_is_not_found(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(&mut h, "click", json!({"element": "container-repo:nope"}));

    assert_eq!(failed.code, ErrorCode::NotFound);
    assert_eq!(failed.message, "no element container-repo:nope");
    let hint = failed.hint.unwrap_or_default();
    assert!(
        hint.starts_with(r#"names starting with "container-repo:": "#),
        "{hint}"
    );
    for name in ["container-repo:r1", "container-repo:r2"] {
        assert!(hint.contains(name), "{name} is listed: {hint}");
    }
}

#[gpui::test]
fn driver_pointer_needs_one_target(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    for (method, params) in [
        ("click", json!({})),
        (
            "click",
            json!({"x": 10, "y": 10, "element": "container-repo:r1"}),
        ),
        ("click", json!({"x": 10})),
        // JSON has no NaN: serde_json writes it as null, a missing x.
        ("click", json!({"x": f64::NAN, "y": 10})),
        ("move", json!({"x": 1.0e300, "y": 10})),
        ("move", json!({"x": -1, "y": 10})),
        ("wheel", json!({"notches": 1})),
        ("drag", json!({"from": {}, "to": {"x": 10, "y": 10}})),
        (
            "drag",
            json!({"from": {"x": 10, "y": 10, "element": "container-repo:r1"}, "to": {"x": 20, "y": 10}}),
        ),
    ] {
        let failed = failure(&mut h, method, params.clone());
        assert_eq!(failed.code, ErrorCode::BadParams, "{method} {params}");
    }
}

#[gpui::test]
fn driver_click_bad_button_is_bad_params(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    for params in [
        json!({"element": "container-repo:r1", "button": "middle"}),
        json!({"element": "container-repo:r1", "count": 3}),
        json!({"element": "container-repo:r1", "count": 0}),
    ] {
        let failed = failure(&mut h, "click", params.clone());
        assert_eq!(failed.code, ErrorCode::BadParams, "{params}");
    }
}

#[gpui::test]
fn driver_key_takes_one_keystroke_per_request(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(&mut h, "key", json!({"keys": "ctrl-, escape"}));

    assert_eq!(failed.code, ErrorCode::BadParams);
    assert_eq!(failed.message, "send one keystroke per request");
    assert_eq!(
        failed.hint.as_deref(),
        Some("send ctrl-k, then ctrl-s, as two requests")
    );
    assert!(
        !h.root(|root, _| root.settings_open()),
        "a refused request presses nothing"
    );
}

#[gpui::test]
fn driver_key_ctrl_comma_opens_settings(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    assert_eq!(result(&mut h, "state", json!({}))["overlay"], Value::Null);

    result(&mut h, "key", json!({"keys": "ctrl-,"}));

    assert!(
        h.root(|root, _| root.settings_open()),
        "Ctrl+, opened Settings"
    );
    assert_eq!(
        result(&mut h, "state", json!({}))["overlay"],
        json!("settings")
    );
}

#[gpui::test]
fn driver_find_lists_names_with_a_prefix(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let found = result(&mut h, "find", json!({"prefix": "container-repo:"}));
    let rows = found.as_array().expect("find answers a list");
    let names: Vec<&str> = rows
        .iter()
        .map(|row| row["name"].as_str().expect("a name"))
        .collect();
    assert!(
        names.iter().all(|name| name.starts_with("container-repo:")),
        "every name has the prefix: {names:?}"
    );
    assert!(names.is_sorted(), "the names come sorted: {names:?}");
    for row in ["container-repo:r1", "container-repo:r2"] {
        assert!(names.contains(&row), "{row} is listed: {names:?}");
    }
    let r1 = rows
        .iter()
        .find(|row| row["name"] == json!("container-repo:r1"))
        .expect("r1's row");

    let bounds = h.bounds("container-repo:r1");
    let expected = json!({
        "x": f32::from(bounds.origin.x),
        "y": f32::from(bounds.origin.y),
        "w": f32::from(bounds.size.width),
        "h": f32::from(bounds.size.height),
    });
    assert_eq!(r1["bounds"], expected, "the row's bounds");
    assert_eq!(r1["visible"], expected, "the row shows whole");
}

#[gpui::test]
fn driver_state_lists_tabs_and_sessions(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let state = result(&mut h, "state", json!({}));

    assert_eq!(state["active_tab"], json!("t1"));
    assert_eq!(state["tabs"], json!([{"id": "t1", "title": "t1"}]));
    assert_eq!(state["panes"], json!([{"id": "p1", "session_id": "s1"}]));
    let sessions = state["sessions"].as_array().expect("a session list");
    assert_eq!(sessions.len(), 1, "one session: {sessions:?}");
    assert_eq!(sessions[0]["id"], json!("s1"));
    assert_eq!(sessions[0]["label"], json!("s1"));
    assert!(sessions[0]["status"].is_string(), "{sessions:?}");
    assert_eq!(state["overlay"], Value::Null);
    let window = &state["window"];
    assert!(
        window["width"].as_f64().is_some_and(|width| width > 0.0)
            && window["height"].as_f64().is_some_and(|height| height > 0.0)
            && window["scale"].as_f64().is_some_and(|scale| scale > 0.0),
        "the window's logical size and scale: {window}"
    );
}

#[gpui::test]
fn driver_state_lists_the_shown_toasts_and_their_action_names(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    assert_eq!(result(&mut h, "state", json!({}))["toasts"], json!([]));

    let spec = ToastSpec {
        kind: ToastKind::Info,
        title: "Fetched notes.md".to_owned(),
        detail: None,
        key: Some("k".to_owned()),
        sticky: false,
        actions: vec![
            ToastAction {
                id: "whole-folder",
                label: "Fetch whole folder",
                danger: false,
            },
            ToastAction {
                id: "reveal",
                label: "Reveal",
                danger: false,
            },
        ],
    };
    let id = h.root_update(|root, _, cx| root.push_toast_spec(spec, cx));

    assert_eq!(
        result(&mut h, "state", json!({}))["toasts"],
        json!([{
            "id": id,
            "title": "Fetched notes.md",
            "sticky": false,
            "actions": [
                format!("toast-action-{id}-whole-folder"),
                format!("toast-action-{id}-reveal"),
            ],
        }])
    );
}

#[gpui::test]
fn driver_type_text_reaches_the_focused_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = focused_pane(cx, &dir);

    let typed = result(&mut h, "type_text", json!({"text": "echo hi"}));

    assert_eq!(typed, json!({"typed": 7}));
    let sent = h.sent_input("s1");
    assert!(
        sent.ends_with(b"echo hi"),
        "the pane's session got the text: {:?}",
        String::from_utf8_lossy(&sent)
    );
}

#[gpui::test]
fn driver_type_text_refuses_control_characters_and_types_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = focused_pane(cx, &dir);

    let failed = failure(&mut h, "type_text", json!({"text": "a\nb"}));

    assert_eq!(failed.code, ErrorCode::BadParams);
    assert_eq!(
        failed.hint.as_deref(),
        Some("type_text takes printable text; press Enter, Tab or Escape with key")
    );
    assert!(
        h.sent_input("s1").is_empty(),
        "a refused text types nothing"
    );
}

#[gpui::test]
fn driver_paste_reaches_the_focused_pane_with_its_newlines(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = focused_pane(cx, &dir);

    let pasted = result(&mut h, "paste", json!({"text": "echo one\necho two"}));

    assert_eq!(pasted, json!({"pasted": 17}));
    let sent = h.sent_input("s1");
    assert!(
        sent.ends_with(b"echo one\recho two"),
        "the pane's session got both lines: {:?}",
        String::from_utf8_lossy(&sent)
    );
}

#[gpui::test]
fn driver_paste_puts_the_clipboard_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = focused_pane(cx, &dir);
    h.set_clipboard("kept");

    result(&mut h, "paste", json!({"text": "echo hi"}));

    assert_eq!(h.clipboard(), Some("kept".to_owned()));
}

#[gpui::test]
fn driver_paste_refuses_empty_text_and_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = focused_pane(cx, &dir);

    let failed = failure(&mut h, "paste", json!({"text": ""}));

    assert_eq!(failed.code, ErrorCode::BadParams);
    assert_eq!(failed.message, "text is empty");
    assert!(
        h.sent_input("s1").is_empty(),
        "a refused paste sends nothing"
    );
}

#[gpui::test]
fn driver_pane_text_reads_the_panes_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.pty("s1", b"hello\r\nworld");
    h.cx.run_until_parked_with_frame();

    let read = result(&mut h, "pane_text", json!({"pane": "p1"}));

    let rows = h.grid_text("p1");
    assert_eq!(rows.first().map(String::as_str), Some("hello"), "{rows:?}");
    assert_eq!(read["pane"], json!("p1"));
    assert_eq!(read["lines"], json!(rows));
    assert_eq!(read["text"], json!(rows.join("\n")));
    assert_eq!(
        result(&mut h, "pane_text", json!({})),
        read,
        "the focused pane is read by default"
    );
}

#[gpui::test]
fn driver_pane_text_joins_soft_wrapped_rows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    let line = format!("rt-wrap-{}-end", "x".repeat(300));
    h.pty("s1", line.as_bytes());
    h.cx.run_until_parked_with_frame();

    let read = result(&mut h, "pane_text", json!({"pane": "p1"}));

    let rows = h.grid_text("p1");
    let text = read["text"].as_str().unwrap_or_default();
    assert!(text.contains(&line), "{text:?}");
    assert_eq!(read["lines"], json!(rows));
    assert!(
        rows.iter().filter(|row| !row.is_empty()).count() > 1,
        "the line wraps over more than one row: {rows:?}"
    );
}

#[gpui::test]
fn driver_pane_text_unknown_pane_lists_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(&mut h, "pane_text", json!({"pane": "nope"}));

    assert_eq!(failed.code, ErrorCode::NotFound);
    assert_eq!(failed.hint.as_deref(), Some("panes: p1"));
}

#[gpui::test]
fn driver_action_open_settings_opens_settings(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let done = result(&mut h, "action", json!({"name": "open_settings"}));

    assert_eq!(done, json!({"action": "open_settings"}));
    assert_eq!(
        result(&mut h, "state", json!({}))["overlay"],
        json!("settings")
    );
}

#[gpui::test]
fn driver_action_unknown_name_lists_actions(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(&mut h, "action", json!({"name": "nope"}));

    assert_eq!(failed.code, ErrorCode::BadParams);
    assert_eq!(
        failed.hint.as_deref(),
        Some(
            "actions: open_settings, new_shell, open_spawn, toggle_sidebar, select_tab, \
             focus_pane, show_activity, set_hover, add_repo"
        )
    );
}

#[gpui::test]
fn driver_action_select_tab_switches_the_active_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());
    assert_eq!(
        result(&mut h, "state", json!({}))["active_tab"],
        json!("t1")
    );

    result(
        &mut h,
        "action",
        json!({"name": "select_tab", "args": {"id": "t2"}}),
    );

    assert_eq!(
        result(&mut h, "state", json!({}))["active_tab"],
        json!("t2")
    );
}

#[gpui::test]
fn driver_action_select_tab_unknown_id_is_not_found(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_tabs());

    let failed = failure(
        &mut h,
        "action",
        json!({"name": "select_tab", "args": {"id": "t9"}}),
    );

    assert_eq!(failed.code, ErrorCode::NotFound);
    assert_eq!(failed.hint.as_deref(), Some("tabs: t1, t2"));
    assert_eq!(
        result(&mut h, "state", json!({}))["active_tab"],
        json!("t1")
    );
}

/// The failure of a refused `add_repo` of `path`, once nothing was sent and
/// no last repo folder was saved.
fn refused_add(h: &mut Harness<'_>, dir: &TestDir, path: &str) -> String {
    let failed = failure(
        h,
        "action",
        json!({"name": "add_repo", "args": {"path": path}}),
    );
    assert_eq!(failed.code, ErrorCode::BadParams, "{failed:?}");
    assert!(
        added(&h.sent()).is_empty(),
        "a refused add_repo sends nothing"
    );
    let saved = std::fs::read_to_string(dir.path().join("native-ui.json")).unwrap_or_default();
    let saved: Value = serde_json::from_str(&saved).unwrap_or(Value::Null);
    assert_eq!(
        saved["last_repo_dir"],
        Value::Null,
        "a refused path saves no last repo folder"
    );
    failed.message
}

#[gpui::test]
#[expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]
fn driver_action_add_repo_sends_add_repo_for_the_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.sent();
    let folder = dir.path().join("added-repo");
    std::fs::create_dir_all(&folder).expect("create the folder to add");
    let path = folder.to_string_lossy().into_owned();
    let parent = folder
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned());

    let done = result(
        &mut h,
        "action",
        json!({"name": "add_repo", "args": {"path": path}}),
    );

    assert_eq!(done, json!({"action": "add_repo"}));
    assert_eq!(
        added(&h.sent()),
        vec![(path, Some("added-repo".to_owned()))],
        "the folder is registered as the picker's answer would register it"
    );
    let saved =
        std::fs::read_to_string(dir.path().join("native-ui.json")).expect("the ui file is written");
    let saved: Value = serde_json::from_str(&saved).expect("native-ui.json parses");
    assert_eq!(
        saved["last_repo_dir"],
        json!(parent),
        "the folder's parent becomes the next pick's folder"
    );
}

#[gpui::test]
fn driver_action_add_repo_with_a_relative_path_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.sent();

    let message = refused_add(&mut h, &dir, "repos/new");

    assert_eq!(message, "repos/new: not an absolute path on This PC");
}

#[gpui::test]
fn driver_action_add_repo_with_a_missing_folder_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.sent();
    let missing = dir.path().join("missing").to_string_lossy().into_owned();

    let message = refused_add(&mut h, &dir, &missing);

    assert_eq!(message, format!("{missing}: no such folder"));
}

#[gpui::test]
#[expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]
fn driver_wait_read_sees_the_settings_overlay(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    let predicate = parse_predicate(&json!({"state": "overlay", "equals": "settings"}))
        .expect("a well-formed predicate");
    let root = h.root.clone();
    let before =
        h.cx.update(|window, cx| wait_read(&predicate, &root, window, cx));
    assert_eq!(before, (false, Value::Null), "no overlay yet");

    result(&mut h, "key", json!({"keys": "ctrl-,"}));

    let after =
        h.cx.update(|window, cx| wait_read(&predicate, &root, window, cx));
    assert_eq!(after, (true, json!("settings")));
}

#[gpui::test]
fn driver_wait_for_rejects_a_malformed_predicate(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(
        &mut h,
        "wait_for",
        json!({"until": {"state": "overlay", "equals": "settings", "exists": true}}),
    );

    assert_eq!(failed.code, ErrorCode::BadParams);
    assert!(
        failed.message.contains("give equals or exists, not both"),
        "{}",
        failed.message
    );
}

#[gpui::test]
fn driver_cancel_is_answered_only_over_the_pipe(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    let failed = failure(&mut h, "cancel", json!({"request": 3}));

    assert_eq!(failed.code, ErrorCode::Refused);
    assert_eq!(
        failed.message,
        "cancel is answered only over the driver pipe"
    );
}

/// The endpoint's dispatcher, answering calls against the harness window.
#[cfg(windows)]
mod endpoint {
    use futures::channel::{mpsc, oneshot};
    use gpui::TestAppContext;
    use rustling_tulip_native::driver::endpoint::dispatch;
    use rustling_tulip_native::driver::pipe::Call;
    use rustling_tulip_native::driver::protocol::{ErrorCode, Reply, Request};
    use serde_json::{Value, json};
    use tokio_util::sync::CancellationToken;

    use super::{TestDir, two_repos};
    use crate::support::Harness;

    /// Starts the endpoint's dispatcher on `h`'s window and returns where its
    /// calls go.
    fn dispatcher(h: &mut Harness<'_>) -> mpsc::UnboundedSender<Call> {
        let (calls, received) = mpsc::unbounded::<Call>();
        let root = h.root.downgrade();
        h.cx.update(|window, cx| dispatch(received, window.window_handle(), root, cx));
        calls
    }

    /// Hands `method` with `params` and `cancel` to the dispatcher under id
    /// 7, and returns where its reply comes.
    fn send(
        calls: &mpsc::UnboundedSender<Call>,
        method: &str,
        params: Value,
        cancel: &CancellationToken,
    ) -> oneshot::Receiver<Reply> {
        let (reply, answered) = oneshot::channel();
        let request = Request {
            id: 7,
            method: method.to_owned(),
            params,
        };
        let call = Call {
            request,
            reply,
            cancel: cancel.clone(),
        };
        assert!(
            calls.unbounded_send(call).is_ok(),
            "the dispatcher holds its receiver"
        );
        answered
    }

    fn cancelled() -> Reply {
        Reply::error(7, ErrorCode::Refused, "cancelled".to_owned(), None)
    }

    #[gpui::test]
    fn driver_endpoint_skips_a_call_cancelled_in_the_queue(cx: &mut TestAppContext) {
        let dir = TestDir::new();
        let mut h = Harness::with(cx, &dir, &two_repos());
        let calls = dispatcher(&mut h);
        let cancel = CancellationToken::new();
        cancel.cancel();

        let mut answered = send(&calls, "action", json!({"name": "open_settings"}), &cancel);
        h.cx.run_until_parked_with_frame();

        assert_eq!(answered.try_recv(), Ok(Some(cancelled())));
        assert!(
            !h.root(|root, _| root.settings_open()),
            "a call cancelled in the queue does nothing"
        );
    }

    #[gpui::test]
    fn driver_wait_for_ends_when_cancelled_between_polls(cx: &mut TestAppContext) {
        let dir = TestDir::new();
        let mut h = Harness::with(cx, &dir, &two_repos());
        let calls = dispatcher(&mut h);
        let cancel = CancellationToken::new();

        let mut answered = send(
            &calls,
            "wait_for",
            json!({"until": {"state": "overlay", "equals": "settings"}, "timeout_ms": 60000}),
            &cancel,
        );
        h.cx.run_until_parked_with_frame();
        assert_eq!(answered.try_recv(), Ok(None), "the wait is still polling");

        cancel.cancel();
        h.cx.run_until_parked_with_frame();

        assert_eq!(answered.try_recv(), Ok(Some(cancelled())));
    }
}
