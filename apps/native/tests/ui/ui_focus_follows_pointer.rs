//! Focus follows the pointer specs: with the General setting on, a pointer
//! move onto a pane focuses it and gives it the keyboard, in the main window
//! and in a tab's pop-out, unless a button is held, something is open over
//! the panes, another control holds the keyboard, the window is inactive or
//! the pointer did not move.

use crate::support;

use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px};
use protocol::{ChatScreen, ClientMessage, ComposerState, DaemonMessage, SplitDirection};
use rustling_tulip_native::{OpenOutcome, PopoutKey, ScKey};
use serde_json::json;
use support::{Fixture, Harness, TestDir, pane, repo, seed_ui, session, split, tab};

/// Tab `t1`: panes `p1` and `p2` show `s1` and `s2`, each on its own
/// worktree of `r1`.
fn two_panes() -> Fixture {
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    Fixture {
        sessions: vec![
            session("s1").members(&[("r1", "feat", "C:/wt/a")]).build(),
            session("s2").members(&[("r1", "feat", "C:/wt/b")]).build(),
        ],
        repos: vec![repo("r1", "D:/src/r1")],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    }
}

/// The harness on [`two_panes`] over the saved General settings `general`,
/// its window active and `p1` focused by a click.
fn opened<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    general: &serde_json::Value,
) -> Harness<'a> {
    seed_ui(dir, &json!({ "general": general }));
    let mut h = Harness::with(cx, dir, &two_panes());
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    assert_eq!(focused(&mut h).as_deref(), Some("p1"));
    h
}

/// [`opened`] with the setting on.
fn following<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    opened(cx, dir, &json!({ "focus_follows_pointer": true }))
}

/// The shown tab's focused pane.
fn focused(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.focused_pane())
}

/// Moves the pointer, no button held, to a cell of `pane`.
fn move_onto(h: &mut Harness<'_>, pane: &str) {
    let at = h.cell_center(pane, 4, 4);
    h.hover(at, Modifiers::none());
}

/// Moves the pointer to a point of `p2` it was not at, and checks that
/// focus follows it there.
fn follows_again(h: &mut Harness<'_>, why: &str) {
    let at = h.cell_center("p2", 7, 6);
    h.hover(at, Modifiers::none());
    assert_eq!(focused(h).as_deref(), Some("p2"), "{why}");
}

#[gpui::test]
fn a_move_over_another_pane_focuses_it_and_keys_go_there(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);

    move_onto(&mut h, "p2");
    assert_eq!(focused(&mut h).as_deref(), Some("p2"));
    h.keys("a");
    assert_eq!(h.sent_input("s2"), b"a", "the key reached p2's session");

    let header = h.center("pane-header-p1");
    h.hover(header, Modifiers::none());
    assert_eq!(
        focused(&mut h).as_deref(),
        Some("p1"),
        "a pane's header counts as the pane"
    );
    h.keys("b");
    assert_eq!(h.sent_input("s1"), b"b");
}

#[gpui::test]
fn with_the_setting_off_a_move_changes_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = opened(cx, &dir, &json!({ "copy_on_select": true }));

    move_onto(&mut h, "p2");

    assert_eq!(focused(&mut h).as_deref(), Some("p1"), "off by default");
    h.keys("a");
    assert_eq!(h.sent_input("s1"), b"a");
}

#[gpui::test]
fn a_move_with_a_button_held_keeps_focus(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    let at = h.cell_center("p2", 4, 4);

    h.cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    h.cx.run_until_parked_with_frame();

    assert_eq!(focused(&mut h).as_deref(), Some("p1"));
    follows_again(&mut h, "once the button is up, the next move focuses");
}

#[gpui::test]
fn a_move_under_an_open_menu_keeps_focus(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    h.right_click_on("pane-header-p1");
    assert!(h.in_model("session-menu-appearance"), "the menu is open");

    move_onto(&mut h, "p2");
    assert_eq!(focused(&mut h).as_deref(), Some("p1"));

    h.keys("escape");
    follows_again(&mut h, "once the menu closed");
}

#[gpui::test]
fn a_move_under_an_open_dialog_keeps_focus(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    h.keys("ctrl-,");
    assert!(h.root(|root, _| root.settings_open()), "Settings is open");

    move_onto(&mut h, "p2");
    assert_eq!(focused(&mut h).as_deref(), Some("p1"));

    h.keys("escape");
    follows_again(&mut h, "once Settings closed");
}

#[gpui::test]
fn a_move_keeps_the_keyboard_in_a_focused_sidebar_input(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    let key = ScKey {
        repo_id: "r1".to_owned(),
        worktree: Some("C:/wt/a".to_owned()),
    };
    h.click_on("activity-source-control");
    let status = json!({
        "type": "repo_status",
        "repo_id": "r1",
        "index_changes": [{ "path": "a.rs", "status": "M", "from_path": null }],
        "worktree_changes": [],
        "worktree_path": "C:/wt/a",
    });
    h.send(serde_json::from_value(status).expect("a repo status"));
    h.click_on(&format!("sc-commit-input-{}", key.id()));

    move_onto(&mut h, "p2");
    move_onto(&mut h, "p1");
    h.keys("f i x");

    assert_eq!(focused(&mut h).as_deref(), Some("p1"));
    let typed = h.root(move |root, cx| root.sc_commit_input(&key, cx));
    assert_eq!(typed.as_deref(), Some("fix"), "the box kept the keyboard");
}

