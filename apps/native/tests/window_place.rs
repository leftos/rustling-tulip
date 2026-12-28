//! What only real windows show, which gpui's test platform cannot: it has no
//! window frame and no Z order.
//!
//! A window place saved by v0.23.4-alpha or earlier opens on the window rect
//! it was saved from, its window never shown. A pop-out placed behind the main
//! window stays behind it, both windows cloaked and never activated. A window
//! an update's restart opens minimized is never in front, and comes back at
//! its saved place.
#![cfg(windows)]
#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, DevicePixels, IntoElement,
    Pixels, Render, Window, WindowBounds, WindowOptions, div, point, px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustling_tulip_native::window_order::{BehindOutcome, place_behind, place_behind_when_shown};
use rustling_tulip_native::{FirstShow, SavedPopout, placement};
use serde_json::json;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindow, GetWindowLongPtrW,
    GetWindowLongW, GetWindowPlacement, GetWindowRect, IsIconic, IsWindowVisible, IsZoomed,
    SW_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNA, SetWindowLongPtrW, ShowWindow, WINDOW_EX_STYLE,
    WINDOW_STYLE, WINDOWPLACEMENT, WS_EX_NOACTIVATE,
};
use windows::core::BOOL;

struct Empty;

impl Render for Empty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// What Windows says of the opened window.
struct Opened {
    dpi: u32,
    /// The window rect, on the screen.
    rect: RECT,
    /// The frame's sides around the content, as offsets from it.
    frame: RECT,
    monitor: MONITORINFO,
}

fn saved_rect() -> Bounds<Pixels> {
    Bounds {
        origin: point(px(100.0), px(100.0)),
        size: size(px(600.0), px(400.0)),
    }
}

/// Reads `window`'s rect, frame and monitor from Windows.
fn read_window(window: &Window) -> Opened {
    let raw = HasWindowHandle::window_handle(window)
        .expect("the window has a handle")
        .as_raw();
    let address = match raw {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get().cast_unsigned()),
        _ => None,
    }
    .expect("a Win32 handle");
    let hwnd = HWND(std::ptr::with_exposed_provenance_mut(address));
    let (mut rect, mut frame) = (RECT::default(), RECT::default());
    let mut monitor = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).expect("a small struct"),
        ..Default::default()
    };
    // SAFETY: plain queries on this live window's handle, writing only the
    // locals above; `monitor.cbSize` names its own length.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetWindowRect(hwnd, &raw mut rect).expect("the window's rect");
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE).cast_unsigned());
        let ex_style = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE).cast_unsigned());
        AdjustWindowRectExForDpi(&raw mut frame, style, false, ex_style, dpi)
            .expect("the window's frame");
        let near = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        assert!(
            GetMonitorInfoW(near, &raw mut monitor).as_bool(),
            "the window's monitor"
        );
        Opened {
            dpi,
            rect,
            frame,
            monitor,
        }
    }
}

