//! Terminal pane specs: keys, selection and copy, paste, mouse reports,
//! terminal replies, the scrollback retry and the cursor shape.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]
#![expect(clippy::unreadable_literal, reason = "hex colors read as #rrggbb")]

use crate::support;

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;
use std::time::Duration;

use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use gpui::{
    App, InputHandler, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Point, ScrollDelta,
    ScrollEvent, TestAppContext, TouchPhase, Window, point, px, size,
};
use protocol::{
    ChatScreen, ClientMessage, ComposerState, DaemonMessage, ImagePaste, SessionSnapshot,
    SplitDirection,
};
use rustling_tulip_native::fonts::FontSettings;
use rustling_tulip_native::target::Target;
use rustling_tulip_native::ui_theme::UiTheme;
use rustling_tulip_native::{Connection, NetEvent};
use support::{
    Fixture, Harness, REMOTE, TestDir, pane, remote_lists, saved_remote, saved_remote_over,
    seed_ui, session, split, tab, two_tab_fixture,
};

/// `s` alone in pane `p1`, its scrollback answered, the pane focused and
/// everything sent so far drained.
fn attached<'a>(cx: &'a mut TestAppContext, dir: &TestDir, s: SessionSnapshot) -> Harness<'a> {
    let id = s.id.clone();
    let mut h = Harness::with(cx, dir, &Fixture::single(s));
    h.answer_scrollback(&id, b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h
}

/// A point in cell (`col`, `row`), `dx` pixels off its centre, so a drag
/// starts on a cell's left half and ends on its right half.
fn near(h: &mut Harness<'_>, col: usize, row: usize, dx: f32) -> Point<gpui::Pixels> {
    let at = h.cell_center("p1", col, row);
    point(at.x + px(dx), at.y)
}

#[gpui::test]
fn shift_enter_sends_line_continuation(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let cases = [
        (session("sh").shell("D:/x").build(), b"\\\r".as_slice()),
        (session("cl").build(), b"\\\r".as_slice()),
    ];
    for (s, want) in cases {
        let id = s.id.clone();
        let mut h = attached(cx, &dir, s);
        h.keys("shift-enter");
        assert_eq!(h.sent_input(&id), want, "session {id}");
    }
}

#[gpui::test]
fn shift_enter_follows_the_agent_descriptor(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let descriptor = agent_api::test_agent::DESCRIPTOR.clone();
    // The agent is up: its program_name is its descriptor's tag, as the
    // runtime tag reads it (not a shell's label).
    let s = session("lf")
        .agent("test-agent")
        .program_name(&descriptor.tag)
        .build();
    let mut h = Harness::with(cx, &dir, &Fixture::single(s.clone()));
    h.send(DaemonMessage::Agents {
        agents: vec![descriptor],
    });
    h.send(DaemonMessage::SessionUpdated {
        session: s.clone(),
        request_id: None,
    });
    h.answer_scrollback(&s.id, b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h.keys("shift-enter");
    assert_eq!(
        h.sent_input(&s.id),
        b"\n",
        "the agent's descriptor sends a line feed"
    );
}

#[gpui::test]
fn space_with_windows_key_shape_reaches_the_pty(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.key_down(gpui::Keystroke {
        modifiers: Modifiers::none(),
        key: "space".into(),
        key_char: None,
    });
    assert_eq!(h.sent_input("s1"), b" ", "a Windows Space has no key_char");
}

#[gpui::test]
fn typed_text_reaches_the_pty_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.keys("a shift-b space c");
    assert_eq!(h.sent_input("s1"), b"aB c");
}

#[gpui::test]
fn composition_sends_only_committed_text(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.compose("p1", "に");
    h.compose("p1", "にほ");
    assert!(
        h.sent_input("s1").is_empty(),
        "nothing sent while composing"
    );
    assert_eq!(h.marked_text("p1").as_deref(), Some("にほ"));

    h.commit("p1", "日本");
    assert_eq!(h.sent_input("s1"), "日本".as_bytes());
    assert_eq!(h.marked_text("p1"), None, "the commit ends the composition");
}

/// The newest iOS delivers Return as an inserted line break, never as a key:
/// the pane sends it as a carriage return.
#[gpui::test]
fn an_inserted_lone_newline_sends_return(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.commit("p1", "\n");
    assert_eq!(h.sent_input("s1"), b"\r");
}

/// Only a lone line break is Return: text holding one is typed as it came.
#[gpui::test]
fn inserted_text_with_a_newline_inside_is_sent_as_typed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.commit("p1", "a\nb");
    assert_eq!(h.sent_input("s1"), b"a\nb");
}

/// The platform raises the soft keyboard for a handler that reports a
/// document length; the pane keeps no document, so it reports what it holds.
#[gpui::test]
fn the_pane_reports_its_text_length_for_the_platform(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    assert_eq!(text_length(&mut h), Some(1), "the phantom document's unit");
    h.compose("p1", "にほ");
    assert_eq!(text_length(&mut h), Some(2), "the composition's length");
}

/// Presses keystroke `name` on pane `pane`'s terminal, the way the phone's
/// key bar will.
fn press_pane(h: &mut Harness<'_>, pane: &str, name: &'static str) {
    let keystroke = gpui::Keystroke::parse(name).expect("a keystroke");
    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal(pane).expect("the pane has a terminal");
        terminal.update(cx, |terminal, cx| terminal.press(&keystroke, cx));
    });
}

/// An arrow from the key bar follows the program's application-cursor mode.
#[gpui::test]
fn press_sends_an_arrow_in_application_cursor_mode(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    press_pane(&mut h, "p1", "up");
    assert_eq!(h.sent_input("s1"), b"\x1b[A");

    h.pty("s1", b"\x1b[?1h");
    press_pane(&mut h, "p1", "up");
    assert_eq!(h.sent_input("s1"), b"\x1bOA");
}

#[gpui::test]
fn press_sends_ctrl_c_as_0x03(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    press_pane(&mut h, "p1", "ctrl-c");
    assert_eq!(h.sent_input("s1"), b"\x03");
}

#[gpui::test]
fn type_bytes_sends_them(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal("p1").expect("the pane has a terminal");
        terminal.update(cx, |terminal, cx| terminal.type_bytes(b"\x1b[C", cx));
    });
    assert_eq!(h.sent_input("s1"), b"\x1b[C");
}

#[gpui::test]
fn paste_text_brackets_when_the_program_asked(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?2004h");
    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal("p1").expect("the pane has a terminal");
        terminal.update(cx, |terminal, cx| terminal.paste_text("a\nb", "s1", cx));
    });
    assert_eq!(h.sent_input("s1"), b"\x1b[200~a\rb\x1b[201~");
}

/// Drives pane `p1`'s input handler as the platform does, then lets the view
/// settle.
fn input<R>(
    h: &mut Harness<'_>,
    drive: impl FnOnce(&mut dyn InputHandler, &mut Window, &mut App) -> R,
) -> R {
    h.root_update(|root, window, cx| {
        let mut handler = root
            .pane_input_handler("p1")
            .expect("the pane has a terminal");
        drive(&mut handler, window, cx)
    })
}

/// A key-bar press while scrolled back snaps to the live screen and asks for
/// the frame that shows it.
#[gpui::test]
fn type_bytes_while_scrolled_back_snaps_to_the_bottom_and_repaints(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    let mut history = String::new();
    for line in 0..80 {
        write!(history, "line {line}\r\n").expect("a string write");
    }
    h.pty("s1", history.as_bytes());
    let at = h.cell_center("p1", 0, 0);
    h.cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(400.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    h.cx.run_until_parked_with_frame();
    assert!(
        !visible_text(&mut h).contains("line 79"),
        "the pane is scrolled back: {:?}",
        visible_text(&mut h)
    );

    // What the frame the press must produce is made of: the pane telling its
    // window it changed.
    let notified = Rc::new(Cell::new(0));
    let count = notified.clone();
    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal("p1").expect("the pane has a terminal");
        cx.observe(&terminal, move |_, _, _| count.set(count.get() + 1))
            .detach();
    });
    notified.set(0);

    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal("p1").expect("the pane has a terminal");
        terminal.update(cx, |terminal, cx| terminal.type_bytes(b"x", cx));
    });
    assert!(
        notified.get() > 0,
        "typed bytes ask for a repaint of the pane"
    );
    assert!(
        visible_text(&mut h).contains("line 79"),
        "the pane is back on the live screen"
    );
}

/// The text pane `p1` shows.
fn visible_text(h: &mut Harness<'_>) -> String {
    h.root(|root, cx| root.pane_visible_text("p1", cx))
        .expect("the pane shows a session")
}

/// A direct paste claims the size before it sends, as typed input does.
#[gpui::test]
fn paste_text_notes_input_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?2004h");
    h.advance(Duration::from_secs(6));
    h.sent();

    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal("p1").expect("the pane has a terminal");
        terminal.update(cx, |terminal, cx| terminal.paste_text("a\nb", "s1", cx));
    });
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        [true],
        "the first paste after idle claims the size"
    );
    let resize_at = sent
        .iter()
        .position(|m| matches!(m, ClientMessage::Resize { .. }));
    let input_at = sent
        .iter()
        .position(|m| matches!(m, ClientMessage::SendInput { .. }));
    assert!(input_at.is_some(), "the paste is sent: {sent:?}");
    assert!(
        resize_at < input_at,
        "the claim goes ahead of the paste: {sent:?}"
    );
}

#[gpui::test]
fn backspace_from_the_soft_keyboard_sends_del(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    // What the bridge reads before it replaces the unit it deletes.
    let (text, adjusted) = input(&mut h, |handler, window, cx| {
        let mut adjusted = None;
        let text = handler.text_for_range(0..1, &mut adjusted, window, cx);
        (text, adjusted)
    });
    assert_eq!(text.as_deref(), Some(" "), "the phantom document's unit");
    assert_eq!(adjusted, Some(0..1), "and its range");

    input(&mut h, |handler, window, cx| {
        handler.replace_text_in_range(Some(0..1), "", window, cx);
    });
    assert_eq!(h.sent_input("s1"), b"\x7f");
}

#[gpui::test]
fn two_backspaces_send_two_dels(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    for _ in 0..2 {
        input(&mut h, |handler, window, cx| {
            handler.replace_text_in_range(Some(0..1), "", window, cx);
        });
    }
    assert_eq!(
        h.sent_input("s1"),
        b"\x7f\x7f",
        "the phantom stays, so every Backspace deletes again",
    );
}

#[gpui::test]
fn backspace_inside_a_composition_deletes_one_character(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.compose("p1", "にほ");
    input(&mut h, |handler, window, cx| {
        handler.replace_text_in_range(Some(1..2), "", window, cx);
    });
    assert!(
        h.sent_input("s1").is_empty(),
        "an edit of the composition reaches no program"
    );
    assert_eq!(h.marked_text("p1").as_deref(), Some("に"));
}

/// The length pane `p1`'s input handler reports to the platform.
fn text_length(h: &mut Harness<'_>) -> Option<usize> {
    h.root_update(|root, window, cx| {
        let mut handler = root
            .pane_input_handler("p1")
            .expect("the pane has a terminal");
        handler.text_length_utf16(window, cx)
    })
}

