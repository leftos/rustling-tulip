//! The main window's size, position and monitor: what `native-ui.json` keeps
//! of them and how the window opens from it.

use std::path::Path;
use std::rc::Rc;

#[cfg(windows)]
use gpui::PlatformDisplay;
use gpui::{Bounds, DisplayId, Pixels, Size, Window, WindowBounds, WindowOptions, point, px, size};
#[cfg(any(windows, test))]
use gpui::{DevicePixels, Edges, Point};
use serde::{Deserialize, Serialize};

use crate::popouts::PopoutKey;
use crate::sidebar::{load_ui_state, save_ui_state};

/// The main window's place as saved: its restore rect in logical pixels,
/// whether it was maximized, and the monitor it was on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    /// The monitor's stable id; `None` when it could not be read.
    #[serde(default)]
    pub display_uuid: Option<String>,
    /// Whether the rect is the window's visible frame. A place saved by
    /// v0.23.4-alpha or earlier lacks it: on Windows that rect is the content
    /// rect [`to_frame`] turns into the frame.
    #[serde(default)]
    pub frame: bool,
}

/// The windows that were minimized when the client quit for an update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MinimizedForUpdate {
    /// Whether the main window was.
    pub main: bool,
    /// The open pop-outs that were.
    pub popouts: Vec<PopoutKey>,
}

impl MinimizedForUpdate {
    /// Whether no window was minimized.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.main && self.popouts.is_empty()
    }
}

/// Reads the main window's saved place from the layout file in `dir`, and
/// takes from it the windows a quit for an update left minimized: they are
/// cleared in the file at once, so only this start sees them.
pub(crate) fn take_saved_start(dir: &Path) -> (Option<WindowState>, Option<MinimizedForUpdate>) {
    let mut ui = load_ui_state(dir);
    let minimized = ui.minimized_for_update.take();
    if minimized.is_some()
        && let Err(err) = save_ui_state(dir, &ui)
    {
        tracing::warn!("clearing the windows an update left minimized: {err:#}");
    }
    (ui.window, minimized)
}

/// The windows this start keeps minimized: those `saved` by the quit for an
/// update, when an update started this client (`updated`) and it is not
/// cloaked (`offscreen`); else none.
pub(crate) fn start_minimized(
    saved: Option<MinimizedForUpdate>,
    updated: bool,
    offscreen: bool,
) -> MinimizedForUpdate {
    saved.filter(|_| updated && !offscreen).unwrap_or_default()
}

/// How a window first shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstShow {
    /// Hidden, for `offscreen::show_cloaked` to show: gpui activates any
    /// window it shows in front.
    Cloaked,
    /// Minimized, never on the screen first.
    Minimized,
    /// In front, with the keyboard.
    InFront,
    /// On the screen, taking no focus.
    Unfocused,
}

impl FirstShow {
    /// The options of a window that opens at `place` and first shows this
    /// way. Its build closure must also call [`Self::begin`].
    #[must_use]
    pub fn options(self, place: (Option<DisplayId>, WindowBounds)) -> WindowOptions {
        let (display_id, window_bounds) = place;
        let show = match self {
            Self::Cloaked => false,
            // macOS draws a window it shows before it minimizes it, while
            // Windows needs the show, which gpui then does minimized.
            Self::Minimized => !cfg!(target_os = "macos"),
            Self::InFront | Self::Unfocused => true,
        };
        WindowOptions {
            window_bounds: Some(window_bounds),
            display_id,
            focus: self == Self::InFront,
            show,
            ..Default::default()
        }
    }

    /// Whether a window that first shows this way is put behind the main one:
    /// one that opens on the screen without the focus, unless the main window
    /// is minimized and has no place to be behind.
    #[must_use]
    pub fn opens_behind(self, main_minimized: bool) -> bool {
        self == Self::Unfocused && !main_minimized
    }

    /// Minimizes `window`, which is being built, when it opens minimized. On
    /// Windows gpui's first show, still to come, then shows it that way.
    pub fn begin(self, window: &Window) {
        if self == Self::Minimized {
            window.minimize_window();
        }
    }
}