/// The left, top, right and bottom of the window rect whose content rect
/// v0.23.4-alpha saved as `content`: the frame's width and height split in
/// half around it, in coordinates that start at the work area.
fn old_window_rect(content: Bounds<DevicePixels>, opened: &Opened) -> [i32; 4] {
    let width = opened.frame.right - opened.frame.left;
    let height = opened.frame.bottom - opened.frame.top;
    let (work, screen) = (opened.monitor.rcWork, opened.monitor.rcMonitor);
    let left = content.origin.x.0 - width / 2 + work.left - screen.left;
    let top = content.origin.y.0 - height / 2 + work.top - screen.top;
    [
        left,
        top,
        left + content.size.width.0 + width,
        top + content.size.height.0 + height,
    ]
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn place_saved_by_v0_23_4_alpha_reopens_on_the_same_window_rect() {
    let result = Rc::new(RefCell::new(None));
    let seen = result.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        let uuid = cx
            .primary_display()
            .and_then(|display| display.uuid().ok())
            .map(|uuid| uuid.to_string());
        let rect = saved_rect();
        let saved: SavedPopout = serde_json::from_value(json!({
            "key": { "kind": "tab", "tab_id": "t1" },
            "window": {
                "x": f32::from(rect.origin.x),
                "y": f32::from(rect.origin.y),
                "width": f32::from(rect.size.width),
                "height": f32::from(rect.size.height),
                "maximized": false,
                "display_uuid": uuid,
            }
        }))
        .expect("a place as v0.23.4-alpha wrote it");
        let (display_id, bounds) = placement(saved.window.as_ref(), (1100, 720), cx);
        let opened = cx.open_window_sync(
            WindowOptions {
                window_bounds: Some(bounds),
                display_id,
                focus: false,
                show: false,
                ..Default::default()
            },
            move |window, cx| {
                let content = saved_rect().to_device_pixels(window.scale_factor());
                *result.borrow_mut() = Some((content, read_window(window)));
                cx.new(|_| Empty)
            },
        );
        assert!(opened.is_ok(), "opening the window: {:?}", opened.err());
        cx.quit();
    });

    let (content, opened) = seen.borrow_mut().take().expect("the window opened");
    let expected = old_window_rect(content, &opened);
    let RECT {
        left,
        top,
        right,
        bottom,
    } = opened.rect;
    let actual = [left, top, right, bottom];
    // Above 96 dpi the visible border may not be 1 px, and gpui then moves
    // the window rect by the difference.
    let allowed = i32::from(opened.dpi != 96);
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| (actual - expected).abs() <= allowed),
        "at {} dpi the window rect is {actual:?}, saved from {expected:?}",
        opened.dpi
    );
}

fn raw_handle(window: &Window) -> RawWindowHandle {
    HasWindowHandle::window_handle(window)
        .expect("the window has a handle")
        .as_raw()
}

fn hwnd_of(raw: RawWindowHandle) -> HWND {
    let address = match raw {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get().cast_unsigned()),
        _ => None,
    }
    .expect("a Win32 handle");
    HWND(std::ptr::with_exposed_provenance_mut(address))
}

/// Whether `upper` is among the windows above `lower` in the Z order.
fn is_above(upper: HWND, lower: HWND) -> bool {
    // SAFETY: plain queries on window handles; one that has just closed
    // ends the walk with an error.
    let mut above = unsafe { GetWindow(lower, GW_HWNDPREV) };
    while let Ok(window) = above {
        if window == upper {
            return true;
        }
        // SAFETY: as above.
        above = unsafe { GetWindow(window, GW_HWNDPREV) };
    }
    false
}

/// Marks the hidden `window` never to be activated and cloaks it, so that
/// showing it puts nothing in front of the user.
fn keep_out_of_sight(window: &Window) {
    let hwnd = hwnd_of(raw_handle(window));
    let noactivate = isize::try_from(WS_EX_NOACTIVATE.0).expect("a small style");
    let cloak = BOOL::from(true);
    // SAFETY: writes the style and the cloak of this live, hidden window;
    // `cloak` outlives the call that reads it.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | noactivate);
        let size = u32::try_from(size_of::<BOOL>()).expect("a small type");
        DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const cloak).cast(), size)
            .expect("cloak the window");
    }
}

/// Opens a hidden, cloaked window with `bounds` and gives both its handles.
fn open_cloaked(bounds: Option<WindowBounds>, cx: &mut App) -> (AnyWindowHandle, RawWindowHandle) {
    let handle = Rc::new(RefCell::new(None));
    let seen = handle.clone();
    let opened = cx.open_window_sync(
        WindowOptions {
            window_bounds: bounds,
            focus: false,
            show: false,
            ..Default::default()
        },
        move |window, cx| {
            keep_out_of_sight(window);
            *seen.borrow_mut() = Some(raw_handle(window));
            cx.new(|_| Empty)
        },
    );
    let window = opened.expect("opening a window");
    (window.into(), handle.take().expect("the window opened"))
}

/// Whether a window is minimized, maximized or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Show {
    Normal,
    Minimized,
    Maximized,
}

/// What Windows says of a pop-out beside the main window.
#[derive(Debug)]
struct Placed {
    /// Whether the main window is above the pop-out.
    behind: bool,
    visible: bool,
    state: Show,
    /// Left, top, right and bottom.
    rect: [i32; 4],
    foreground: HWND,
}