/// A key press with no modifiers, as the platform delivers it.
fn press(h: &mut Harness<'_>, key: &str, key_char: Option<&str>) {
    h.key_down(gpui::Keystroke {
        modifiers: Modifiers::none(),
        key: key.into(),
        key_char: key_char.map(Into::into),
    });
}

/// The ´ dead key in `p1`: its key press, then the mark Windows makes of it.
fn dead_acute(h: &mut Harness<'_>) {
    press(h, "´", Some("´"));
    h.compose("p1", "´");
}

#[gpui::test]
fn dead_key_then_letter_sends_composed_char(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    dead_acute(&mut h);
    assert!(
        h.sent_input("s1").is_empty(),
        "the dead key alone sends nothing"
    );
    assert_eq!(h.preedit("p1").as_deref(), Some("´"));

    h.commit("p1", "é");
    assert_eq!(h.sent_input("s1"), "é".as_bytes());
    assert_eq!(h.preedit("p1"), None);
}

#[gpui::test]
fn dead_key_mark_is_not_reported_as_composition(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    dead_acute(&mut h);
    assert_eq!(h.marked_text("p1"), None, "keys must still reach the pane");
    assert_eq!(h.preedit("p1").as_deref(), Some("´"), "still drawn");
}

#[gpui::test]
fn ime_mark_is_still_reported_as_composition(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    press(&mut h, "n", Some("n"));
    h.compose("p1", "に");
    assert_eq!(h.marked_text("p1").as_deref(), Some("に"));
    assert_eq!(h.preedit("p1").as_deref(), Some("に"));
}

#[gpui::test]
fn dead_key_then_enter_sends_accent_then_cr(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    dead_acute(&mut h);
    press(&mut h, "enter", None);
    assert_eq!(h.sent_input("s1"), "´\r".as_bytes());
    assert_eq!(h.preedit("p1"), None);
}

#[gpui::test]
fn dead_key_then_backspace_cancels_the_accent(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    dead_acute(&mut h);
    press(&mut h, "backspace", None);
    assert!(h.sent_input("s1").is_empty(), "nothing is erased");
    assert_eq!(h.preedit("p1"), None);
}

#[gpui::test]
fn dead_key_then_escape_sends_only_escape(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    dead_acute(&mut h);
    press(&mut h, "escape", None);
    assert_eq!(h.sent_input("s1"), b"\x1b");
    assert_eq!(h.preedit("p1"), None);
}

#[gpui::test]
fn dead_key_then_space_sends_only_the_accent(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    for modifiers in [Modifiers::none(), Modifiers::shift()] {
        dead_acute(&mut h);
        h.key_down(gpui::Keystroke {
            modifiers,
            key: "space".into(),
            key_char: None,
        });
        assert_eq!(h.sent_input("s1"), "´".as_bytes(), "{modifiers:?}");
        assert_eq!(h.preedit("p1"), None);
    }
}

/// Sends `bytes` through the pane as a phone key bar or Keys dock key does.
fn grid_key(h: &mut Harness<'_>, bytes: &[u8]) {
    h.root_update(|root, _, cx| {
        let terminal = root.pane_terminal("p1").expect("the pane has a terminal");
        terminal.update(cx, |terminal, cx| terminal.type_bytes(bytes, cx));
    });
}

#[gpui::test]
fn a_grid_key_sends_a_pending_dead_key_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    dead_acute(&mut h);
    grid_key(&mut h, b"\x1b");
    assert_eq!(h.sent_input("s1"), "´\x1b".as_bytes());
    assert_eq!(h.preedit("p1"), None, "no dead key is pending after");
}

#[gpui::test]
fn a_grid_key_with_no_pending_dead_key_sends_only_its_bytes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    grid_key(&mut h, b"\x1b");
    assert_eq!(h.sent_input("s1"), b"\x1b");
}

#[gpui::test]
fn marked_text_dropped_on_blur(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_panes_on_s1(cx, &dir);
    h.answer_scrollback("s1", b"");
    // A test window starts inactive, and gpui reports no focus change in one.
    h.cx.update(|window, _| window.activate_window());
    let p1 = h.cell_center("p1", 0, 0);
    h.click(p1, Modifiers::none());
    h.compose("p1", "´");
    assert_eq!(h.marked_text("p1").as_deref(), Some("´"));

    let p2 = h.cell_center("p2", 0, 0);
    h.click(p2, Modifiers::none());
    assert_eq!(h.marked_text("p1"), None, "blur drops the composition");
    assert_eq!(h.sent_input("s1"), [] as [u8; 0]);
}

#[gpui::test]
fn committed_text_dropped_when_stopped(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.compose("p1", "´");
    h.send(DaemonMessage::SessionUpdated {
        session: session("s1").status("stopped").build(),
        request_id: None,
    });
    assert_eq!(h.marked_text("p1"), None, "a stop drops the composition");

    h.commit("p1", "x");
    assert_eq!(h.sent_input("s1"), [] as [u8; 0]);
}

#[gpui::test]
fn ime_bounds_follow_cursor_cell(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"abc\r\nx");
    let anchor = h.ime_bounds("p1").expect("an IME anchor");
    let on = h.cell_center("p1", 1, 1);
    let (left, right) = (h.cell_center("p1", 0, 1), h.cell_center("p1", 2, 1));
    let above = h.cell_center("p1", 1, 0);
    assert!(anchor.contains(&on), "the cursor cell, got {anchor:?}");
    for off in [left, right, above] {
        assert!(!anchor.contains(&off), "one cell only, got {anchor:?}");
    }
}

#[gpui::test]
fn ime_bounds_follow_hidden_cursor(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"abc\r\nxy\x1b[?25l");
    let anchor = h.ime_bounds("p1").expect("an IME anchor");
    let on = h.cell_center("p1", 2, 1);
    let top_left = h.cell_center("p1", 0, 0);
    assert!(
        anchor.contains(&on),
        "the hidden cursor's cell, got {anchor:?}"
    );
    assert!(
        !anchor.contains(&top_left),
        "not the fallback, got {anchor:?}"
    );
}

#[gpui::test]
fn ctrl_alt_symbol_types_the_symbol(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.key_down(gpui::Keystroke {
        modifiers: Modifiers {
            control: true,
            alt: true,
            ..Modifiers::default()
        },
        key: "q".into(),
        key_char: Some("@".into()),
    });
    assert_eq!(h.sent_input("s1"), b"@");
}

#[gpui::test]
fn drag_selects_copies_on_release_and_ctrl_c_copies_instead_of_interrupting(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"hello world");

    let (from, to) = (near(&mut h, 0, 0, -2.0), near(&mut h, 4, 0, 2.0));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert_eq!(h.clipboard().as_deref(), Some("hello"), "copy on select");

    h.set_clipboard("other");
    h.keys("secondary-c");
    assert!(h.sent_input("s1").is_empty(), "no ^C with a selection");
    assert_eq!(h.clipboard().as_deref(), Some("hello"));
    h.keys("secondary-c");
    let after_clear: &[u8] = if cfg!(target_os = "macos") {
        &[]
    } else {
        &[0x03]
    };
    assert_eq!(h.sent_input("s1"), after_clear, "the selection was cleared");
}

#[gpui::test]
fn copying_a_boxed_selection_drops_the_panel_borders(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    let rule = "─".repeat(20);
    let panel = [
        format!("╭{rule}╮"),
        format!("│{:<20}│", ""),
        format!("│{:<20}│", "  hi"),
        format!("│{:<20}│", "  second row"),
        format!("╰{rule}╯"),
    ];
    h.pty("s1", panel.join("\r\n").as_bytes());

    let (from, to) = (near(&mut h, 0, 0, -2.0), near(&mut h, 21, 4, 2.0));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert_eq!(h.clipboard().as_deref(), Some("hi\nsecond row"));
}

#[gpui::test]
fn ctrl_c_without_selection_interrupts_and_ctrl_shift_c_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.keys("ctrl-c");
    assert_eq!(h.sent_input("s1"), [0x03]);
    h.keys("secondary-shift-c");
    assert_eq!(h.sent_input("s1"), [] as [u8; 0]);
}

#[gpui::test]
fn double_click_selects_a_word(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"hello world");
    let at = h.cell_center("p1", 7, 0);
    h.double_click(at);
    assert_eq!(h.clipboard().as_deref(), Some("world"));
}

#[gpui::test]
fn ctrl_v_pastes_and_brackets_when_the_child_asks(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.set_clipboard("a\r\nb\nc");
    h.keys("secondary-v");
    assert_eq!(h.sent_input("s1"), b"a\rb\rc");

    h.pty("s1", b"\x1b[?2004h");
    h.set_clipboard("x\r\ny\x1b[201~z");
    h.keys("secondary-v");
    assert_eq!(h.sent_input("s1"), b"\x1b[200~x\ryz\x1b[201~");
}

#[gpui::test]
fn a_paste_with_no_text_sends_the_agents_image_paste_key(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut descriptor = agent_api::test_agent::DESCRIPTOR.clone();
    descriptor.image_paste = ImagePaste::AltV;
    let s = session("img")
        .agent("test-agent")
        .program_name(&descriptor.tag)
        .build();
    let mut h = Harness::with(cx, &dir, &Fixture::single(s.clone()));
    h.send(DaemonMessage::Agents {
        agents: vec![descriptor],
    });
    h.send(DaemonMessage::SessionUpdated {
        session: s.clone(),
        request_id: None,
    });
    h.answer_scrollback(&s.id, b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h.set_clipboard("");
    h.keys("secondary-v");
    assert_eq!(
        h.sent_input(&s.id),
        b"\x1bv",
        "an empty clipboard sends the agent's image-paste key"
    );
}

#[gpui::test]
fn a_paste_with_no_text_or_image_sends_nothing_to_a_remote_agent(cx: &mut TestAppContext) {
    {
        let dir = TestDir::new();
        let shell = session("b1").shell("D:/x").build();
        let mut h = support::remote_in_pane(cx, &dir, &serde_json::json!({}), &[], shell);
        h.set_clipboard("");
        h.keys("secondary-v");
        assert_eq!(
            h.host(&support::saved_remote()).sent_input("b1"),
            [0x16],
            "a remote shell still gets ^V"
        );
    }
    let dir = TestDir::new();
    let descriptor = agent_api::test_agent::DESCRIPTOR.clone();
    let s = session("b1")
        .agent("test-agent")
        .program_name(&descriptor.tag)
        .build();
    let mut h = support::remote_in_pane_with_features(
        cx,
        &dir,
        &serde_json::json!({}),
        &[],
        s.clone(),
        &[protocol::FEATURE_UPLOAD_FILE],
    );
    let mut host = h.host(&support::saved_remote());
    host.send(DaemonMessage::Agents {
        agents: vec![descriptor],
    });
    host.send(DaemonMessage::SessionUpdated {
        session: s,
        request_id: None,
    });
    host.sent();
    h.set_clipboard("");
    h.keys("secondary-v");
    let sent = h.host(&support::saved_remote()).sent();
    assert!(
        support::input_to(&sent, "b1").is_empty(),
        "the agent would paste its own host's clipboard"
    );
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMessage::UploadFile { .. })),
        "with no image nothing is uploaded: {sent:?}"
    );
    h.set_clipboard("hi");
    h.keys("secondary-v");
    assert_eq!(
        h.host(&support::saved_remote()).sent_input("b1"),
        b"hi",
        "text still pastes to a remote session"
    );
}