/// Asks whether a window is minimized: [`is_minimized`] in the app, a fake in
/// the specs, since gpui's test windows panic when asked for their handle.
pub type MinimizedQuery = Rc<dyn Fn(&Window) -> bool>;

/// What [`to_frame`] needs to know of the monitor a window opens on.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameMeasures {
    /// Device pixels per logical pixel.
    pub scale: f32,
    /// How far the window rect, invisible resize borders included, reaches
    /// past the content on each side.
    pub sides: Edges<DevicePixels>,
    /// The sides on the primary monitor, where Windows usually creates a
    /// window: what a place saved as a content rect most likely had taken off
    /// it, even on another monitor. The file does not say, and a system
    /// setting changed while the window was elsewhere made it that monitor's
    /// sides, so such a place comes back a few pixels off once.
    pub saved_sides: Edges<DevicePixels>,
    /// The work area's origin minus the monitor's: zero unless a taskbar is
    /// at the top or the left.
    pub work_offset: Point<DevicePixels>,
}

/// The visible border gpui counts as part of a window's frame, in device
/// pixels.
#[cfg(any(windows, test))]
const VISIBLE_BORDER: i32 = 1;

/// Where the window rect of the place `saved` was, as the visible frame.
/// A place already marked as a frame is returned as it is.
///
/// An unmarked rect is the window rect moved in by half the saved sides' sum
/// on each axis, not by each side, and it is relative to the work area's
/// origin.
#[cfg(any(windows, test))]
#[must_use]
pub fn to_frame(saved: &WindowState, measures: &FrameMeasures) -> WindowState {
    if saved.frame {
        return saved.clone();
    }
    let content = Bounds {
        origin: point(px(saved.x), px(saved.y)),
        size: size(px(saved.width), px(saved.height)),
    }
    .to_device_pixels(measures.scale);
    let saved_sides = measures.saved_sides;
    let width = saved_sides.left.0 + saved_sides.right.0;
    let height = saved_sides.top.0 + saved_sides.bottom.0;
    let outer_left = content.origin.x.0 - width / 2 + measures.work_offset.x.0;
    let outer_top = content.origin.y.0 - height / 2 + measures.work_offset.y.0;
    // The resize borders on the left, right and bottom are invisible but for
    // the visible border; the title bar's top has none.
    let hidden_left = measures.sides.left.0 - VISIBLE_BORDER;
    let hidden_right = measures.sides.right.0 - VISIBLE_BORDER;
    let hidden_bottom = measures.sides.bottom.0 - VISIBLE_BORDER;
    let frame = Bounds {
        origin: point(
            DevicePixels(outer_left + hidden_left),
            DevicePixels(outer_top),
        ),
        size: size(
            DevicePixels(content.size.width.0 + width - hidden_left - hidden_right),
            DevicePixels(content.size.height.0 + height - hidden_bottom),
        ),
    }
    .to_pixels(measures.scale);
    WindowState {
        x: f32::from(frame.origin.x),
        y: f32::from(frame.origin.y),
        width: f32::from(frame.size.width),
        height: f32::from(frame.size.height),
        maximized: saved.maximized,
        display_uuid: saved.display_uuid.clone(),
        frame: true,
    }
}

/// The DPI of `display`.
#[cfg(windows)]
fn monitor_dpi(display: &dyn PlatformDisplay) -> anyhow::Result<u32> {
    use anyhow::Context as _;
    use windows::Win32::Graphics::Gdi::HMONITOR;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    // gpui's display id on Windows is the monitor's handle.
    let address = usize::try_from(u64::from(display.id())).context("a monitor's handle")?;
    let monitor = HMONITOR(std::ptr::with_exposed_provenance_mut(address));
    let (mut dpi, mut dpi_y) = (0u32, 0u32);
    // SAFETY: both out parameters are locals this call writes; a handle that
    // is no monitor's is refused with an error.
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut dpi_y) }
        .context("reading the monitor's DPI")?;
    anyhow::ensure!(dpi > 0, "the monitor reports a DPI of 0");
    Ok(dpi)
}