fn read_placed(popout: RawWindowHandle, main: RawWindowHandle) -> Placed {
    let hwnd = hwnd_of(popout);
    let mut rect = RECT::default();
    // SAFETY: plain queries on this live window, writing only the local.
    let (visible, minimized, maximized, foreground) = unsafe {
        GetWindowRect(hwnd, &raw mut rect).expect("the window's rect");
        (
            IsWindowVisible(hwnd).as_bool(),
            IsIconic(hwnd).as_bool(),
            IsZoomed(hwnd).as_bool(),
            GetForegroundWindow(),
        )
    };
    let state = match (minimized, maximized) {
        (true, _) => Show::Minimized,
        (false, true) => Show::Maximized,
        (false, false) => Show::Normal,
    };
    Placed {
        behind: is_above(hwnd_of(main), hwnd),
        visible,
        state,
        rect: [rect.left, rect.top, rect.right, rect.bottom],
        foreground,
    }
}

/// Opens a hidden main window and then a hidden pop-out with `popout_bounds`,
/// and gives what `run` reads from them.
fn with_windows<T: 'static>(
    popout_bounds: Option<WindowBounds>,
    run: fn(RawWindowHandle, RawWindowHandle) -> T,
) -> T {
    let result = Rc::new(RefCell::new(None));
    let seen = result.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        let (_, main) = open_cloaked(None, cx);
        let (_, popout) = open_cloaked(popout_bounds, cx);
        *result.borrow_mut() = Some(run(popout, main));
        cx.quit();
    });
    seen.borrow_mut().take().expect("the windows opened")
}

/// Shows the window without activating it, as gpui shows a restored pop-out.
fn show_without_activating(raw: RawWindowHandle) {
    // SAFETY: showing a live, cloaked window without activating it.
    let _ = unsafe { ShowWindow(hwnd_of(raw), SW_SHOWNA) };
}