#[gpui::test]
fn sgr_mouse_reports_clicks_and_shift_selects_instead(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"hello world\x1b[?1000h\x1b[?1006h");

    let at = h.cell_center("p1", 2, 3);
    h.click(at, Modifiers::none());
    assert_eq!(h.sent_input("s1"), b"\x1b[<0;3;4M\x1b[<0;3;4m");

    h.click(at, Modifiers::shift());
    assert!(h.sent_input("s1").is_empty(), "Shift selects, no report");

    let (from, to) = (near(&mut h, 0, 0, -2.0), near(&mut h, 4, 0, 2.0));
    h.drag(from, to, [Modifiers::shift(), Modifiers::none()]);
    assert!(
        h.sent_input("s1").is_empty(),
        "releasing Shift keeps selecting"
    );
    assert_eq!(h.clipboard().as_deref(), Some("hello"));
}

#[gpui::test]
fn right_click_pastes_the_clipboard_under_mouse_reporting(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?1000h\x1b[?1006h");
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.right_click(at);
    assert_eq!(
        h.sent_input("s1"),
        b"x",
        "a right-click pastes here, never a report to the program"
    );
}

#[gpui::test]
fn right_click_pastes_the_clipboard_without_mouse_reporting(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.right_click(at);
    assert_eq!(h.sent_input("s1"), b"x");
}

#[gpui::test]
fn right_click_paste_brackets_when_the_child_asks(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?2004h");
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.right_click(at);
    assert_eq!(h.sent_input("s1"), b"\x1b[200~x\x1b[201~");
}

#[gpui::test]
fn right_click_with_an_empty_clipboard_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    assert_eq!(h.clipboard(), None, "the test clipboard starts empty");

    let at = h.cell_center("p1", 2, 3);
    h.right_click(at);
    assert!(
        h.sent_input("s1").is_empty(),
        "no clipboard text: no ^V, no report"
    );

    h.pty("s1", b"\x1b[?1000h\x1b[?1006h");
    h.right_click(at);
    assert!(
        h.sent_input("s1").is_empty(),
        "no clipboard text under mouse reporting: no ^V, no report"
    );
}

#[gpui::test]
fn shift_right_click_reports_the_press_under_mouse_reporting(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?1000h\x1b[?1006h");
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.right_click_with(at, Modifiers::shift());
    assert_eq!(
        h.sent_input("s1"),
        b"\x1b[<2;3;4M\x1b[<2;3;4m",
        "Shift reaches the program's right button, without the Shift bit, and never pastes"
    );
}

#[gpui::test]
fn shift_right_click_without_mouse_reporting_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.right_click_with(at, Modifiers::shift());
    assert!(
        h.sent_input("s1").is_empty(),
        "Shift+right-click neither pastes nor reports"
    );
}

#[gpui::test]
fn right_click_during_a_left_drag_does_not_paste(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?1000h\x1b[?1006h");
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    h.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    h.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    h.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    h.cx.run_until_parked_with_frame();
    let sent = h.sent_input("s1");
    assert!(
        !sent.contains(&b'x'),
        "a right press inside a gesture goes to the tracker, not the paste: {sent:?}"
    );
}

#[gpui::test]
fn utf8_mouse_reports_encode_columns_past_95(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.cx.simulate_resize(size(px(1600.0), px(900.0)));
    h.pty("s1", b"\x1b[?1005h\x1b[?1000h");

    let at = h.cell_center("p1", 99, 0);
    h.click(at, Modifiers::none());

    let want = format!("\x1b[M {c}!\x1b[M#{c}!", c = '\u{84}');
    assert_eq!(h.sent_input("s1"), want.as_bytes());
}

#[gpui::test]
fn mode_1016_clicks_report_pixel_coordinates(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?1000h\x1b[?1016h");

    let first = h.cell_center("p1", 0, 0);
    let diagonal = h.cell_center("p1", 1, 1);
    let width = (diagonal.x - first.x) / px(1.0);
    let height = (diagonal.y - first.y) / px(1.0);
    let at = h.cell_center("p1", 2, 3);
    h.click(at, Modifiers::none());

    let sent = String::from_utf8(h.sent_input("s1")).expect("SGR reports are ASCII");
    let (x, y) = sent
        .strip_prefix("\x1b[<0;")
        .and_then(|rest| rest.split('M').next())
        .and_then(|coords| coords.split_once(';'))
        .expect("a press report in SGR syntax");
    assert_eq!(sent, format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m"));
    let x = f32::from(x.parse::<u16>().expect("a decimal x"));
    let y = f32::from(y.parse::<u16>().expect("a decimal y"));
    // The centre of cell (2, 3) lies 2.5 cells right and 3.5 cells down of
    // the grid's corner; a cell report would say 3;4.
    assert!(
        x > 2.0 * width && x <= 3.0 * width + 1.0,
        "x {x} for cells {width} wide"
    );
    assert!(
        y > 3.0 * height && y <= 4.0 * height + 1.0,
        "y {y} for cells {height} high"
    );
}

#[gpui::test]
fn stopped_session_drops_keys_and_pastes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.keys("a");
    assert_eq!(h.sent_input("s1"), b"a", "a live session takes the key");

    h.send(DaemonMessage::SessionUpdated {
        session: session("s1").status("stopped").build(),
        request_id: None,
    });
    h.keys("a enter");
    h.set_clipboard("x");
    h.keys("secondary-v");
    assert_eq!(h.sent_input("s1"), [] as [u8; 0]);
}

#[gpui::test]
fn cursor_position_query_is_answered_live_but_not_from_history(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"old\x1b[6nnew");
    assert!(h.sent_input("s1").is_empty(), "history is not answered");

    h.pty("s1", b"\x1b[6n");
    let reply = h.sent_input("s1");
    assert!(
        reply.starts_with(b"\x1b[") && reply.ends_with(b"R"),
        "cursor position reply, got {reply:?}"
    );
}

#[gpui::test]
fn a_query_reply_is_sent_as_automatic_input(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.pty("s1", b"\x1b[6n");
    let flags = h.sent_input_flags("s1");
    assert!(!flags.is_empty(), "the query is answered");
    assert!(flags.iter().all(|automatic| *automatic), "{flags:?}");
}

#[gpui::test]
fn mouse_motion_reports_are_sent_as_automatic_input(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?1003h\x1b[?1006h");

    let at = h.cell_center("p1", 2, 3);
    h.hover(at, Modifiers::none());
    let flags = h.sent_input_flags("s1");
    assert_eq!(flags, [true], "a hover report is the terminal's own");
}

#[gpui::test]
fn typed_keys_are_sent_as_owner_input(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.keys("a");
    let flags = h.sent_input_flags("s1");
    assert!(!flags.is_empty(), "the key is sent");
    assert!(flags.iter().all(|automatic| !*automatic), "{flags:?}");
}

/// The input sent to `s1` after its scrollback is answered with `history`.
fn input_after_history(cx: &mut TestAppContext, history: &[u8]) -> Vec<u8> {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", history);
    h.sent_input("s1")
}

#[gpui::test]
fn conpty_startup_query_still_pending_in_history_is_answered(cx: &mut TestAppContext) {
    let reply = input_after_history(cx, b"\x1b[6n");
    assert!(
        reply.starts_with(b"\x1b[") && reply.ends_with(b"R"),
        "the pending query is answered, got {reply:?}"
    );
}

#[gpui::test]
fn trailing_query_after_other_history_is_answered(cx: &mut TestAppContext) {
    let reply = input_after_history(cx, b"hello\r\n\x1b[6n");
    assert!(
        reply.starts_with(b"\x1b[") && reply.ends_with(b"R"),
        "the pending query is answered, got {reply:?}"
    );
}

#[gpui::test]
fn query_followed_by_output_in_history_is_not_answered(cx: &mut TestAppContext) {
    let reply = input_after_history(cx, b"\x1b[6nPS C:\\> ");
    assert!(
        reply.is_empty(),
        "an answered query is not answered again, got {reply:?}"
    );
}

#[gpui::test]
fn trailing_query_followed_by_buffered_live_output_is_not_answered_twice(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.pty_raw("s1", b"PS C:\\> ");
    // Only a reply that restarted no forwarder leaves held-back live output
    // that is not in the history.
    h.answer_scrollback_from_file("s1", b"hello\r\n\x1b[6n");
    let reply = h.sent_input("s1");
    assert!(
        reply.is_empty(),
        "output after the query means another client answered it, got {reply:?}"
    );
}

#[gpui::test]
fn trailing_query_repeated_in_buffered_live_is_answered_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.pty_raw("s1", b"\x1b[6n");
    h.answer_scrollback_from_file("s1", b"hello\r\n\x1b[6n");
    let reply = h.sent_input("s1");
    assert_eq!(
        cursor_replies(&reply),
        1,
        "one query pending, one answer, got {reply:?}"
    );
}

/// How many cursor-position replies (`ESC [ row ; col R`) `input` holds.
fn cursor_replies(input: &[u8]) -> usize {
    input
        .split(|&byte| byte == 0x1b)
        .filter(|reply| reply.starts_with(b"[") && reply.ends_with(b"R"))
        .count()
}

/// `s1` in both panes of one tab, `p1` and `p2`.
fn two_panes_on_s1<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s1")),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    Harness::with(cx, dir, &fixture)
}

/// `s1` in `p1` and `s2` in `p2`, both scrollbacks answered, `p1` focused
/// and everything sent so far drained.
fn two_panes_on_two_sessions<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h
}

/// `two_panes_on_s1` with mouse reporting on and `p1` focused and drained,
/// so a press on `p2` is the first one there with nothing left over.
fn one_focused_pane_reporting<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = two_panes_on_s1(cx, dir);
    h.answer_scrollback("s1", b"");
    h.sent();
    h.pty("s1", b"\x1b[?1000h\x1b[?1006h");
    // The window starts inactive and gets no focus events until it is
    // activated, as the desktop does; the click's frame lets it land.
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent_input("s1");
    h
}

/// Turns the General setting "Clicking an inactive pane also acts in it"
/// off, through Settings as a user does.
fn set_click_through_off(h: &mut Harness<'_>) {
    h.keys("ctrl-,");
    h.scroll_into_view("settings-content", "settings-terminal-click-through");
    h.click_on("settings-terminal-click-through");
    h.click_on("settings-apply");
    h.keys("escape");
}

#[gpui::test]
fn the_first_press_on_an_unfocused_mouse_mode_pane_reaches_the_program_by_default(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);

    let at = h.cell_center("p2", 2, 3);
    h.click(at, Modifiers::none());
    assert_eq!(
        h.sent_input("s1"),
        b"\x1b[<0;3;4M\x1b[<0;3;4m",
        "click-through is on by default, so the first press reaches the program"
    );
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "and it focuses the pane as any press does"
    );
}

#[gpui::test]
fn with_click_through_off_the_first_press_on_an_unfocused_pane_only_focuses_it(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    set_click_through_off(&mut h);

    let at = h.cell_center("p2", 2, 3);
    h.click(at, Modifiers::none());
    assert!(
        h.sent_input("s1").is_empty(),
        "the press that brings focus to a pane reaches no program"
    );
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "the first press still focuses the pane"
    );
}

