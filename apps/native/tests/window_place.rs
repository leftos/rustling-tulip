//! A window place saved by v0.23.4-alpha or earlier, opened through the real
//! platform: the window comes back on the window rect it was saved from.
//! gpui's test platform has no window frame, so a UI spec cannot see this.
//!
//! The window stays hidden: nothing here shows it.
#![cfg(windows)]
#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, DevicePixels, IntoElement, Pixels, Render, Window,
    WindowOptions, div, point, px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rustling_tulip_native::{SavedPopout, placement};
use serde_json::json;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, GetWindowRect, WINDOW_EX_STYLE, WINDOW_STYLE,
};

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
