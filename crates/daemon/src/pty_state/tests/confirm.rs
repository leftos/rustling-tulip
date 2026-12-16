//! The confirmation window's parking and scheduling.

use crate::pty_state::confirm::{Confirm, Target};
use crate::pty_state::status::StatusRead;
use crate::pty_state::{CHECK_DEBOUNCE, CONFIRM_SPACING};
use protocol::SessionStatus;
use tokio::time::Instant;

/// A record read no window can be moved by.
fn read() -> StatusRead {
    StatusRead {
        status: SessionStatus::Idle,
        hook_driven: false,
        main_hook_time: None,
        pending: false,
        held: None,
        raise: None,
        chat_answers: 0,
        background: false,
    }
}

#[test]
fn a_parked_window_is_not_due() {
    let t0 = Instant::now();
    let mut confirm = Confirm::new(t0);
    assert!(!confirm.agree(read(), Target::AgentShown, t0));
    let now = t0 + CONFIRM_SPACING * 3;
    // The spin's precondition: a window past its spacing is due at once.
    assert!(confirm.next_check(None) <= Some(now));
    confirm.park();
    assert_eq!(confirm.check_at, None, "no check is scheduled");
    assert_eq!(confirm.next_check(None), None);
    assert_eq!(confirm.window.map(|window| window.agreeing), Some(1));
}

#[test]
fn a_parked_window_counts_again_on_a_matching_check() {
    let t0 = Instant::now();
    let mut confirm = Confirm::new(t0);
    assert!(!confirm.agree(read(), Target::AgentShown, t0));
    let now = t0 + CONFIRM_SPACING * 3;
    confirm.park();
    assert!(!confirm.agree(read(), Target::AgentShown, now));
    assert_eq!(
        confirm.window.as_ref().map(|window| window.agreeing),
        Some(2)
    );
    assert_eq!(
        confirm.next_check(None),
        Some(now + CONFIRM_SPACING),
        "the count cleared the park"
    );
}

#[test]
fn a_parked_window_still_wakes_for_a_new_frame() {
    let t0 = Instant::now();
    let mut confirm = Confirm::new(t0);
    assert!(!confirm.agree(read(), Target::AgentShown, t0));
    let now = t0 + CONFIRM_SPACING * 3;
    confirm.park();
    confirm.schedule(now);
    assert_eq!(confirm.next_check(None), Some(now + CHECK_DEBOUNCE));
}

#[test]
fn parking_without_a_window_changes_nothing() {
    let t0 = Instant::now();
    let mut confirm = Confirm::new(t0);
    confirm.schedule(t0);
    let before = confirm.next_check(None);
    confirm.park();
    assert_eq!(confirm.next_check(None), before);
}