#[gpui::test]
fn with_click_through_off_a_first_selection_drag_on_an_unfocused_pane_selects_nothing(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = two_panes_on_s1(cx, &dir);
    h.answer_scrollback("s1", b"");
    h.sent();
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent_input("s1");
    set_click_through_off(&mut h);
    h.set_clipboard("keep");

    let (from, to) = (h.cell_center("p2", 2, 3), h.cell_center("p2", 4, 3));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "the press still focuses the pane"
    );
    assert_eq!(
        h.clipboard().as_deref(),
        Some("keep"),
        "and starts no selection, so copy on select writes nothing"
    );
}

#[gpui::test]
fn a_window_activating_first_click_on_a_mouse_mode_pane_only_focuses_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);

    let at = h.cell_center("p2", 2, 3);
    h.cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: true,
    });
    h.cx.simulate_event(MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    h.cx.run_until_parked_with_frame();
    assert!(
        h.sent_input("s1").is_empty(),
        "the click that brings the window forward reaches no program, whatever the setting"
    );
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "and still focuses the pane it clicked"
    );
}

#[gpui::test]
fn the_second_press_on_a_pane_reaches_the_program(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);

    let at = h.cell_center("p2", 2, 3);
    h.click(at, Modifiers::none());
    assert_eq!(
        h.sent_input("s1"),
        b"\x1b[<0;3;4M\x1b[<0;3;4m",
        "the first press, on the pane it brings focus to, is reported too"
    );

    h.click(at, Modifiers::none());
    assert_eq!(
        h.sent_input("s1"),
        b"\x1b[<0;3;4M\x1b[<0;3;4m",
        "the second press, on the now focused pane, is reported"
    );
}

#[gpui::test]
fn with_click_through_off_a_drag_that_brings_focus_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    set_click_through_off(&mut h);

    let (from, to) = (h.cell_center("p2", 0, 0), h.cell_center("p2", 4, 0));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert!(
        h.sent_input("s1").is_empty(),
        "nor does the release, or the drag it was in: no gesture began"
    );
}

#[gpui::test]
fn a_drag_on_an_unfocused_mouse_mode_pane_reaches_the_program_by_default(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    h.pty("s1", b"\x1b[?1002h");

    let (from, to) = (h.cell_center("p2", 0, 0), h.cell_center("p2", 4, 0));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert_eq!(
        h.sent_input("s1"),
        b"\x1b[<0;1;1M\x1b[<32;5;1M\x1b[<0;5;1m",
        "the press, the drag motion and the release all reach the program"
    );
}

#[gpui::test]
fn a_press_that_brings_the_window_forward_only_focuses(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);

    // p1 still holds the keyboard, as the pane last used does while another
    // app is in front; the platform marks the press that activates the window.
    let at = h.cell_center("p1", 2, 3);
    h.cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: true,
    });
    h.cx.simulate_event(MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    h.cx.run_until_parked_with_frame();
    assert!(
        h.sent_input("s1").is_empty(),
        "the press that brings the window forward reaches no program"
    );

    h.click(at, Modifiers::none());
    assert_eq!(
        h.sent_input("s1"),
        b"\x1b[<0;3;4M\x1b[<0;3;4m",
        "a later ordinary click reaches the program"
    );
}

#[gpui::test]
fn an_activating_right_click_neither_pastes_nor_reaches_the_program(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    h.set_clipboard("x");

    let at = h.cell_center("p1", 2, 3);
    h.cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Right,
        click_count: 1,
        first_mouse: true,
    });
    h.cx.simulate_event(MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Right,
        click_count: 1,
    });
    h.cx.run_until_parked_with_frame();
    assert!(
        h.sent_input("s1").is_empty(),
        "the right press that brings the window forward neither pastes nor reaches the program"
    );

    h.right_click(at);
    assert_eq!(
        h.sent_input("s1"),
        b"x",
        "a later ordinary right-click pastes as before"
    );
}

#[gpui::test]
fn with_click_through_off_a_shift_right_press_that_brings_focus_sends_nothing(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    set_click_through_off(&mut h);

    let at = h.cell_center("p2", 2, 3);
    h.right_click_with(at, Modifiers::shift());
    assert!(
        h.sent_input("s1").is_empty(),
        "a Shift+right press that brings focus reports nothing"
    );
}

#[gpui::test]
fn with_click_through_off_a_click_on_an_unfocused_chat_pane_focuses_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_panes_on_two_sessions(cx, &dir);
    h.root_update(|root, window, cx| root.toggle_pane_view("p2", window, cx));
    let request = h.sent().iter().find_map(|msg| match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } if session_id == "s2" => request_id.clone(),
        _ => None,
    });
    h.send(DaemonMessage::Chat {
        session_id: "s2".to_owned(),
        entries: Vec::new(),
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id: request,
        catching_up: false,
    });
    set_click_through_off(&mut h);

    let at = h.bounds("chat-composer").center();
    h.click(at, Modifiers::none());
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "the click focuses the pane showing its chat, which no terminal handles"
    );

    h.click(at, Modifiers::none());
    h.keys("h i");
    assert_eq!(
        h.root(|root, cx| root.chat_composer_text("s2", cx))
            .as_deref(),
        Some("hi"),
        "and once focused, the next click and the keys reach the chat"
    );
}

#[gpui::test]
fn with_click_through_off_a_click_on_an_inactive_pane_disarms_an_armed_stop(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    set_click_through_off(&mut h);
    h.click_on("pane-stop-p1");
    assert!(h.in_model("pane-stop-confirm-p1"), "one click arms Stop");

    let at = h.cell_center("p2", 2, 3);
    h.click(at, Modifiers::none());
    assert!(
        !h.in_model("pane-stop-confirm-p1"),
        "the press into the inactive pane disarms it, as a press anywhere does"
    );
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "and it focuses that pane"
    );
}

#[gpui::test]
fn with_click_through_off_a_click_on_an_inactive_pane_clear_of_the_palette_closes_it(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    set_click_through_off(&mut h);
    h.keys("ctrl-shift-p");
    assert!(
        h.root(|root, _| root.quick_jump_open()),
        "the palette is open"
    );

    // The bottom row of p2, well below the top-centred palette: a press on
    // the palette's own rows would run a jump and close it for that reason.
    let row = h.grid_text("p2").len() - 1;
    let at = h.cell_center("p2", 2, row);
    assert!(
        !h.bounds("quick-jump").contains(&at),
        "the press is outside the palette"
    );

    h.click(at, Modifiers::none());
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "the press focuses the inactive pane"
    );
    assert!(
        !h.root(|root, _| root.quick_jump_open()),
        "and closes the palette, as a press anywhere outside it does"
    );
}

#[gpui::test]
fn a_press_that_closes_the_jump_palette_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = one_focused_pane_reporting(cx, &dir);
    h.keys("ctrl-shift-p");
    assert!(
        h.root(|root, _| root.quick_jump_open()),
        "the palette is open"
    );

    // The bottom row of p1, well below the top-centred palette.
    let row = h.grid_text("p1").len() - 1;
    let at = h.cell_center("p1", 2, row);
    for selector in ["quick-jump-query", "quick-jump-rows"] {
        assert!(
            !h.bounds(selector).contains(&at),
            "the press is outside {selector}"
        );
    }

    h.click(at, Modifiers::none());
    assert!(
        h.sent_input("s1").is_empty(),
        "the press that closes the palette reaches no program"
    );
    assert!(
        !h.root(|root, _| root.quick_jump_open()),
        "the palette closed"
    );

    h.click(at, Modifiers::none());
    let want = format!("\x1b[<0;3;{}M\x1b[<0;3;{}m", row + 1, row + 1);
    assert_eq!(
        h.sent_input("s1"),
        want.as_bytes(),
        "the second press, on the now focused pane, is reported"
    );
}

#[gpui::test]
fn two_panes_on_one_session_answer_a_live_query_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_panes_on_s1(cx, &dir);
    h.answer_scrollback("s1", b"");
    h.sent();

    h.pty("s1", b"\x1b[6n");
    let reply = h.sent_input("s1");
    assert_eq!(
        cursor_replies(&reply),
        1,
        "one pane answers for the session, got {reply:?}"
    );
}

#[gpui::test]
fn two_panes_on_one_session_answer_a_pending_history_query_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_panes_on_s1(cx, &dir);
    h.answer_scrollback("s1", b"hello\r\n\x1b[6n");
    let reply = h.sent_input("s1");
    assert_eq!(
        cursor_replies(&reply),
        1,
        "one pane answers for the session, got {reply:?}"
    );
}

#[gpui::test]
fn scrollback_timeout_retries_and_then_drains_buffered_output(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    let requests = |sent: &[ClientMessage]| {
        sent.iter()
            .filter(
                |m| matches!(m, ClientMessage::LoadScrollback { session_id, .. } if session_id == "s1"),
            )
            .count()
    };

    h.advance(Duration::from_secs(8));
    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("retrying, attempt 1…"),
        "retry line, got {screen:?}"
    );
    assert_eq!(requests(&h.sent()), 0, "the retry waits out its backoff");

    h.advance(Duration::from_secs(2));
    assert_eq!(requests(&h.sent()), 1, "one retry request");

    h.pty_raw("s1", b"live");
    assert!(!h.grid_text("p1").join("\n").contains("live"), "held back");
    // A reply read from disk restarts no forwarder, so the output held back
    // follows the history.
    h.answer_scrollback_from_file("s1", b"hist\r\n");
    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("hist") && screen.contains("live"),
        "got {screen:?}"
    );
}

#[gpui::test]
fn reattach_a_b_a_uses_the_reply_to_the_latest_request(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("a").build(), session("b").build()],
        tabs: vec![tab("t1", &pane("p1", Some("a")))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    for shown in ["b", "a"] {
        h.send(DaemonMessage::TabUpdated {
            tab: tab("t1", &pane("p1", Some(shown))),
        });
    }
    let requests = h.scrollback_requests("a");
    assert_eq!(requests.len(), 2, "two requests for a, got {requests:?}");
    let (first, second) = (&requests[0], &requests[1]);
    assert_ne!(first, second, "every request gets its own id");

    h.pty_raw("a", b"OLD");
    h.answer_scrollback_to("a", Some(first), true, b"STALE\r\n");
    assert!(
        !h.grid_text("p1").join("\n").contains("STALE"),
        "the reply to the first request is dropped"
    );
    h.answer_scrollback_to("a", Some(second), true, b"FRESH\r\n");
    h.pty_raw("a", b"NEW");
    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("FRESH") && screen.contains("NEW"),
        "got {screen:?}"
    );
    assert!(
        !screen.contains("STALE") && !screen.contains("OLD"),
        "got {screen:?}"
    );
}

#[gpui::test]
fn cursor_is_a_bar_for_claude_and_a_block_for_a_shell(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    for (s, want) in [
        (session("cl").build(), CursorShape::Beam),
        (session("sh").shell("D:/x").build(), CursorShape::Block),
    ] {
        let id = s.id.clone();
        let mut h = attached(cx, &dir, s);
        let shape = h.root(|root, cx| root.pane_cursor_shape("p1", cx));
        assert_eq!(shape, Some(want), "session {id}");
    }
}

#[gpui::test]
fn osc52_write_reaches_the_clipboard_and_shows_the_chip(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b]52;c;aGk=\x07");
    assert_eq!(h.clipboard().as_deref(), Some("hi"));
    assert_eq!(h.root(|root, _| root.copied_chip()), Some(2));
}