fn assert_shown_behind(before: &Placed, after: &Placed) {
    assert!(
        after.behind,
        "the pop-out sits above the main window: {after:?}"
    );
    assert!(after.visible, "the pop-out is hidden: {after:?}");
    assert_eq!(
        after.foreground, before.foreground,
        "the foreground window changed"
    );
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_popout_shown_and_then_placed_behind_stays_under_the_main_window() {
    let (before, after) = with_windows(None, |popout, main| {
        show_without_activating(main);
        show_without_activating(popout);
        let before = read_placed(popout, main);
        place_behind(popout, main);
        (before, read_placed(popout, main))
    });

    assert_shown_behind(&before, &after);
    assert_eq!(
        after.rect, before.rect,
        "a visible pop-out moved or resized"
    );
    assert_eq!(after.state, Show::Normal, "{after:?}");
}

/// What happens to the pop-out while the helper waits for its show.
#[derive(Clone, Copy)]
enum Meanwhile {
    Shown,
    Nothing,
    Closed,
}

/// The pop-out before and after a run of `place_behind_when_shown`; neither is
/// read once the pop-out has closed.
struct Waited {
    before: Placed,
    after: Option<Placed>,
    outcome: BehindOutcome,
}

/// Opens a hidden main window and pop-out, runs `prepare` on them, then starts
/// the helper with `tries` and does `meanwhile` from a task queued after it.
fn wait_and_place(
    popout_bounds: Option<WindowBounds>,
    prepare: fn(RawWindowHandle, RawWindowHandle),
    tries: u32,
    meanwhile: Meanwhile,
) -> Waited {
    let result = Rc::new(RefCell::new(None));
    let seen = result.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        let (main_window, main) = open_cloaked(None, cx);
        let (popout_window, popout) = open_cloaked(popout_bounds, cx);
        prepare(popout, main);
        let before = read_placed(popout, main);
        let helper = cx.spawn(async move |cx| {
            place_behind_when_shown(popout_window, main_window, tries, cx).await
        });
        let other = cx.spawn(async move |cx| match meanwhile {
            Meanwhile::Shown => show_without_activating(popout),
            Meanwhile::Nothing => {}
            Meanwhile::Closed => cx.update(|cx| {
                popout_window
                    .update(cx, |_, window, _| window.remove_window())
                    .expect("close the pop-out");
            }),
        });
        cx.spawn(async move |cx| {
            let outcome = helper.await;
            other.await;
            let closed = matches!(meanwhile, Meanwhile::Closed);
            let after = (!closed).then(|| read_placed(popout, main));
            *result.borrow_mut() = Some(Waited {
                before,
                after,
                outcome,
            });
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    seen.borrow_mut().take().expect("the helper ended")
}

fn show_main(_: RawWindowHandle, main: RawWindowHandle) {
    show_without_activating(main);
}

fn show_both(popout: RawWindowHandle, main: RawWindowHandle) {
    show_without_activating(main);
    show_without_activating(popout);
}

/// More tries than any show queued behind the helper needs.
const TRIES: u32 = 2000;

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_popout_shown_while_awaited_is_placed_behind_the_main_window() {
    let waited = wait_and_place(None, show_main, TRIES, Meanwhile::Shown);

    assert_eq!(waited.outcome, BehindOutcome::PlacedOnceShown);
    let after = waited.after.expect("the pop-out is open");
    assert_shown_behind(&waited.before, &after);
    assert_eq!(
        after.rect, waited.before.rect,
        "the pop-out moved or resized"
    );
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_popout_already_shown_is_placed_behind_the_main_window() {
    let waited = wait_and_place(None, show_both, TRIES, Meanwhile::Nothing);

    assert!(!waited.before.behind, "{:?}", waited.before);
    assert_eq!(waited.outcome, BehindOutcome::PlacedOnceShown);
    let after = waited.after.expect("the pop-out is open");
    assert_shown_behind(&waited.before, &after);
}

/// A restored pop-out can open maximized, from a place saved that way.
#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_maximized_popout_shown_while_awaited_is_behind_and_stays_maximized() {
    let bounds = Some(WindowBounds::Maximized(saved_rect()));
    let waited = wait_and_place(bounds, show_main, TRIES, Meanwhile::Shown);

    assert_eq!(
        waited.before.state,
        Show::Maximized,
        "the pop-out opened maximized"
    );
    assert_eq!(waited.outcome, BehindOutcome::PlacedOnceShown);
    let after = waited.after.expect("the pop-out is open");
    assert_shown_behind(&waited.before, &after);
    assert_eq!(after.state, Show::Maximized, "{after:?}");
    assert_eq!(
        after.rect, waited.before.rect,
        "the pop-out moved or resized"
    );
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_popout_never_shown_is_placed_behind_at_the_last_try() {
    // Neither window is shown, so the newer pop-out starts above the main one.
    let waited = wait_and_place(None, |_, _| {}, 3, Meanwhile::Nothing);

    assert!(!waited.before.behind, "{:?}", waited.before);
    assert_eq!(waited.outcome, BehindOutcome::PlacedAtBound);
    let after = waited.after.expect("the pop-out is open");
    assert!(after.behind, "{after:?}");
    assert!(!after.visible, "placing showed the pop-out: {after:?}");
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_popout_closed_while_awaited_is_not_placed() {
    let waited = wait_and_place(None, show_main, TRIES, Meanwhile::Closed);

    assert_eq!(waited.outcome, BehindOutcome::Closed);
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_minimized_popout_placed_behind_stays_minimized() {
    let (before, after) = with_windows(None, |popout, main| {
        show_without_activating(main);
        show_without_activating(popout);
        // SAFETY: minimizing a live, cloaked window without activating it.
        let _ = unsafe { ShowWindow(hwnd_of(popout), SW_SHOWMINNOACTIVE) };
        let before = read_placed(popout, main);
        place_behind(popout, main);
        (before, read_placed(popout, main))
    });

    assert_eq!(before.state, Show::Minimized, "the pop-out was minimized");
    assert_eq!(after.state, Show::Minimized, "{after:?}");
    assert_shown_behind(&before, &after);
    assert_eq!(after.rect, before.rect, "the pop-out moved or resized");
}

/// Where a window is, and where Windows restores it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Whereabouts {
    state: Show,
    /// The window rect: left, top, right and bottom.
    rect: [i32; 4],
    /// The rect it has when neither minimized nor maximized.
    normal: [i32; 4],
}

fn read_whereabouts(raw: RawWindowHandle) -> Whereabouts {
    let placed = read_placed(raw, raw);
    let mut placement = WINDOWPLACEMENT {
        length: u32::try_from(size_of::<WINDOWPLACEMENT>()).expect("a small struct"),
        ..Default::default()
    };
    // SAFETY: a plain query on this live window, writing only the local,
    // whose `length` names its own size.
    unsafe { GetWindowPlacement(hwnd_of(raw), &raw mut placement) }.expect("the placement");
    let normal = placement.rcNormalPosition;
    Whereabouts {
        state: placed.state,
        rect: placed.rect,
        normal: [normal.left, normal.top, normal.right, normal.bottom],
    }
}

/// A window opened minimized: as it was created, once gpui had shown it, and
/// after the user's restore.
struct OpenedMinimized {
    created: Whereabouts,
    shown: Whereabouts,
    in_front: bool,
    restored: Whereabouts,
}

/// Opens a cloaked window from a saved place with the options and the first
/// step the app gives one it keeps minimized, then restores it.
fn open_minimized(maximized: bool) -> OpenedMinimized {
    let result = Rc::new(RefCell::new(None));
    let seen = result.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        let rect = saved_rect();
        let saved: SavedPopout = serde_json::from_value(json!({
            "key": { "kind": "tab", "tab_id": "t1" },
            "window": {
                "x": f32::from(rect.origin.x),
                "y": f32::from(rect.origin.y),
                "width": f32::from(rect.size.width),
                "height": f32::from(rect.size.height),
                "maximized": maximized,
                "frame": true,
            }
        }))
        .expect("a saved place");
        let created = Rc::new(RefCell::new(None));
        let built = created.clone();
        let options =
            FirstShow::Minimized.options(placement(saved.window.as_ref(), (1100, 720), cx));
        let opened = cx.open_window_sync(options, move |window, cx| {
            keep_out_of_sight(window);
            let raw = raw_handle(window);
            *built.borrow_mut() = Some((raw, read_whereabouts(raw)));
            FirstShow::Minimized.begin(window);
            cx.new(|_| Empty)
        });
        opened.expect("opening a window");
        let (raw, created) = created.take().expect("the window was built");
        cx.spawn(async move |cx| {
            wait_until_visible(raw, cx).await;
            let shown = read_whereabouts(raw);
            // SAFETY: plain query, then restoring a live, cloaked window, as
            // its taskbar button does.
            let in_front = unsafe {
                let in_front = GetForegroundWindow() == hwnd_of(raw);
                let _ = ShowWindow(hwnd_of(raw), SW_RESTORE);
                in_front
            };
            *result.borrow_mut() = Some(OpenedMinimized {
                created,
                shown,
                in_front,
                restored: read_whereabouts(raw),
            });
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    seen.borrow_mut().take().expect("the window was shown")
}

/// Waits for gpui's first show of the window, at most [`TRIES`] looks.
async fn wait_until_visible(raw: RawWindowHandle, cx: &mut AsyncApp) {
    for _ in 0..TRIES {
        // SAFETY: a plain query on a live window's handle.
        if unsafe { IsWindowVisible(hwnd_of(raw)) }.as_bool() {
            return;
        }
        cx.background_executor()
            .timer(Duration::from_millis(1))
            .await;
    }
    // Never shown: the caller's read of its state fails the spec.
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_window_opened_minimized_restores_to_its_saved_place() {
    let opened = open_minimized(false);

    assert_eq!(opened.shown.state, Show::Minimized, "{:?}", opened.shown);
    assert!(!opened.in_front, "the minimized window took the foreground");
    assert_eq!(opened.created.state, Show::Normal, "{:?}", opened.created);
    assert_eq!(opened.restored, opened.created);
}

#[test]
#[ignore = "opens a window: run through rt.ps1 native-smoke"]
fn a_window_saved_maximized_and_opened_minimized_restores_maximized() {
    let opened = open_minimized(true);

    assert_eq!(opened.shown.state, Show::Minimized, "{:?}", opened.shown);
    assert!(!opened.in_front, "the minimized window took the foreground");
    assert_eq!(
        opened.created.state,
        Show::Maximized,
        "{:?}",
        opened.created
    );
    assert_eq!(opened.restored, opened.created);
}
