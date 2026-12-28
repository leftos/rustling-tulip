//! Where a window sits in the Z order among the client's own windows.

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use gpui::AsyncApp;
use gpui::{AnyWindowHandle, App};
#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Puts `window` directly behind `main`, raising nothing and taking no
/// foreground. It does not show a hidden window: call it once gpui has shown
/// the window, since the show raises it. Its place, size and minimized or
/// maximized state are kept. Call it outside an App update: the move sends the
/// window messages, which are lost inside one.
#[cfg(windows)]
pub fn place_behind(window: RawWindowHandle, main: RawWindowHandle) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };

    let (Some(window), Some(main)) = (hwnd(window), hwnd(main)) else {
        tracing::warn!("putting a pop-out behind the main window: a window has no Win32 handle");
        return;
    };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: the flags leave the window where and as it is and keep it from
    // being activated, and Windows rejects the handle of one that has closed.
    if let Err(err) = unsafe { SetWindowPos(window, Some(main), 0, 0, 0, 0, flags) } {
        tracing::warn!("putting a pop-out behind the main window: {err}");
    }
}

/// How many times a pop-out is checked for gpui's show, a millisecond apart at
/// the least, before it is placed anyway.
#[cfg(windows)]
const SHOW_TRIES: u32 = 2000;

/// How [`place_behind_when_shown`] ended.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BehindOutcome {
    /// The pop-out was placed once it was visible.
    PlacedOnceShown,
    /// The pop-out was not shown within the tries and was placed anyway.
    PlacedAtBound,
    /// A window had closed, so nothing was placed.
    Closed,
}

/// Waits for gpui to show `popout`, then puts it behind `main`: the show
/// raises a window, so a placement made before it is undone. A pop-out still
/// hidden at the last of `tries` is placed anyway, and logged. Run it on the
/// foreground executor, outside an App update.
#[cfg(windows)]
pub async fn place_behind_when_shown(
    popout: AnyWindowHandle,
    main: AnyWindowHandle,
    tries: u32,
    cx: &mut AsyncApp,
) -> BehindOutcome {
    let mut tried = 1;
    loop {
        let (Some(window), Some(behind)) = (raw_handle(popout, cx), raw_handle(main, cx)) else {
            return BehindOutcome::Closed;
        };
        if is_visible(window) {
            place_behind(window, behind);
            return BehindOutcome::PlacedOnceShown;
        }
        if tried >= tries {
            tracing::warn!(
                "a pop-out was not shown in time; putting it behind the main window anyway"
            );
            place_behind(window, behind);
            return BehindOutcome::PlacedAtBound;
        }
        tried += 1;
        cx.background_executor()
            .timer(Duration::from_millis(1))
            .await;
    }
}

#[cfg(windows)]
fn is_visible(window: RawWindowHandle) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    // SAFETY: a plain query; a handle that has closed answers false.
    hwnd(window).is_some_and(|window| unsafe { IsWindowVisible(window) }.as_bool())
}

#[cfg(windows)]
fn hwnd(raw: RawWindowHandle) -> Option<windows::Win32::Foundation::HWND> {
    let RawWindowHandle::Win32(handle) = raw else {
        return None;
    };
    let address = handle.hwnd.get().cast_unsigned();
    Some(windows::Win32::Foundation::HWND(
        std::ptr::with_exposed_provenance_mut(address),
    ))
}

/// Places `popout` behind `main`, once gpui has shown it, from a task of its
/// own, outside the App update the caller is in. Nothing to do when there is
/// no window to place or no main window to place it behind.
#[cfg(windows)]
pub(crate) fn place_behind_once_open(
    popout: Option<AnyWindowHandle>,
    main: Option<AnyWindowHandle>,
    cx: &mut App,
) {
    let (Some(popout), Some(main)) = (popout, main) else {
        return;
    };
    cx.spawn(async move |cx| {
        place_behind_when_shown(popout, main, SHOW_TRIES, cx).await;
    })
    .detach();
}

/// Windows alone places a pop-out behind the main window: elsewhere this does
/// nothing.
#[cfg(not(windows))]
pub(crate) fn place_behind_once_open(
    _popout: Option<AnyWindowHandle>,
    _main: Option<AnyWindowHandle>,
    _cx: &mut App,
) {
}

/// The platform handle of `window`; none, logged, once it has closed or when
/// it has none.
#[cfg(windows)]
fn raw_handle(window: AnyWindowHandle, cx: &mut AsyncApp) -> Option<RawWindowHandle> {
    let read = window.update(cx, |_, window, _| {
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    });
    match read {
        Ok(Ok(raw)) => Some(raw),
        Ok(Err(err)) => {
            tracing::warn!("putting a pop-out behind the main window: reading a handle: {err}");
            None
        }
        Err(err) => {
            tracing::debug!("a window closed before a pop-out was put behind it: {err:#}");
            None
        }
    }
}