#[gpui::test]
fn osc52_read_is_answered_empty(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b]52;c;?\x07");
    assert_eq!(h.sent_input("s1"), b"\x1b]52;c;\x07".to_vec());
}

#[gpui::test]
fn osc52_in_loaded_history_is_ignored(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"\x1b]52;c;aGk=\x07");
    assert_ne!(
        h.clipboard().as_deref(),
        Some("hi"),
        "a store in the history copies nothing"
    );
    assert_eq!(h.root(|root, _| root.copied_chip()), None);
}

#[gpui::test]
fn osc52_in_a_session_shown_twice_copies_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_panes_on_s1(cx, &dir);
    h.answer_scrollback("s1", b"");
    h.sent();
    h.pty("s1", b"\x1b]52;c;aGk=\x07");
    assert_eq!(h.clipboard().as_deref(), Some("hi"));
    assert_eq!(h.root(|root, _| root.copied_chip()), Some(2));
    assert_eq!(
        h.root(|root, _| root.copied_chip_generation()),
        1,
        "one pane copies for the session"
    );
}

#[gpui::test]
fn selection_copy_shows_the_chip(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"hello world");

    let (from, to) = (near(&mut h, 0, 0, -2.0), near(&mut h, 4, 0, 2.0));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert_eq!(h.clipboard().as_deref(), Some("hello"), "copy on select");
    assert_eq!(h.root(|root, _| root.copied_chip()), Some(5));

    h.set_clipboard("other");
    h.keys("secondary-shift-c");
    assert_eq!(h.clipboard().as_deref(), Some("hello"));
    assert_eq!(h.root(|root, _| root.copied_chip()), Some(5));
    assert_eq!(
        h.root(|root, _| root.copied_chip_generation()),
        2,
        "the second copy restarts the chip"
    );
}

#[gpui::test]
fn chip_fades_after_1200ms(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"hello world");
    let (from, to) = (near(&mut h, 0, 0, -2.0), near(&mut h, 4, 0, 2.0));
    h.drag(from, to, [Modifiers::none(); 2]);
    assert_eq!(h.root(|root, _| root.copied_chip()), Some(5));

    h.advance(Duration::from_millis(1199));
    assert_eq!(h.root(|root, _| root.copied_chip()), Some(5), "still shown");
    h.advance(Duration::from_millis(1));
    assert_eq!(h.root(|root, _| root.copied_chip()), None, "it went");
}

#[gpui::test]
fn a_sync_update_holds_output_back_until_its_timeout(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[?2026hheld");
    assert_eq!(h.grid_text("p1")[0], "", "held back");

    // The pane wakes at the deadline it set when the update began: 150 ms on
    // the injected clock, which the harness moves together with its timers.
    h.advance(Duration::from_millis(150));
    assert_eq!(h.grid_text("p1")[0], "held", "the timeout releases it");

    h.pty("s1", b"\x1b[?2026hhello\x1b[?2026l");
    assert_eq!(h.grid_text("p1")[0], "heldhello", "an end releases it too");
}

/// The column counts of the `Resize`s in `sent` for session `id`, in order.
fn resize_cols(sent: &[ClientMessage], id: &str) -> Vec<u16> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMessage::Resize {
                session_id, cols, ..
            } if session_id == id => Some(*cols),
            _ => None,
        })
        .collect()
}

/// The `claim` flags of the `Resize`s in `sent` for session `id`, in order.
fn resize_claims(sent: &[ClientMessage], id: &str) -> Vec<bool> {
    sent.iter()
        .filter_map(|m| match m {
            ClientMessage::Resize {
                session_id, claim, ..
            } if session_id == id => Some(*claim),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn typing_claims_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.advance(Duration::from_secs(6));
    h.sent();

    h.keys("a");
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        [true],
        "the first key after idle claims the size"
    );
    let resize_at = sent
        .iter()
        .position(|m| matches!(m, ClientMessage::Resize { .. }));
    let input_at = sent
        .iter()
        .position(|m| matches!(m, ClientMessage::SendInput { .. }));
    assert!(
        resize_at < input_at,
        "the claim goes ahead of the key: {sent:?}"
    );

    h.keys("b");
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        Vec::<bool>::new(),
        "a key within the window sends no size again"
    );
}

#[gpui::test]
fn the_first_measure_on_attach_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| !claim),
        "an idle pane sizes its session unclaimed: {claims:?}"
    );
}

#[gpui::test]
fn a_window_resize_claims_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.sent();

    h.cx.simulate_resize(size(px(1600.0), px(900.0)));
    h.cx.run_until_parked_with_frame();
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| *claim),
        "the resized pane claims its new size without input: {claims:?}"
    );
}

#[gpui::test]
fn collapsing_the_sidebar_claims_the_panes_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    // Past the window in which a key or a pointer move would claim the size.
    h.advance(Duration::from_secs(6));
    h.sent();

    h.keys("ctrl-b");
    h.cx.run_until_parked_with_frame();
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| *claim),
        "collapsing the sidebar claims the panes' new size: {claims:?}"
    );
}

#[gpui::test]
fn reopening_the_sidebar_claims_the_panes_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.keys("ctrl-b");
    h.cx.run_until_parked_with_frame();
    // Past the window in which a key or a pointer move would claim the size.
    h.advance(Duration::from_secs(6));
    h.sent();

    h.keys("ctrl-b");
    h.cx.run_until_parked_with_frame();
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| *claim),
        "reopening the sidebar claims the panes' new size: {claims:?}"
    );
}

#[gpui::test]
fn a_rail_click_that_folds_the_sidebar_claims_the_panes_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.advance(Duration::from_secs(6));
    let before = resize_cols(&h.sent(), "s1");

    // The sessions panel is the active one at start, so a click folds it.
    h.click_on("activity-sessions");
    h.cx.run_until_parked_with_frame();
    let sent = h.sent();
    let cols = resize_cols(&sent, "s1");
    let claims = resize_claims(&sent, "s1");
    let changed = cols.last().is_some_and(|cols| match before.last() {
        Some(width) => cols != width,
        None => true,
    });
    assert!(
        changed && !claims.is_empty() && claims.iter().all(|claim| *claim),
        "folding the sidebar from the rail claims the panes' new size: {sent:?}"
    );
}

#[gpui::test]
fn a_rail_click_that_reopens_the_sidebar_claims_the_panes_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.advance(Duration::from_secs(6));
    h.sent();

    h.click_on("activity-sessions");
    h.cx.run_until_parked_with_frame();
    h.advance(Duration::from_secs(6));
    let before = resize_cols(&h.sent(), "s1");

    h.click_on("activity-sessions");
    h.cx.run_until_parked_with_frame();
    let sent = h.sent();
    let cols = resize_cols(&sent, "s1");
    let claims = resize_claims(&sent, "s1");
    let changed = cols.last().is_some_and(|cols| match before.last() {
        Some(width) => cols != width,
        None => true,
    });
    assert!(
        changed && !claims.is_empty() && claims.iter().all(|claim| *claim),
        "reopening the sidebar from the rail claims the panes' new size: {sent:?}"
    );
}

#[gpui::test]
fn a_rail_click_that_only_switches_panels_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.advance(Duration::from_secs(6));
    h.sent();

    // Another panel keeps the sidebar's width, so no pane resizes.
    h.click_on("activity-needs-you");
    h.cx.run_until_parked_with_frame();
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        claims.iter().all(|claim| !claim),
        "switching panels from the rail claims nothing: {claims:?}"
    );
}

#[gpui::test]
fn showing_a_hidden_tab_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("tab-t2");
    let before = *resize_cols(&h.sent(), "s2")
        .last()
        .expect("the first show sizes s2");
    h.click_on("tab-t1");
    h.cx.simulate_resize(size(px(1600.0), px(900.0)));
    h.cx.run_until_parked_with_frame();
    h.sent();

    h.click_on("tab-t2");
    let sent = h.sent();
    assert_ne!(
        resize_cols(&sent, "s2").last(),
        Some(&before),
        "the window grew while t2 was hidden: {sent:?}"
    );
    let claims = resize_claims(&sent, "s2");
    assert!(
        claims.iter().all(|claim| !claim),
        "the first measure after the tab is shown does not claim: {claims:?}"
    );
}

/// Brings the main window to the front, its frames settled.
fn activate(h: &mut Harness<'_>) {
    h.cx.update(|window, _| window.activate_window());
    h.cx.run_until_parked_with_frame();
}

/// `s1` and `s2` split in tab `t1` (panes `p1`, `p2`), and `s3` alone in
/// tab `t2` (pane `p3`).
fn split_beside_a_tab() -> Fixture {
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    Fixture {
        sessions: vec![
            session("s1").build(),
            session("s2").build(),
            session("s3").build(),
        ],
        tabs: vec![tab("t1", &grid), tab("t2", &pane("p3", Some("s3")))],
        ..Fixture::default()
    }
}

#[gpui::test]
fn a_pane_focus_change_inside_a_focused_window_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &split_beside_a_tab());
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.sent();
    activate(&mut h);
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        [true],
        "the focus gain claims s1"
    );
    assert_eq!(
        resize_claims(&sent, "s2"),
        [true],
        "the focus gain claims s2"
    );

    h.click_on("leaf-s2");
    assert_eq!(h.root(|root, _| root.focused_pane()), Some("p2".to_owned()));
    h.click_on("tab-t2");
    h.answer_scrollback("s3", b"");
    h.click_on("tab-t1");
    let sent = h.sent();
    // Showing t1 again sizes its sessions, unclaimed, as any tab shown.
    assert_eq!(
        resize_claims(&sent, "s1"),
        [false],
        "moving the focus and switching tabs claims nothing for s1"
    );
    assert_eq!(
        resize_claims(&sent, "s2"),
        [false],
        "moving the focus and switching tabs claims nothing for s2"
    );
    assert_eq!(
        resize_claims(&sent, "s3"),
        [false, false],
        "the shown tab's measures do not claim"
    );
}

#[gpui::test]
fn gaining_focus_claims_the_size_of_a_shown_session(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    let before = resize_cols(&h.sent(), "s1");

    activate(&mut h);
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        [true],
        "the focus gain claims the unchanged size: {sent:?}"
    );
    assert_eq!(
        resize_cols(&sent, "s1").last(),
        before.last(),
        "the claim sends the size the pane has"
    );
}

#[gpui::test]
fn gaining_focus_claims_once_per_session_shown_twice(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s1")),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.sent();

    activate(&mut h);
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        [true],
        "only the driving pane claims"
    );
}

#[gpui::test]
fn focus_gained_again_after_a_loss_claims_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.sent();
    activate(&mut h);
    assert_eq!(resize_claims(&h.sent(), "s1"), [true]);

    h.cx.deactivate_window();
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        Vec::<bool>::new(),
        "losing the focus sends no size"
    );
    activate(&mut h);
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        [true],
        "the focus gained again claims again"
    );
}

#[gpui::test]
fn an_unfocused_window_never_claims(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &split_beside_a_tab());
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.click_on("tab-t2");
    h.answer_scrollback("s3", b"");
    h.click_on("tab-t1");
    h.cx.run_until_parked_with_frame();
    let sent = h.sent();
    for id in ["s1", "s2", "s3"] {
        assert_sized_unclaimed(&sent, id, "a window never focused claims nothing");
    }
}

