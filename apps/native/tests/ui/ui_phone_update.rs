//! The phone's read of the release feed: once at launch, and again on a
//! return to the foreground once six hours of wall time have passed since the
//! last successful read, whether or not the device slept meanwhile; a failed
//! read is tried again at the next return.

use crate::support;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{TestAppContext, WindowVisibility};
use rustling_tulip_native::phone::PhoneRoot;
use support::{Harness, TestDir};

/// How long a successful read holds before the next one is due.
const READ_EVERY: Duration = Duration::from_hours(6);

/// Sends the phone to the background and brings it back.
fn return_to_the_foreground(h: &mut Harness<'_>) {
    h.cx.simulate_visibility_change(WindowVisibility::Hidden);
    h.cx.run_until_parked();
    h.cx.simulate_visibility_change(WindowVisibility::Visible);
    h.cx.run_until_parked();
}

/// Times the phone's release feed on a wall clock the spec moves, starting
/// at the system's time now, so the launch read lies at or before it.
fn wall_clock(h: &mut Harness<'_>) -> Rc<Cell<i64>> {
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).expect("the time fits in i64"))
        .expect("the system clock is past the epoch");
    let wall = Rc::new(Cell::new(start));
    let read = Rc::clone(&wall);
    h.cx.update(|window, cx| {
        let phone = window
            .root::<PhoneRoot>()
            .flatten()
            .expect("the window's root is the phone's");
        phone.update(cx, |phone, _| phone.set_wall_clock(move || read.get()));
    });
    wall
}

/// Moves `wall` on by `by`.
fn advance_wall(wall: &Cell<i64>, by: Duration) {
    let by = i64::try_from(by.as_millis()).expect("the step fits in i64");
    wall.set(
        wall.get()
            .checked_add(by)
            .expect("the wall clock stays in range"),
    );
}

#[gpui::test]
fn the_phone_reads_the_feed_once_at_launch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let h = Harness::phone(cx, &dir);

    assert_eq!(h.updater().newest_reads(), 1);
}

#[gpui::test]
fn a_return_to_the_foreground_inside_six_hours_reads_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);
    h.updater().offer_newest("1.0.0");

    advance_wall(&wall, READ_EVERY.saturating_sub(Duration::from_secs(1)));
    return_to_the_foreground(&mut h);

    assert_eq!(
        h.updater().newest_reads(),
        1,
        "the launch read holds for six hours"
    );
}

#[gpui::test]
fn a_return_after_six_hours_reads_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);

    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    h.advance(READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(&mut h);

    assert_eq!(h.updater().newest_reads(), 2);
}

#[gpui::test]
fn a_return_after_six_hours_of_wall_time_reads_again_though_the_monotonic_clock_did_not_move(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);

    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(&mut h);

    assert_eq!(
        h.updater().newest_reads(),
        2,
        "a device asleep for six hours is due a read"
    );
}

#[gpui::test]
fn a_failed_read_is_tried_again_at_the_next_return(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);
    h.updater().fail_newest("offline");

    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(&mut h);
    assert_eq!(h.updater().newest_reads(), 2, "the read is due again");

    return_to_the_foreground(&mut h);
    assert_eq!(
        h.updater().newest_reads(),
        3,
        "a failed read leaves the next one due"
    );
}
