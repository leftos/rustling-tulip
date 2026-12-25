//! Opens the shot's window, drives it and writes its PNG.

use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, Keystroke, Window, WindowBounds, WindowHandle,
    WindowOptions, px, size,
};
use rustling_tulip_native::offscreen::show_cloaked;
use rustling_tulip_native::{RootDeps, RootView};

use crate::consts::{DRIVE_WAIT, LOAD_WAIT};
use crate::daemon::check_daemon;
use crate::drive::drive;
use crate::shot::Shot;
use crate::win32;

/// Opens the root view in a cloaked window that is never activated.
pub(super) fn open_window(
    deps: RootDeps,
    window_size: (u16, u16),
    cx: &mut App,
) -> Result<WindowHandle<RootView>> {
    let (width, height) = window_size;
    let bounds = Bounds::centered(None, size(px(width.into()), px(height.into())), cx);
    cx.open_window_sync(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // gpui activates any window it shows, so it opens hidden and
            // `show_cloaked` shows it.
            focus: false,
            show: false,
            ..Default::default()
        },
        move |window, cx| {
            show_cloaked(window, window_size);
            cx.new(|cx| RootView::with_transport(deps, window, cx))
        },
    )
    .context("opening the window")
}

/// Waits for the fixture to draw, drives the window to the view, checks it
/// got there, then captures it on a thread of its own.
pub(super) async fn drive_and_capture(
    handle: WindowHandle<RootView>,
    shot: &Shot,
    address: usize,
    cx: &mut AsyncApp,
    failure: &Mutex<Option<anyhow::Error>>,
) -> Result<()> {
    let view = shot.view;
    let sample = shot.viewer_sample();
    cx.background_executor().timer(LOAD_WAIT).await;
    for step in 0..view.steps() {
        cx.update_window(handle.into(), |_, window, cx| {
            drive(view, step, address, &sample, window, cx)
        })??;
        cx.background_executor().timer(DRIVE_WAIT).await;
    }
    let reached = handle.update(cx, |root, _, _| view.reached(root))?;
    if !reached {
        bail!("the input for the {} view did not open it", view.name());
    }
    check_daemon(failure)?;
    capture(shot.out.clone(), address, failure).await
}

/// Writes the window at `address` to `out`, on a thread of its own.
pub(super) async fn capture(
    out: PathBuf,
    address: usize,
    failure: &Mutex<Option<anyhow::Error>>,
) -> Result<()> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("capture".to_owned())
        .spawn(move || {
            if tx.send(win32::write_settled(address, &out)).is_err() {
                tracing::warn!("the capture finished after the app stopped waiting");
            }
        })
        .context("starting the capture thread")?;
    let settled = rx
        .await
        .context("the capture thread ended without an answer")??;
    check_daemon(failure)?;
    if !settled {
        tracing::warn!("the window kept changing; wrote its last capture");
    }
    Ok(())
}

pub(super) fn press(key: &str, window: &mut Window, cx: &mut App) -> Result<()> {
    let keystroke = Keystroke::parse_with_os(key, cx.platform_info().os)
        .map_err(|err| anyhow!("parsing the keystroke {key}: {err:?}"))?;
    window.dispatch_keystroke(keystroke, cx);
    Ok(())
}