#[gpui::test]
fn gaining_focus_skips_a_chat_view_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &split_beside_a_tab());
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.click_on("pane-view-chat-p1");
    assert!(h.root(|root, _| root.pane_shows_chat("p1")));
    h.sent();

    activate(&mut h);
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        Vec::<bool>::new(),
        "a pane showing its chat claims nothing"
    );
    assert_eq!(
        resize_claims(&sent, "s2"),
        [true],
        "its terminal neighbour claims"
    );
}

#[gpui::test]
fn gaining_focus_claims_only_the_active_tabs_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &split_beside_a_tab());
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.click_on("tab-t2");
    h.answer_scrollback("s3", b"");
    h.click_on("tab-t1");
    h.sent();

    activate(&mut h);
    let sent = h.sent();
    assert_eq!(resize_claims(&sent, "s1"), [true]);
    assert_eq!(resize_claims(&sent, "s2"), [true]);
    assert_eq!(
        resize_claims(&sent, "s3"),
        Vec::<bool>::new(),
        "a hidden tab's pane claims nothing"
    );
}

#[gpui::test]
fn a_focus_gain_before_the_first_tab_list_claims_its_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::open(cx, &dir);
    activate(&mut h);
    h.sent();

    h.load(&split_beside_a_tab());
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    let sent = h.sent();
    for id in ["s1", "s2"] {
        assert_eq!(
            resize_claims(&sent, id).first(),
            Some(&true),
            "the first list's pane claims {id} at its first measure: {sent:?}"
        );
    }

    h.click_on("tab-t2");
    h.answer_scrollback("s3", b"");
    assert_sized_unclaimed(
        &h.sent(),
        "s3",
        "a hidden tab of the first list claims nothing",
    );
}

#[gpui::test]
fn gaining_focus_sends_a_remote_panes_claim_to_its_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &two_tab_fixture(), &["b1", "b2"]);
    h.answer_scrollback("a1", b"");
    h.host(&saved_remote()).answer_scrollback("b1", b"");
    h.sent();
    h.host(&saved_remote()).sent();

    activate(&mut h);
    assert_eq!(
        resize_claims(&h.host(&saved_remote()).sent(), "b1"),
        [true],
        "the remote pane's claim goes to its host"
    );
    assert_eq!(
        resize_claims(&h.sent(), "a1"),
        [true],
        "This PC's pane claims on This PC"
    );
}

/// [`REMOTE`] saved, the window opened and the host connected, with no tab
/// list from This PC and no session list from [`REMOTE`] yet; nothing sent
/// is left unread on either host.
fn remote_saved_before_any_list<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    seed_ui(
        dir,
        &serde_json::json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::open(cx, dir);
    h.host(&saved_remote()).connect();
    h.sent();
    h
}

#[gpui::test]
fn a_remote_panes_focus_claim_survives_its_hosts_first_session_list(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_saved_before_any_list(cx, &dir);
    activate(&mut h);
    h.sent();

    h.load(&two_tab_fixture());
    remote_lists(&mut h, &["b1", "b2"]);
    h.host(&saved_remote()).answer_scrollback("b1", b"");
    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        resize_claims(&sent, "b1").first(),
        Some(&true),
        "the remote pane's first size claims b1 on its host: {sent:?}"
    );
}

#[gpui::test]
fn a_focus_gain_before_the_tab_list_claims_only_driving_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::open(cx, &dir);
    activate(&mut h);
    h.sent();

    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s1")),
    );
    h.load(&Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    });
    h.answer_scrollback("s1", b"");
    let sent = h.sent();
    // The driving pane sends s1's size twice at the same size; only its
    // first send claims.
    assert_eq!(
        resize_claims(&sent, "s1"),
        [true, false],
        "only the driving pane sizes s1, claimed once: {sent:?}"
    );

    h.click_on("pane-view-chat-p1");
    assert!(h.root(|root, _| root.pane_shows_chat("p1")));
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        [false],
        "the pane that takes over sizes s1 unclaimed: {sent:?}"
    );
}

#[gpui::test]
fn losing_focus_drops_a_pending_focus_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_saved_before_any_list(cx, &dir);
    activate(&mut h);
    h.load(&two_tab_fixture());
    h.sent();

    h.cx.deactivate_window();
    h.cx.run_until_parked_with_frame();
    remote_lists(&mut h, &["b1", "b2"]);
    h.host(&saved_remote()).answer_scrollback("b1", b"");
    assert_sized_unclaimed(
        &h.host(&saved_remote()).sent(),
        "b1",
        "a focus claim the window lost before the pane attached claims nothing",
    );
}

#[gpui::test]
fn dragging_a_split_divider_claims_the_resized_panes_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", None),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.sent();

    let from = h.center("divider-t1-[]");
    h.drag(
        from,
        point(from.x + px(100.0), from.y),
        [Modifiers::none(); 2],
    );
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| *claim),
        "the widened pane claims its new size: {claims:?}"
    );
}

#[gpui::test]
fn resizing_the_sidebar_claims_the_panes_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.sent();

    let from = h.center("sidebar-divider");
    h.drag(
        from,
        point(from.x - px(40.0), from.y),
        [Modifiers::none(); 2],
    );
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| *claim),
        "the pane the narrower sidebar widened claims its size: {claims:?}"
    );
}

/// No claimed `Resize` for `id` in `sent`, and at least one sent.
fn assert_sized_unclaimed(sent: &[ClientMessage], id: &str, why: &str) {
    let claims = resize_claims(sent, id);
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| !claim),
        "{why}: {claims:?}"
    );
}

#[gpui::test]
fn a_reconnect_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").shell("C:/work").build());
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.sent();

    // A new connection resets the pane, which paints without its session
    // and so without the shell's gutter, before the lists attach it again.
    h.send_welcome(1);
    h.sent();
    h.load(&fixture);
    h.answer_scrollback("s1", b"");
    assert_sized_unclaimed(&h.sent(), "s1", "a reconnect re-sizes the shell unclaimed");
}

/// Whether pane `pane`'s terminal draws the gutter for command dots.
fn pane_shows_gutter(h: &mut Harness<'_>, pane: &str) -> bool {
    h.root(|root, cx| {
        root.pane_terminal(pane)
            .map(|view| view.read(cx).shows_gutter())
    })
    .expect("the pane has a terminal")
}

/// How far right of pane `pane`'s grid its first cell's centre sits.
fn first_cell_x(h: &mut Harness<'_>, pane: &str) -> gpui::Pixels {
    h.cell_center(pane, 0, 0).x - h.bounds(&format!("pane-grid-{pane}")).origin.x
}

#[gpui::test]
fn a_reconnect_keeps_a_stale_shell_panes_gutter_until_the_reply(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").shell("C:/work").build());
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"OLD\r\n");
    assert!(
        pane_shows_gutter(&mut h, "p1"),
        "the shell draws its gutter"
    );
    let attached = first_cell_x(&mut h, "p1");

    // The frame between the new connection's Welcome and its session list.
    h.send_welcome(1);
    assert!(
        pane_is_stale(&mut h, "p1"),
        "the dropped connection's grid is kept"
    );
    assert!(
        pane_shows_gutter(&mut h, "p1"),
        "the stale shell keeps its gutter"
    );
    let stale = first_cell_x(&mut h, "p1");
    assert!(
        (stale - attached).abs() < px(0.01),
        "the stale grid keeps the gutter's 14px: {stale:?} vs {attached:?}"
    );

    h.load(&fixture);
    h.answer_scrollback("s1", b"NEW\r\n");
    assert!(!pane_is_stale(&mut h, "p1"), "the reply replaces the grid");
    assert!(
        pane_shows_gutter(&mut h, "p1"),
        "the reattached shell draws its gutter"
    );
    let replaced = first_cell_x(&mut h, "p1");
    assert!(
        (replaced - attached).abs() < px(0.01),
        "the reply keeps the gutter's 14px: {replaced:?} vs {attached:?}"
    );
}

#[gpui::test]
fn a_reconnect_draws_no_gutter_on_a_stale_agent_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"OLD\r\n");
    assert!(
        !pane_shows_gutter(&mut h, "p1"),
        "an agent pane draws no gutter"
    );

    h.send_welcome(1);
    assert!(
        pane_is_stale(&mut h, "p1"),
        "the dropped connection's grid is kept"
    );
    assert!(
        !pane_shows_gutter(&mut h, "p1"),
        "the stale agent pane draws no gutter"
    );
    h.load(&fixture);
    h.answer_scrollback("s1", b"NEW\r\n");
    assert!(
        !pane_shows_gutter(&mut h, "p1"),
        "the reattached agent pane draws no gutter"
    );
}

#[gpui::test]
fn a_typists_claim_due_at_a_reconnect_survives_a_slow_scrollback_reply(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    // The click that focuses the pane is its input, at t0.
    let mut h = attached(cx, &dir, session("s1").build());
    h.advance(Duration::from_secs(3));
    h.send_welcome(1);
    h.load(&fixture);
    let reattached = h.sent();
    assert_eq!(
        resize_claims(&reattached, "s1"),
        Vec::<bool>::new(),
        "a stale pane sends no size before the load's end: {reattached:?}"
    );

    // The reply lands past the claim window the input opened.
    h.advance(Duration::from_secs(3));
    h.answer_scrollback("s1", b"");
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        [true],
        "the claim due at the reconnect goes out with the load's end"
    );
}

#[gpui::test]
fn an_idle_panes_reconnect_sends_its_size_unclaimed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let mut h = attached(cx, &dir, session("s1").build());
    h.advance(Duration::from_secs(6));
    h.send_welcome(1);
    h.load(&fixture);
    h.sent();

    h.answer_scrollback("s1", b"");
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        [false],
        "no input within the claim window: the load's end sizes unclaimed"
    );
}

#[gpui::test]
fn typing_into_a_stale_pane_claims_the_size_at_the_loads_end(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let mut h = attached(cx, &dir, session("s1").build());
    h.advance(Duration::from_secs(6));
    h.send_welcome(1);
    h.load(&fixture);
    h.sent();

    // The first key after an idle spell, typed while the reply is slow,
    // which lands past the claim window the key opened.
    h.keys("a");
    h.advance(Duration::from_secs(6));
    h.answer_scrollback("s1", b"");
    assert_eq!(
        resize_claims(&h.sent(), "s1"),
        [true],
        "the claim the held key carried goes out with the load's end"
    );
}

#[gpui::test]
fn a_non_driving_panes_pointer_input_leaves_no_claim_after_a_reconnect(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s1")),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    // The pointer moves over p2, which does not drive s1's size.
    let at = h.cell_center("p2", 0, 0);
    h.hover(at, Modifiers::none());
    h.hover(point(at.x + px(8.0), at.y), Modifiers::none());
    h.advance(Duration::from_secs(3));
    h.send_welcome(1);
    h.load(&fixture);
    h.answer_scrollback("s1", b"");
    h.sent();

    // Past the claim window, p2 takes over driving the size.
    h.advance(Duration::from_secs(3));
    h.click_on("pane-view-chat-p1");
    let sent = h.sent();
    assert_eq!(
        resize_claims(&sent, "s1"),
        [false],
        "the pane that takes over sizes s1 unclaimed: {sent:?}"
    );
}