/// The sides at `dpi` of a window as this app opens them: resizable, with
/// the system's title bar.
#[cfg(windows)]
fn frame_sides(dpi: u32) -> anyhow::Result<Edges<DevicePixels>> {
    use anyhow::Context as _;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{
        WS_CAPTION, WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX,
        WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
    };

    // The styles gpui creates such a window with.
    let style =
        WS_SYSMENU | WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MINIMIZEBOX | WS_CAPTION | WS_CLIPSIBLINGS;
    let ex_style = WS_EX_APPWINDOW | WS_EX_WINDOWEDGE;
    let mut frame = RECT::default();
    // SAFETY: the call only writes `frame`, a local.
    unsafe { AdjustWindowRectExForDpi(&raw mut frame, style, false, ex_style, dpi) }
        .context("reading the window frame's sides")?;
    Ok(Edges {
        top: DevicePixels(-frame.top),
        right: DevicePixels(frame.right),
        bottom: DevicePixels(frame.bottom),
        left: DevicePixels(-frame.left),
    })
}

/// The measures of `display`, where a window opens, with `primary` the
/// primary monitor.
#[cfg(windows)]
pub fn frame_measures(
    display: &dyn PlatformDisplay,
    primary: &dyn PlatformDisplay,
) -> anyhow::Result<FrameMeasures> {
    use anyhow::Context as _;

    let dpi = monitor_dpi(display)?;
    let scale = f32::from(u16::try_from(dpi).context("the monitor's DPI")?) / 96.0;
    let work = display.visible_bounds().to_device_pixels(scale).origin;
    let screen = display.bounds().to_device_pixels(scale).origin;
    Ok(FrameMeasures {
        scale,
        sides: frame_sides(dpi)?,
        saved_sides: frame_sides(monitor_dpi(primary)?)?,
        work_offset: point(
            DevicePixels(work.x.0 - screen.x.0),
            DevicePixels(work.y.0 - screen.y.0),
        ),
    })
}

/// Where the window's rect comes from when it opens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RestoreRect {
    /// Centred on the primary monitor at this size.
    Centered(Size<Pixels>),
    /// Exactly this rect.
    At(Bounds<Pixels>),
}

/// How the main window opens: on which monitor (`None` is the primary),
/// where, and whether maximized.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Restore<D> {
    pub display: Option<D>,
    pub rect: RestoreRect,
    pub maximized: bool,
}

/// What to save for a window whose bounds are `bounds`, on the monitor
/// `display_uuid`: its restore rect, maximized or not. A fullscreen window
/// saves its restore rect as a plain window. `None` for a rect with no area,
/// which is nothing to reopen at.
#[must_use]
pub fn to_window_state(bounds: WindowBounds, display_uuid: Option<String>) -> Option<WindowState> {
    let (rect, maximized) = match bounds {
        WindowBounds::Windowed(rect) | WindowBounds::Fullscreen(rect) => (rect, false),
        WindowBounds::Maximized(rect) => (rect, true),
    };
    let width = f32::from(rect.size.width);
    let height = f32::from(rect.size.height);
    let has_area = width > 0.0 && height > 0.0;
    has_area.then(|| WindowState {
        x: f32::from(rect.origin.x),
        y: f32::from(rect.origin.y),
        width,
        height,
        maximized,
        display_uuid,
        frame: true,
    })
}

