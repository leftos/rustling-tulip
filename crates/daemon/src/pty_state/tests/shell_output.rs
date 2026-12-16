//! When a plain shell's output counts as work.

use crate::pty_state::shell_watch::shell_output_is_working;

#[test]
fn shell_output_below_minimum_does_not_mark_working() {
    assert!(!shell_output_is_working(0, 120));
}

#[test]
fn shell_echo_budget_suppresses_typed_input_redraws() {
    assert!(!shell_output_is_working(32, 220));
}

#[test]
fn pwsh_syntax_highlight_burst_does_not_mark_working() {
    // Typing 4 chars into PSReadLine: ~100 bytes of redraw per char,
    // including cursor moves, color sets, and the re-emitted line tail.
    assert!(!shell_output_is_working(4, 400));
}

#[test]
fn shell_command_output_marks_working() {
    assert!(shell_output_is_working(8, 1_200));
}