#[gpui::test]
fn a_remote_redial_keeps_the_terminal_drawn_without_a_note(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &two_tab_fixture(), &["b1", "b2"]);
    h.answer_scrollback("a1", b"");
    h.host(&saved_remote())
        .answer_scrollback("b1", b"OLD-B1\r\n");
    assert!(h.grid_text("p2").join("\n").contains("OLD-B1"));

    // The remote host's connection drops and comes back, listing again.
    let target: Target = saved_remote();
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(&target).event(NetEvent::State(conn));
    h.host(&target).connect();
    remote_lists(&mut h, &["b1", "b2"]);

    let screen = h.grid_text("p2").join("\n");
    assert!(
        screen.contains("OLD-B1"),
        "the old grid is kept: {screen:?}"
    );
    assert_eq!(h.root(|root, _| root.pane_note("p2")), None, "no note");
    // Panics unless the pane's terminal is drawn.
    h.bounds("pane-grid-p2");

    h.host(&saved_remote())
        .answer_scrollback("b1", b"NEW-B1\r\n");
    let screen = h.grid_text("p2").join("\n");
    assert!(
        screen.contains("NEW-B1") && !screen.contains("OLD-B1"),
        "the replay replaces it: {screen:?}"
    );
}

#[gpui::test]
fn a_this_pc_reconnect_keeps_the_tab_panes_grid_until_the_scrollback_reply(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"OLD-S1\r\n");
    assert!(h.grid_text("p1").join("\n").contains("OLD-S1"));

    h.send_welcome(1);
    h.load(&fixture);

    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("OLD-S1"),
        "the old grid is kept: {screen:?}"
    );
    assert_eq!(h.root(|root, _| root.pane_note("p1")), None, "no note");
    // Panics unless the pane's terminal is drawn.
    h.bounds("pane-grid-p1");

    h.answer_scrollback("s1", b"NEW-S1\r\n");
    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("NEW-S1") && !screen.contains("OLD-S1"),
        "the replay replaces it: {screen:?}"
    );
}

/// Whether pane `pane`'s terminal still holds a dropped connection's grid.
fn pane_is_stale(h: &mut Harness<'_>, pane: &str) -> bool {
    h.root(|root, cx| {
        root.pane_terminal(pane)
            .map(|view| view.read(cx).is_stale())
    })
    .expect("the pane has a terminal")
}

#[gpui::test]
fn a_this_pc_reconnect_attaches_a_pane_never_attached_afresh(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let listed = Fixture::single(session("s1").build());
    let unlisted = Fixture {
        tabs: vec![tab("t1", &pane("p1", Some("s1")))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &unlisted);
    assert!(!pane_is_stale(&mut h, "p1"), "nothing attached yet");

    h.send_welcome(1);
    h.load(&listed);

    assert!(!pane_is_stale(&mut h, "p1"), "a fresh attach");
    assert_eq!(h.scrollback_requests("s1").len(), 1, "attached");
}

#[gpui::test]
fn a_this_pc_reconnect_onto_another_session_drops_the_old_grid(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let before = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![tab("t1", &pane("p1", Some("s1")))],
        ..Fixture::default()
    };
    let after = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![tab("t1", &pane("p1", Some("s2")))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &before);
    h.answer_scrollback("s1", b"OLD-S1\r\n");

    h.send_welcome(1);
    h.load(&after);

    let screen = h.grid_text("p1").join("\n");
    assert!(!screen.contains("OLD-S1"), "released: {screen:?}");
    assert!(!pane_is_stale(&mut h, "p1"));
}

#[gpui::test]
fn rebinding_a_pane_to_another_session_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![
            session("s1").build(),
            session("s2").shell("C:/work").build(),
        ],
        tabs: vec![tab("t1", &pane("p1", Some("s1")))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.sent();

    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s2"))),
    });
    h.answer_scrollback("s2", b"");
    assert_sized_unclaimed(
        &h.sent(),
        "s2",
        "the shell placed in the pane is sized unclaimed",
    );
}

#[gpui::test]
fn binding_an_unbound_session_from_its_pill_claims_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.sessions.push(session("s2").build());
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.advance(Duration::from_secs(6));
    h.sent();

    h.click_on("leaf-pill-s2");
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p2", Some("s2"))),
    });
    h.answer_scrollback("s2", b"");
    let claims = resize_claims(&h.sent(), "s2");
    assert_eq!(
        claims.first(),
        Some(&true),
        "the pane this client opened the session in claims its size: {claims:?}"
    );
}

#[gpui::test]
fn adding_an_unbound_session_to_the_current_tab_claims_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &pane("p1", None))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.advance(Duration::from_secs(6));
    h.sent();

    h.right_click_on("leaf-s1");
    h.click_on("session-menu-add-current");
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s1"))),
    });
    h.answer_scrollback("s1", b"");
    let claims = resize_claims(&h.sent(), "s1");
    assert_eq!(
        claims.first(),
        Some(&true),
        "the pane the user placed the session in claims its size: {claims:?}"
    );
}

/// The point `fx` across and `fy` down pane `pane_id`'s card.
fn on_pane_center(h: &mut Harness<'_>, pane_id: &str, fx: f32, fy: f32) -> Point<gpui::Pixels> {
    let frame = h.bounds(&format!("pane-frame-{pane_id}"));
    point(
        frame.origin.x + frame.size.width * fx,
        frame.origin.y + frame.size.height * fy,
    )
}

#[gpui::test]
fn dropping_an_unbound_session_on_an_empty_pane_claims_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("a").build(), session("u").build()],
        tabs: vec![tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("a")),
                pane("p2", None),
            ),
        )],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("a", b"");
    h.advance(Duration::from_secs(6));
    h.sent();

    let row = h.bounds("leaf-u");
    let from = point(
        row.origin.x + row.size.width * 0.3,
        row.origin.y + row.size.height * 0.5,
    );
    let to = on_pane_center(&mut h, "p2", 0.5, 0.5);
    h.start_drag(from);
    h.drag_to(to);
    h.release(to);
    h.sent();
    h.send(DaemonMessage::TabUpdated {
        tab: tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("a")),
                pane("p2", Some("u")),
            ),
        ),
    });
    h.answer_scrollback("u", b"");
    let claims = resize_claims(&h.sent(), "u");
    assert_eq!(
        claims.first(),
        Some(&true),
        "the pane the session was dropped on claims its size: {claims:?}"
    );
}

#[gpui::test]
fn another_clients_layout_change_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", None),
    );
    let fixture = Fixture {
        sessions: vec![session("s1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    let before = *resize_cols(&h.sent(), "s1").last().expect("p1 sized s1");

    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s1"))),
    });
    let sent = h.sent();
    assert!(
        resize_cols(&sent, "s1").last() > Some(&before),
        "p1 widened once its neighbour closed: {sent:?}"
    );
    assert_sized_unclaimed(&sent, "s1", "another client's layout change claims nothing");
}

#[gpui::test]
fn refused_split_bind_does_not_claim_a_later_bind_from_another_client(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![tab("t1", &pane("p1", Some("s1")))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.advance(Duration::from_secs(6));
    h.sent();

    h.right_click_on("leaf-s2");
    h.click_on("session-menu-add-current");
    let sent = h.sent();
    let request_id = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::SplitPane { request_id, .. } => request_id.clone(),
            _ => None,
        })
        .expect("placing s2 beside a full pane splits it with a request id");
    h.send(DaemonMessage::Error {
        message: "refused".to_owned(),
        request_id: Some(request_id),
        code: None,
    });
    h.send(DaemonMessage::TabUpdated {
        tab: tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("s1")),
                pane("p2", Some("s2")),
            ),
        ),
    });
    h.answer_scrollback("s2", b"");
    let claims = resize_claims(&h.sent(), "s2");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| !claim),
        "another client's bind after a refused split claims nothing: {claims:?}"
    );
}

#[gpui::test]
fn another_clients_font_change_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.sent();

    let mut s1 = session("s1").build();
    s1.appearance.terminal_font_size = Some(20);
    h.send(DaemonMessage::SessionUpdated {
        session: s1,
        request_id: None,
    });
    assert_sized_unclaimed(
        &h.sent(),
        "s1",
        "another client's font change claims nothing",
    );
}

#[gpui::test]
fn a_tab_switch_alone_does_not_claim(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.sent();

    h.click_on("tab-t2");
    assert_eq!(
        resize_claims(&h.sent(), "s2"),
        [false],
        "the shown pane sends its size unclaimed"
    );
}

#[gpui::test]
fn a_rebound_pane_does_not_claim_with_the_previous_sessions_input(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![tab("t1", &pane("p1", Some("s1")))],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    assert_eq!(
        resize_claims(&h.sent(), "s1").last(),
        Some(&true),
        "the click claims s1"
    );

    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s2"))),
    });
    h.answer_scrollback("s2", b"");
    let claims = resize_claims(&h.sent(), "s2");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| !claim),
        "input to s1 does not claim s2: {claims:?}"
    );
}

fn set_app_font(h: &mut Harness<'_>, font: FontSettings) {
    let root = h.root.clone();
    h.cx.update(|_, cx| root.update(cx, |root, cx| root.set_app_font(font, cx)));
    h.cx.run_until_parked_with_frame();
}

#[gpui::test]
fn a_font_size_change_claims_the_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    h.sent();

    set_app_font(
        &mut h,
        FontSettings {
            size: 20.0,
            ..FontSettings::default()
        },
    );
    let claims = resize_claims(&h.sent(), "s1");
    assert!(
        !claims.is_empty() && claims.iter().all(|claim| *claim),
        "the new font's grid claims the size: {claims:?}"
    );
}

#[gpui::test]
fn cell_width_follows_the_app_font_size(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.answer_scrollback("s1", b"");
    let before = *resize_cols(&h.sent(), "s1")
        .last()
        .expect("the pane sized its PTY");

    set_app_font(
        &mut h,
        FontSettings {
            size: 20.0,
            ..FontSettings::default()
        },
    );

    let after = *resize_cols(&h.sent(), "s1")
        .last()
        .expect("the font change resizes the PTY");
    assert!(
        after < before,
        "a larger font fits fewer columns: {before} -> {after}"
    );
}

#[gpui::test]
fn weight_setting_is_applied(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    let weight =
        |h: &mut Harness<'_>| h.root(|root, cx| root.pane_font("p1", cx).map(|f| f.weight));
    assert_eq!(weight(&mut h), Some(400), "Regular by default");

    set_app_font(
        &mut h,
        FontSettings {
            weight: 600,
            ..FontSettings::default()
        },
    );

    assert_eq!(weight(&mut h), Some(600), "the open pane draws SemiBold");
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("native-ui.json")).expect("native-ui.json"),
    )
    .expect("native-ui.json is JSON");
    assert_eq!(
        saved["terminal_font"]["weight"],
        serde_json::Value::from(600),
        "the app default is saved"
    );
}

#[gpui::test]
fn an_idless_scrollback_is_dropped_while_the_pane_loads(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();

    h.answer_scrollback_to("s1", None, true, b"RESYNC\r\n");
    assert!(
        !h.grid_text("p1").join("\n").contains("RESYNC"),
        "a resync is dropped while the pane's own load is pending"
    );
    h.answer_scrollback("s1", b"OWN\r\n");
    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("OWN") && !screen.contains("RESYNC"),
        "the pane's own reply is written, got {screen:?}"
    );
}