/// How to open the window from `saved`, given the connected monitors as
/// (id, uuid). Nothing saved opens `default_size` centred on the primary; a
/// saved monitor still connected gets the saved rect on it; one that is gone
/// gets the saved size centred on the primary. A rect saved without a
/// monitor is placed as saved, where gpui moves it onto the primary when it
/// is not on it.
#[must_use]
pub fn restore_options<D: Copy>(
    saved: Option<&WindowState>,
    displays: &[(D, String)],
    default_size: Size<Pixels>,
) -> Restore<D> {
    let Some(saved) = saved else {
        return Restore {
            display: None,
            rect: RestoreRect::Centered(default_size),
            maximized: false,
        };
    };
    let rect = Bounds {
        origin: point(px(saved.x), px(saved.y)),
        size: size(px(saved.width), px(saved.height)),
    };
    let (display, rect) = match &saved.display_uuid {
        None => (None, RestoreRect::At(rect)),
        Some(uuid) => displays
            .iter()
            .find(|(_, candidate)| candidate == uuid)
            .map_or((None, RestoreRect::Centered(rect.size)), |(id, _)| {
                (Some(*id), RestoreRect::At(rect))
            }),
    };
    Restore {
        display,
        rect,
        maximized: saved.maximized,
    }
}

/// Whether `window` is minimized, when its bounds say nothing about where it
/// should reopen. gpui has no such query, so this asks Windows. Only for a
/// real window: gpui's test windows panic when asked for their handle.
#[cfg(windows)]
#[must_use]
pub fn is_minimized(window: &Window) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::IsIconic;
    // `Window::window_handle` is gpui's own handle; the raw one is the trait's.
    let raw = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
    let handle = match raw {
        Ok(RawWindowHandle::Win32(handle)) => handle,
        other => {
            tracing::debug!("the window has no Win32 handle ({other:?}); taken as not minimized");
            return false;
        }
    };
    let address = handle.hwnd.get().cast_unsigned();
    let hwnd = HWND(std::ptr::with_exposed_provenance_mut(address));
    // SAFETY: a plain query on this live window's handle.
    unsafe { IsIconic(hwnd) }.as_bool()
}

/// Whether `window` is minimized to the Dock. gpui has no such query, so this
/// asks `AppKit`. Only for a real window, as on Windows.
#[cfg(target_os = "macos")]
#[must_use]
pub fn is_minimized(window: &Window) -> bool {
    use objc2::rc::Retained;
    use objc2_app_kit::NSView;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let raw = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
    let handle = match raw {
        Ok(RawWindowHandle::AppKit(handle)) => handle,
        other => {
            tracing::debug!("the window has no AppKit view ({other:?}); taken as not minimized");
            return false;
        }
    };
    // SAFETY: the `NSView` of a window gpui still owns, borrowed for this
    // call, on the main thread, where AppKit frees views.
    let view = unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) };
    view.and_then(|view| view.window())
        .is_some_and(|window| window.isMiniaturized())
}