#[gpui::test]
fn a_move_in_an_inactive_window_keeps_focus(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    h.cx.deactivate_window();

    move_onto(&mut h, "p2");
    assert_eq!(focused(&mut h).as_deref(), Some("p1"));

    h.cx.update(|window, _| window.activate_window());
    h.cx.run_until_parked_with_frame();
    follows_again(&mut h, "once the window is active");
}

/// Shows `s2`'s chat, still loading, in `p2`; the id its load asked under.
fn show_chat_in_p2(h: &mut Harness<'_>) -> Option<String> {
    h.root_update(|root, window, cx| root.toggle_pane_view("p2", window, cx));
    h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } if session_id == "s2" => request_id,
        _ => None,
    })
}

/// Answers `s2`'s chat load `request_id`: an empty chat whose composer
/// takes text.
fn load_chat_in_p2(h: &mut Harness<'_>, request_id: Option<String>) {
    h.send(DaemonMessage::Chat {
        session_id: "s2".to_owned(),
        entries: Vec::new(),
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id,
        catching_up: false,
    });
}

#[gpui::test]
fn a_move_in_a_focused_chat_pane_gives_a_composer_that_came_later_the_keyboard(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    let request_id = show_chat_in_p2(&mut h);
    let header = h.center("pane-header-p2");
    h.hover(header, Modifiers::none());
    assert_eq!(focused(&mut h).as_deref(), Some("p2"), "while it loads");
    load_chat_in_p2(&mut h, request_id);

    h.hover(point(header.x + px(3.0), header.y), Modifiers::none());
    h.keys("h i");

    let typed = h.root(|root, cx| root.chat_composer_text("s2", cx));
    assert_eq!(typed.as_deref(), Some("hi"), "typing needed no click");
}

#[gpui::test]
fn a_move_in_a_pane_whose_terminal_has_the_keyboard_changes_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);

    move_onto(&mut h, "p1");

    assert_eq!(focused(&mut h).as_deref(), Some("p1"));
    let sent = h.sent();
    assert!(sent.is_empty(), "nothing is claimed or told: {sent:?}");
    h.keys("a");
    assert_eq!(h.sent_input("s1"), b"a", "the terminal kept the keyboard");
}

#[gpui::test]
fn a_move_over_a_chat_pane_gives_its_composer_the_keyboard(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    let request_id = show_chat_in_p2(&mut h);
    load_chat_in_p2(&mut h, request_id);
    assert_eq!(focused(&mut h).as_deref(), Some("p1"));

    let header = h.center("pane-header-p2");
    h.hover(header, Modifiers::none());
    assert_eq!(focused(&mut h).as_deref(), Some("p2"));
    h.keys("h i");

    let typed = h.root(|root, cx| root.chat_composer_text("s2", cx));
    assert_eq!(typed.as_deref(), Some("hi"), "typing needed no click");
    assert!(h.sent_input("s1").is_empty(), "and none of it went to s1");

    move_onto(&mut h, "p1");
    assert_eq!(
        focused(&mut h).as_deref(),
        Some("p1"),
        "a pane's composer gives the keyboard up to the next pane"
    );
}

#[gpui::test]
fn a_repeated_move_at_one_position_leaves_focus_where_it_went(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    let rest = h.cell_center("p2", 4, 4);
    h.hover(rest, Modifiers::none());
    assert_eq!(focused(&mut h).as_deref(), Some("p2"));
    // A click sends no move, so the pointer still counts as at rest in p2.
    let elsewhere = h.cell_center("p1", 0, 0);
    h.click(elsewhere, Modifiers::none());
    assert_eq!(focused(&mut h).as_deref(), Some("p1"));

    h.hover(rest, Modifiers::none());
    assert_eq!(
        focused(&mut h).as_deref(),
        Some("p1"),
        "a pane under a still pointer takes no focus"
    );

    h.hover(point(rest.x + px(1.0), rest.y), Modifiers::none());
    assert_eq!(focused(&mut h).as_deref(), Some("p2"), "a real move does");
}

#[gpui::test]
fn a_tab_pop_outs_own_panes_follow_while_it_is_active(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = following(cx, &dir);
    let key = PopoutKey::Tab {
        tab_id: "t1".to_owned(),
    };
    assert_eq!(
        h.root_update(move |root, window, cx| root.open_popout(key, window, cx)),
        OpenOutcome::Opened
    );
    let mut popout = h.popout_window();
    popout.update(|window, _| window.activate_window());
    popout.run_until_parked_with_frame();
    let root = h.root.clone();
    let mut cell = |pane: &str| -> Point<Pixels> {
        popout
            .update(|_, cx| root.read(cx).pane_cell_center(pane, 4, 4, cx))
            .expect("the pane is laid out in the pop-out")
    };
    let (on_p1, on_p2) = (cell("p1"), cell("p2"));

    popout.simulate_mouse_move(on_p2, None, Modifiers::none());
    popout.run_until_parked_with_frame();
    assert_eq!(focused(&mut h).as_deref(), Some("p2"));
    popout.simulate_keystrokes("a");
    assert_eq!(h.sent_input("s2"), b"a", "the pop-out's keys go to p2");

    popout.deactivate_window();
    popout.simulate_mouse_move(on_p1, None, Modifiers::none());
    popout.run_until_parked_with_frame();
    assert_eq!(
        focused(&mut h).as_deref(),
        Some("p2"),
        "an inactive pop-out keeps its focus"
    );
}