#[gpui::test]
fn an_idless_scrollback_replaces_a_loaded_panes_terminal(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.sent();
    h.answer_scrollback("s1", b"OLD-HISTORY\r\n");
    h.pty_raw("s1", b"OLD-LIVE\r\n");

    h.answer_scrollback_to("s1", None, true, b"RESYNCED\r\n");
    h.pty_raw("s1", b"AFTER");
    let screen = h.grid_text("p1").join("\n");
    assert!(
        screen.contains("RESYNCED") && screen.contains("AFTER"),
        "the resync and the output after it show, got {screen:?}"
    );
    assert!(
        !screen.contains("OLD-HISTORY") && !screen.contains("OLD-LIVE"),
        "only the resync's content shows, as after a fresh attach, got {screen:?}"
    );
}

/// The built-in theme with another terminal background and another red.
fn recoloured_theme() -> UiTheme {
    let mut theme = UiTheme::CONTRAST;
    theme.terminal.bg = Rgb {
        r: 0x20,
        g: 0x24,
        b: 0x30,
    };
    theme.terminal.ansi[1] = Rgb {
        r: 0xaa,
        g: 0x11,
        b: 0x22,
    };
    theme
}

/// Pane `p1`'s terminal background and the colour of the text in its top
/// left cell, `0xRRGGBB`.
fn p1_colors(h: &mut Harness<'_>) -> (u32, u32) {
    h.root(|root, cx| {
        let (background, _) = root
            .pane_terminal_colors("p1", cx)
            .expect("the pane has a terminal");
        let red = root
            .pane_cell_foreground("p1", (0, 0), cx)
            .expect("the cell has text");
        (background, red)
    })
}

/// Whether `sent` attaches a session or asks for its history again.
fn reattaches(sent: &[ClientMessage]) -> bool {
    sent.iter().any(|m| {
        matches!(
            m,
            ClientMessage::Attach { .. } | ClientMessage::LoadScrollback { .. }
        )
    })
}

#[gpui::test]
fn setting_a_theme_recolours_a_running_terminal_without_reattaching(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"\x1b[31mR\x1b[0m");
    assert_eq!(
        p1_colors(&mut h),
        (0x070609, 0xef5c5c),
        "the built-in theme's ground and red"
    );
    h.sent();

    h.root_update(|root, _, cx| root.set_theme(recoloured_theme(), cx));

    assert_eq!(
        p1_colors(&mut h),
        (0x202430, 0xaa1122),
        "the running terminal paints with the new theme's palette"
    );
    let sent = h.sent();
    assert!(!reattaches(&sent), "nothing is reattached, sent {sent:?}");
}

#[gpui::test]
fn a_session_background_override_still_wins_over_the_theme(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut paper = session("s1").build();
    paper.appearance.terminal_background_color = Some("#f6f4ef".to_owned());
    let mut h = attached(cx, &dir, paper);
    h.pty("s1", b"\x1b[31mR\x1b[0m");
    let (background, red) = p1_colors(&mut h);
    assert_eq!(background, 0xf6f4ef);

    h.root_update(|root, _, cx| root.set_theme(recoloured_theme(), cx));

    assert_eq!(
        p1_colors(&mut h),
        (0xf6f4ef, red),
        "the session's background and the palette built for it stay"
    );
    assert_ne!(red, 0xaa1122, "the theme's red is not drawn");
}

/// A session's history that arrives while its pane has never been laid
/// out (here, in a tab not shown yet) lands in the terminal's 80x24
/// placeholder; the pane's first layout must still show it as a terminal
/// of the pane's own size would: wrapped at the pane's width and running
/// to its bottom row, not reflowed from 80 columns with the rows below
/// the placeholder's cursor left blank.
#[gpui::test]
fn history_written_before_the_first_layout_fills_the_pane_to_its_bottom(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab(
                "t2",
                &split(
                    SplitDirection::Horizontal,
                    pane("p2", Some("s2")),
                    pane("p3", None),
                ),
            ),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.cx.simulate_resize(size(px(984.0), px(601.0)));
    h.answer_scrollback("s1", b"");
    // Twenty lines of 79 columns: each fits the placeholder's 80 and
    // wraps at the shown pane's width.
    let lines: Vec<String> = (1..=20)
        .map(|n| {
            format!("{n:02} {}", "abcdefghijklmnopqrstuvwxyz".repeat(3))
                .chars()
                .take(79)
                .collect()
        })
        .collect();
    h.answer_scrollback("s2", lines.join("\r\n").as_bytes());
    h.click_on("tab-t2");

    let grid = h.grid_text("p2");
    let cols = grid
        .iter()
        .map(|row| row.chars().count())
        .max()
        .expect("the shown pane has rows");
    assert!(
        cols < 79,
        "the pane is narrower than a line ({cols} columns)"
    );
    let wrapped: Vec<String> = lines
        .iter()
        .flat_map(|line| {
            let chars: Vec<char> = line.chars().collect();
            chars
                .chunks(cols)
                .map(|chunk| chunk.iter().collect::<String>())
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(wrapped.len() > grid.len(), "the history overflows the pane");
    assert_eq!(
        grid,
        wrapped[wrapped.len() - grid.len()..],
        "the pane shows the history's last {} rows at its own width",
        grid.len()
    );
}

/// A pane in a tab not shown yet is its session's query answerer: what its
/// program asks while the tab is hidden must be answered then, not queued
/// until the tab is first laid out, and the layout must not answer twice.
#[gpui::test]
fn a_hidden_pane_answers_its_program_before_it_is_first_shown(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab(
                "t2",
                &split(
                    SplitDirection::Horizontal,
                    pane("p2", Some("s2")),
                    pane("p3", None),
                ),
            ),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.cx.simulate_resize(size(px(984.0), px(601.0)));
    h.answer_scrollback("s1", b"");
    let lines: Vec<String> = (1..=20)
        .map(|n| {
            format!("{n:02} {}", "abcdefghijklmnopqrstuvwxyz".repeat(3))
                .chars()
                .take(79)
                .collect()
        })
        .collect();
    h.answer_scrollback("s2", lines.join("\r\n").as_bytes());

    // A device-attributes query, answered while the tab is not shown.
    h.pty("s2", b"\x1b[c");
    assert!(
        !h.sent_input("s2").is_empty(),
        "the hidden pane answered its program before the tab was shown"
    );
    h.click_on("tab-t2");
    assert!(
        h.sent_input("s2").is_empty(),
        "the first layout's replay sends nothing to the child"
    );
}

/// [`REMOTE`]'s connection drops, as its network thread reports it.
fn drop_remote(h: &mut Harness<'_>) {
    let target: Target = saved_remote();
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(&target).event(NetEvent::State(conn));
}

/// The details of the "Input not sent" toasts shown.
fn input_not_sent_toasts(h: &mut Harness<'_>) -> Vec<Option<String>> {
    h.root(|root, _| {
        root.toasts()
            .iter()
            .filter(|toast| toast.title == "Input not sent")
            .map(|toast| toast.detail.clone())
            .collect()
    })
}

/// What pane `pane` shows.
fn pane_text(h: &mut Harness<'_>, pane: &str) -> String {
    h.root(|root, cx| root.pane_visible_text(pane, cx))
        .expect("the pane shows a session")
}

/// Typing into a terminal whose host is reconnecting sends nothing and
/// leaves the pane scrolled where it was; one toast says why. Once the host
/// is back, a key sends and no new toast comes.
#[gpui::test]
fn typing_while_the_host_is_reconnecting_toasts_input_not_sent(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &two_tab_fixture(), &["b1", "b2"]);
    h.answer_scrollback("a1", b"");
    let mut history = String::new();
    for line in 0..80 {
        write!(history, "line {line}\r\n").expect("a string write");
    }
    h.host(&saved_remote()).pty("b1", history.as_bytes());
    let at = h.cell_center("p2", 0, 0);
    h.click(at, Modifiers::none());
    h.cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(400.0))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    h.cx.run_until_parked_with_frame();
    let scrolled = pane_text(&mut h, "p2");
    assert!(
        !scrolled.contains("line 79"),
        "the pane is scrolled back: {scrolled:?}"
    );
    h.host(&saved_remote()).sent();

    drop_remote(&mut h);
    h.keys("x");
    assert!(
        h.host(&saved_remote()).sent_input("b1").is_empty(),
        "nothing typed reaches the host"
    );
    assert_eq!(
        input_not_sent_toasts(&mut h),
        [Some("box is reconnecting.".to_owned())]
    );
    assert_eq!(
        pane_text(&mut h, "p2"),
        scrolled,
        "the pane stays scrolled back"
    );
    h.keys("y");
    assert_eq!(
        input_not_sent_toasts(&mut h).len(),
        1,
        "a second key updates the one toast"
    );

    h.host(&saved_remote()).connect();
    remote_lists(&mut h, &["b1", "b2"]);
    h.host(&saved_remote()).answer_scrollback("b1", b"");
    h.host(&saved_remote()).sent();
    h.keys("z");
    assert_eq!(h.host(&saved_remote()).sent_input("b1"), b"z");
    assert_eq!(
        input_not_sent_toasts(&mut h).len(),
        1,
        "a key sent after the reconnect raises no new toast"
    );
}

/// Typing into a terminal of This PC once its daemon was stopped says it is
/// stopped, since nothing redials it.
#[gpui::test]
fn typing_while_this_pc_is_stopped_says_it_is_stopped(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    let mut conn = Connection::new();
    conn.on_connecting();
    conn.on_socket_open(4242);
    conn.on_welcome(support::PROTOCOL, support::daemon_features(), None);
    conn.stop();
    assert_eq!(
        conn.on_closed("stopped".to_owned()),
        None,
        "no redial is due"
    );
    h.event(NetEvent::State(conn));

    h.keys("x");
    assert_eq!(
        input_not_sent_toasts(&mut h),
        [Some("This PC is stopped.".to_owned())]
    );
}

/// A host whose last attempt failed outright still redials, so the toast
/// says it is reconnecting.
#[gpui::test]
fn typing_while_a_failed_host_redials_says_it_is_reconnecting(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &two_tab_fixture(), &["b1", "b2"]);
    h.answer_scrollback("a1", b"");
    h.host(&saved_remote()).pty("b1", b"ready");
    let at = h.cell_center("p2", 0, 0);
    h.click(at, Modifiers::none());

    let target: Target = saved_remote();
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    assert!(
        conn.on_error("no answer".to_owned()).is_some(),
        "a redial is due"
    );
    h.host(&target).event(NetEvent::State(conn));

    h.keys("x");
    assert_eq!(
        input_not_sent_toasts(&mut h),
        [Some("box is reconnecting.".to_owned())]
    );
}

/// A mouse report the terminal sends while its host is reconnecting goes
/// out as before and raises no toast: only typed input is the user's own.
#[gpui::test]
fn a_mouse_report_while_the_host_is_reconnecting_raises_no_toast(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &two_tab_fixture(), &["b1", "b2"]);
    h.answer_scrollback("a1", b"");
    h.host(&saved_remote()).pty("b1", b"\x1b[?1000h\x1b[?1006h");
    let at = h.cell_center("p2", 2, 3);
    h.click(at, Modifiers::none());
    h.host(&saved_remote()).sent();

    drop_remote(&mut h);
    h.click(at, Modifiers::none());
    assert!(
        !h.host(&saved_remote()).sent_input("b1").is_empty(),
        "the report goes to the connection as before"
    );
    assert!(
        input_not_sent_toasts(&mut h).is_empty(),
        "a mouse report raises no toast"
    );
}
