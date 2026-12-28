//! Paint specs: the stopped-pane overlays sit their message and buttons on a
//! card, the main area is opaque, so nothing behind the window shows through
//! it, and no status indicator asks for a new frame of the whole window.

use std::fs;
use std::path::{Path, PathBuf};

use crate::support;

use gpui::{Bounds, Pixels, TestAppContext};
use rustling_tulip_native::palette::GROUND;
use support::{Fixture, Harness, TestDir, session};

/// Whether the element tagged `selector` has been painted on screen. gpui
/// keeps the bounds of an element that left the tree, so a `false` only
/// holds for an element the spec never showed.
fn painted(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).origin.x >= gpui::px(0.0)
}

/// Whether `inner`'s area lies inside `outer`'s.
fn inside(outer: &Bounds<Pixels>, inner: &Bounds<Pixels>) -> bool {
    outer.origin.x <= inner.origin.x
        && outer.origin.y <= inner.origin.y
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width
        && inner.origin.y + inner.size.height <= outer.origin.y + outer.size.height
}

/// The fill the main area paints.
fn main_fill(h: &mut Harness<'_>) -> u32 {
    h.root(rustling_tulip_native::RootView::main_area_fill)
}

/// Next-frame callbacks each of three delivered frames ran, once settled.
fn asked(h: &mut Harness<'_>) -> Vec<usize> {
    h.cx.run_until_parked_with_frame();
    (0..3)
        .map(|_| {
            let ran = h.cx.update(gpui::Window::run_next_frame_callbacks);
            h.cx.run_until_parked_with_frame();
            ran
        })
        .collect()
}

#[gpui::test]
fn a_working_session_asks_for_no_frames(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").status("working").build());
    let mut h = Harness::with(cx, &dir, &fixture);

    assert!(h.in_model("footer-glyph-working-working"));
    assert!(
        painted(&mut h, "footer-glyph-working-working"),
        "the arc is drawn"
    );
    assert_eq!(asked(&mut h), [0, 0, 0]);
}

#[gpui::test]
fn a_session_with_background_work_asks_for_no_frames(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut background = session("s1").build();
    background.background = true;
    let mut h = Harness::with(cx, &dir, &Fixture::single(background));

    assert!(
        painted(&mut h, "leaf-glyph-s1-background"),
        "the arc is drawn"
    );
    assert_eq!(asked(&mut h), [0, 0, 0]);
}

#[gpui::test]
fn a_pending_connection_asks_for_no_frames(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());
    h.lose_connection();

    assert!(painted(&mut h, "connecting-overlay"), "the dot is shown");
    assert_eq!(asked(&mut h), [0, 0, 0]);
}

#[gpui::test]
fn an_idle_window_waits_on_no_clock(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));

    assert_eq!(asked(&mut h), [0, 0, 0]);
    assert!(!h.root(|root, _| root.live_timer_armed()));
}

#[gpui::test]
fn a_header_collapses_after_a_resize_alone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let label = "Petal footer polish across every pane header";
    let fixture = Fixture::single(session("s1").label(label).build());
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    // A chat view has no terminal, whose resize would redraw the window.
    h.click_on("pane-view-chat-p1");
    assert!(
        !painted(&mut h, "pane-overflow-p1"),
        "a wide header has its buttons"
    );

    h.cx.simulate_resize(gpui::size(gpui::px(660.0), gpui::px(600.0)));
    // The frame that lays the grid out anew; the one it asks for follows.
    h.cx.run_until_parked_with_frame();

    assert!(
        painted(&mut h, "pane-overflow-p1"),
        "the buttons moved into the menu"
    );
    assert_eq!(asked(&mut h), [0, 0, 0], "and it settles");
}

/// The `.rs` files under `dir`, at any depth.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .expect("the source folder is readable")
        .map(|entry| entry.expect("its entries are readable").path())
        .flat_map(|path| {
            if path.is_dir() {
                rust_files(&path)
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                vec![path]
            } else {
                Vec::new()
            }
        })
        .collect()
}

/// The frame counts above miss an animation a timer drives, so the source is
/// checked too.
#[test]
fn no_animation_in_the_client_repeats() {
    let files = rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(!files.is_empty(), "no source file found");
    let repeating: Vec<_> = files
        .into_iter()
        .filter(|path| {
            fs::read_to_string(path)
                .expect("a source file is readable")
                .contains(".repeat()")
        })
        .collect();
    assert!(
        repeating.is_empty(),
        "a repeating element animation redraws the whole window every screen refresh; \
         use a timed transformation on an svg instead: {repeating:?}"
    );
}

#[gpui::test]
fn exited_overlay_buttons_sit_on_a_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").exited(3).build());
    let mut h = Harness::with(cx, &dir, &fixture);

    assert!(painted(&mut h, "exited-card-p1"), "the card is painted");
    assert!(h.in_model("exited-card-p1"), "the card is in the model");
    let card = h.bounds("exited-card-p1");
    for selector in [
        "exited-restart-p1",
        "exited-new-session-p1",
        "exited-remove-pane-p1",
    ] {
        assert!(painted(&mut h, selector), "{selector} is painted");
        let button = h.bounds(selector);
        assert!(inside(&card, &button), "{selector} sits on the card");
    }
}

#[gpui::test]
fn abandoned_overlay_buttons_sit_on_a_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(
        session("s1")
            .abandoned()
            .last_prompt("fix the build")
            .build(),
    );
    let mut h = Harness::with(cx, &dir, &fixture);

    assert!(painted(&mut h, "abandoned-card-p1"), "the card is painted");
    assert!(h.in_model("abandoned-card-p1"), "the card is in the model");
    let card = h.bounds("abandoned-card-p1");
    for selector in ["abandoned-resume-p1", "abandoned-dismiss-p1"] {
        assert!(painted(&mut h, selector), "{selector} is painted");
        let button = h.bounds(selector);
        assert!(inside(&card, &button), "{selector} sits on the card");
    }
}

#[gpui::test]
fn main_area_is_opaque_with_no_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::default());

    assert_eq!(
        main_fill(&mut h),
        GROUND,
        "the empty main area paints the ground"
    );
}

#[gpui::test]
fn main_area_is_opaque_with_a_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture::single(session("s1").build());
    let mut h = Harness::with(cx, &dir, &fixture);

    assert!(h.in_model("pane-grid-p1"), "the tab shows its pane");
    assert_eq!(
        main_fill(&mut h),
        GROUND,
        "the gutter around the pane paints the ground"
    );
}