/// Whether `window` is minimized; only Windows and macOS are asked.
#[cfg(not(any(windows, target_os = "macos")))]
#[must_use]
pub fn is_minimized(_window: &Window) -> bool {
    false
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::sidebar::UiState;

    fn default_size() -> Size<Pixels> {
        size(px(1000.0), px(640.0))
    }

    fn saved(uuid: Option<&str>, maximized: bool) -> WindowState {
        WindowState {
            x: 1920.0,
            y: 100.0,
            width: 1200.0,
            height: 800.0,
            maximized,
            display_uuid: uuid.map(str::to_owned),
            frame: true,
        }
    }

    fn saved_rect() -> Bounds<Pixels> {
        Bounds {
            origin: point(px(1920.0), px(100.0)),
            size: size(px(1200.0), px(800.0)),
        }
    }

    fn displays() -> Vec<(u32, String)> {
        vec![(0, "primary".to_owned()), (1, "secondary".to_owned())]
    }

    #[test]
    fn no_saved_state_opens_centred_default() {
        let restore = restore_options(None, &displays(), default_size());
        assert_eq!(
            restore,
            Restore {
                display: None,
                rect: RestoreRect::Centered(default_size()),
                maximized: false,
            }
        );
    }

    #[test]
    fn saved_display_is_resolved_by_uuid() {
        let state = saved(Some("secondary"), false);
        let restore = restore_options(Some(&state), &displays(), default_size());
        assert_eq!(
            restore,
            Restore {
                display: Some(1),
                rect: RestoreRect::At(saved_rect()),
                maximized: false,
            }
        );
    }

    #[test]
    fn missing_display_falls_back_to_primary_with_saved_size() {
        let state = saved(Some("unplugged"), false);
        let restore = restore_options(Some(&state), &displays(), default_size());
        assert_eq!(
            restore,
            Restore {
                display: None,
                rect: RestoreRect::Centered(saved_rect().size),
                maximized: false,
            }
        );
    }

    #[test]
    fn maximized_restores_maximized_with_its_restore_rect() {
        let state = saved(Some("secondary"), true);
        let restore = restore_options(Some(&state), &displays(), default_size());
        assert_eq!(
            restore,
            Restore {
                display: Some(1),
                rect: RestoreRect::At(saved_rect()),
                maximized: true,
            }
        );
        let back = to_window_state(
            WindowBounds::Maximized(saved_rect()),
            state.display_uuid.clone(),
        );
        assert_eq!(
            back,
            Some(state),
            "a maximized window saves its restore rect"
        );
    }

    #[test]
    fn fullscreen_saves_its_restore_rect_as_a_plain_window() {
        let state = to_window_state(WindowBounds::Fullscreen(saved_rect()), None);
        assert_eq!(state, Some(saved(None, false)));
    }

    #[test]
    fn degenerate_rect_is_not_saved() {
        let flat = Bounds {
            origin: point(px(10.0), px(10.0)),
            size: size(px(800.0), px(0.0)),
        };
        assert_eq!(to_window_state(WindowBounds::Windowed(flat), None), None);
        let negative = Bounds {
            origin: point(px(10.0), px(10.0)),
            size: size(px(-5.0), px(600.0)),
        };
        assert_eq!(
            to_window_state(WindowBounds::Windowed(negative), None),
            None
        );
    }

    /// An unmarked place holding `rect` (x, y, width, height).
    fn unmarked([x, y, width, height]: [f32; 4]) -> WindowState {
        WindowState {
            x,
            y,
            width,
            height,
            maximized: false,
            display_uuid: Some("primary".to_owned()),
            frame: false,
        }
    }

    /// The same place marked as a frame holding `rect`.
    fn framed(rect: [f32; 4]) -> WindowState {
        WindowState {
            frame: true,
            ..unmarked(rect)
        }
    }

    fn sides(left: i32, top: i32, right: i32, bottom: i32) -> Edges<DevicePixels> {
        Edges {
            top: DevicePixels(top),
            right: DevicePixels(right),
            bottom: DevicePixels(bottom),
            left: DevicePixels(left),
        }
    }

    /// 96 dpi with the taskbar at the bottom.
    fn plain_measures() -> FrameMeasures {
        FrameMeasures {
            scale: 1.0,
            sides: sides(8, 31, 8, 8),
            saved_sides: sides(8, 31, 8, 8),
            work_offset: point(DevicePixels(0), DevicePixels(0)),
        }
    }

    #[test]
    fn unmarked_place_becomes_the_frame_of_the_same_window_rect() {
        // Window rect (92, 81)-(1308, 920), frame (99, 81)-(1301, 913).
        let saved = unmarked([100.0, 100.0, 1200.0, 800.0]);
        assert_eq!(
            to_frame(&saved, &plain_measures()),
            framed([99.0, 81.0, 1202.0, 832.0])
        );
    }

    #[test]
    fn unmarked_place_converts_in_device_pixels_at_scale_1_5() {
        // Window rect (150, 150)-(1350, 1050) with sides 11, 46, 11, 11: the
        // saved rect is moved in by 11 and 28 at the top left and by 11 and
        // 29 at the bottom right, so (161, 178)-(1339, 1021); the frame is
        // (160, 150)-(1340, 1040).
        let saved = unmarked([161.0 / 1.5, 178.0 / 1.5, 1178.0 / 1.5, 843.0 / 1.5]);
        let measures = FrameMeasures {
            scale: 1.5,
            sides: sides(11, 46, 11, 11),
            saved_sides: sides(11, 46, 11, 11),
            ..plain_measures()
        };
        assert_eq!(
            to_frame(&saved, &measures),
            framed([160.0 / 1.5, 150.0 / 1.5, 1180.0 / 1.5, 890.0 / 1.5])
        );
    }

    #[test]
    fn unmarked_place_on_a_monitor_at_another_scale_gets_the_primarys_sides_back() {
        // The same window rect, (150, 150)-(1350, 1050), on a 150% monitor
        // beside a 100% primary: moved in by the primary's 8 and 19 at the
        // top left and 8 and 20 at the bottom right, so (158, 169)-(1342,
        // 1030); the frame is still (160, 150)-(1340, 1040).
        let saved = unmarked([158.0 / 1.5, 169.0 / 1.5, 1184.0 / 1.5, 861.0 / 1.5]);
        let measures = FrameMeasures {
            scale: 1.5,
            sides: sides(11, 46, 11, 11),
            ..plain_measures()
        };
        assert_eq!(
            to_frame(&saved, &measures),
            framed([160.0 / 1.5, 150.0 / 1.5, 1180.0 / 1.5, 890.0 / 1.5])
        );
    }

    #[test]
    fn taskbar_at_the_top_moves_the_frame_down_by_its_height() {
        let saved = unmarked([100.0, 100.0, 1200.0, 800.0]);
        let measures = FrameMeasures {
            work_offset: point(DevicePixels(0), DevicePixels(48)),
            ..plain_measures()
        };
        assert_eq!(
            to_frame(&saved, &measures),
            framed([99.0, 129.0, 1202.0, 832.0])
        );
    }

    #[test]
    fn marked_place_is_not_converted() {
        let saved = framed([100.0, 100.0, 1200.0, 800.0]);
        assert_eq!(to_frame(&saved, &plain_measures()), saved);
    }

    #[test]
    fn saved_place_is_marked_as_a_frame() {
        for bounds in [
            WindowBounds::Windowed(saved_rect()),
            WindowBounds::Maximized(saved_rect()),
            WindowBounds::Fullscreen(saved_rect()),
        ] {
            let state = to_window_state(bounds, None).expect("a rect with an area is saved");
            assert!(state.frame, "{bounds:?}");
        }
    }

    #[test]
    fn a_start_keeps_windows_minimized_only_after_an_update_and_never_cloaked() {
        let popout = || PopoutKey::Tab {
            tab_id: "t1".to_owned(),
        };
        let of = |main, popouts| MinimizedForUpdate { main, popouts };
        let saved = [
            None,
            Some(of(true, Vec::new())),
            Some(of(false, vec![popout()])),
            Some(of(true, vec![popout()])),
        ];
        for saved in saved {
            for (updated, offscreen) in [(true, false), (true, true), (false, false), (false, true)]
            {
                let expected = match &saved {
                    Some(saved) if updated && !offscreen => saved.clone(),
                    _ => MinimizedForUpdate::default(),
                };
                assert_eq!(
                    start_minimized(saved.clone(), updated, offscreen),
                    expected,
                    "{saved:?}, updated {updated}, offscreen {offscreen}"
                );
            }
        }
    }

    #[test]
    fn only_an_unfocused_window_opens_behind_and_never_a_minimized_one() {
        for show in [
            FirstShow::Cloaked,
            FirstShow::Minimized,
            FirstShow::InFront,
            FirstShow::Unfocused,
        ] {
            for main_minimized in [false, true] {
                assert_eq!(
                    show.opens_behind(main_minimized),
                    show == FirstShow::Unfocused && !main_minimized,
                    "{show:?}, main minimized {main_minimized}"
                );
            }
        }
    }

    #[test]
    fn window_state_round_trips_through_ui_json() {
        let ui = UiState {
            window: Some(saved(Some("secondary"), true)),
            ..UiState::default()
        };
        let text = serde_json::to_string(&ui).expect("serialize");
        let back: UiState = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, ui);

        let old: UiState =
            serde_json::from_str(r#"{ "sidebar_collapsed": true }"#).expect("an older file");
        assert_eq!(old.window, None, "a file from before window state loads");
    }
}
