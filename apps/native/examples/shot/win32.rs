//! Win32 window capture: clicking, reading pixels and writing the PNG.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PW_CLIENTONLY, PrintWindow};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, PW_RENDERFULLCONTENT, PostMessageW, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

/// How long the window gets to stop changing between captures.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
/// The gap between two captures that must match.
const CAPTURE_GAP: Duration = Duration::from_millis(250);
/// `wParam` of a mouse message while the left button is down.
const MK_LBUTTON: usize = 0x0001;
/// Where the pointer is parked after a click: off the client area, so no
/// hover or tooltip shows in the capture.
const PARKED: (i32, i32) = (-10, -10);

fn hwnd(address: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(address))
}

/// Clicks client point `at`, in logical pixels, of the window at
/// `address` with posted mouse messages (a move, a press, a release), as
/// the OS delivers a click, then parks the pointer off the client area.
/// Posted messages reach only this window: the user's pointer and focus
/// are untouched.
pub fn click(address: usize, (x, y): (i32, i32)) -> Result<()> {
    let hwnd = hwnd(address);
    // SAFETY: a plain query on this live window; 0 means it has no DPI.
    let dpi = match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        dpi => i32::try_from(dpi).unwrap_or(96),
    };
    let at = coordinates(x * dpi / 96, y * dpi / 96);
    post(hwnd, WM_MOUSEMOVE, 0, at)?;
    post(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, at)?;
    post(hwnd, WM_LBUTTONUP, 0, at)?;
    post(hwnd, WM_MOUSEMOVE, 0, coordinates(PARKED.0, PARKED.1))
}

/// Turns the wheel `notches` notches toward the user over client point
/// `at`, in logical pixels, of the window at `address`, with one posted
/// wheel message, whose position Windows gives in screen pixels.
pub fn wheel_down(address: usize, (x, y): (i32, i32), notches: i16) -> Result<()> {
    /// One notch of the wheel, as `WM_MOUSEWHEEL` counts it.
    const WHEEL_DELTA: i16 = 120;
    let hwnd = hwnd(address);
    // SAFETY: a plain query on this live window; 0 means it has no DPI.
    let dpi = match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        dpi => i32::try_from(dpi).unwrap_or(96),
    };
    let mut at = POINT {
        x: x * dpi / 96,
        y: y * dpi / 96,
    };
    // SAFETY: `at` is a live POINT and `hwnd` a live window.
    if !unsafe { ClientToScreen(hwnd, &raw mut at) }.as_bool() {
        bail!("mapping the wheel's point to the screen failed");
    }
    let delta = notches.saturating_mul(-WHEEL_DELTA);
    let wparam = usize::from(delta.cast_unsigned()) << 16;
    post(hwnd, WM_MOUSEWHEEL, wparam, coordinates(at.x, at.y))
}

/// Client pixel (`x`, `y`) packed as a mouse message's `lParam`: two
/// signed 16-bit words, `y` high.
fn coordinates(x: i32, y: i32) -> isize {
    let packed = ((y & 0xffff) << 16) | (x & 0xffff);
    isize::try_from(packed).unwrap_or_default()
}

fn post(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> Result<()> {
    // SAFETY: posts a plain input message to a live window.
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam)) }
        .with_context(|| format!("posting mouse message {message:#x} to the window"))
}

/// The address of `window`'s Win32 handle, which crosses threads where
/// an `HWND` cannot.
pub fn window_address(window: &Window) -> Result<usize> {
    // `Window::window_handle` is gpui's own handle; the raw one is the trait's.
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => Ok(handle.hwnd.get().cast_unsigned()),
        other => Err(anyhow!("the window has no Win32 handle ({other:?})")),
    }
}

/// A capture of the client area: top-down rows of BGRA pixels.
#[derive(PartialEq, Eq)]
struct Frame {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

/// Captures the window at `address` until two captures in a row match or
/// [`SETTLE_TIMEOUT`] passes, and writes the last one to `out`. Returns
/// whether the window settled.
pub fn write_settled(address: usize, out: &Path) -> Result<bool> {
    let hwnd = hwnd(address);
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let mut last = capture(hwnd)?;
    let settled = loop {
        std::thread::sleep(CAPTURE_GAP);
        let next = capture(hwnd)?;
        let same = next == last;
        last = next;
        if same {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
    };
    let blank = last
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .all(|&[blue, green, red, _]| [blue, green, red] == [0, 0, 0]);
    if blank {
        bail!("the window captured black: it drew nothing");
    }
    write_png(&last, out)?;
    Ok(settled)
}

/// The client area through `PrintWindow` with `PW_RENDERFULLCONTENT`,
/// which reads the compositor's copy of a cloaked window without
/// showing, moving or activating it.
fn capture(hwnd: HWND) -> Result<Frame> {
    let mut rect = RECT::default();
    // SAFETY: an out-pointer to a local, on a live window handle.
    unsafe { GetClientRect(hwnd, &raw mut rect) }.context("reading the client rect")?;
    let (width, height) = (rect.right, rect.bottom);
    if width <= 0 || height <= 0 {
        bail!("the window has no client area ({width}x{height})");
    }
    let pixels = usize::try_from(width)? * usize::try_from(height)?;
    let mut bgra = vec![0u8; pixels * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>())?,
            biWidth: width,
            // Negative: top-down rows.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let flags = PRINT_WINDOW_FLAGS(PW_CLIENTONLY.0 | PW_RENDERFULLCONTENT);
    let rows = u32::try_from(height)?;
    // SAFETY: the DCs and bitmap are created, used and released here, on
    // a live window; `bgra` holds the bitmap's full size in the format
    // `info` describes.
    let (printed, lines) = unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(dc, bitmap.into());
        let printed = PrintWindow(hwnd, dc, flags);
        SelectObject(dc, previous);
        let bits = Some(bgra.as_mut_ptr().cast());
        let lines = GetDIBits(dc, bitmap, 0, rows, bits, &raw mut info, DIB_RGB_COLORS);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        (printed.as_bool(), lines)
    };
    if !printed {
        bail!("PrintWindow failed on the shot window");
    }
    if lines != height {
        bail!("GetDIBits copied {lines} of {height} rows");
    }
    check_out_of_the_way(hwnd)?;
    Ok(Frame {
        width: u32::try_from(width)?,
        height: rows,
        bgra,
    })
}

/// Fails unless the window is still cloaked and not the foreground
/// window: the shot must never show on screen or take the user's focus.
fn check_out_of_the_way(hwnd: HWND) -> Result<()> {
    let mut cloaked: u32 = 0;
    let size = u32::try_from(size_of::<u32>())?;
    // SAFETY: an out-pointer to a local of the size passed, on a live
    // window handle.
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size) }
        .context("reading the window's cloaked state")?;
    if cloaked == 0 {
        bail!("the shot window is not cloaked, so it may show on screen");
    }
    // SAFETY: a plain query.
    if unsafe { GetForegroundWindow() } == hwnd {
        bail!("the shot window became the foreground window");
    }
    Ok(())
}

/// Writes `frame` to `out` as an RGBA PNG; the capture's alpha is
/// undefined, so every pixel is written opaque.
fn write_png(frame: &Frame, out: &Path) -> Result<()> {
    let mut rgba = Vec::with_capacity(frame.bgra.len());
    for &[blue, green, red, _] in frame.bgra.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[red, green, blue, u8::MAX]);
    }
    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().context("writing the PNG header")?;
    writer
        .write_image_data(&rgba)
        .context("writing the PNG pixels")?;
    writer.finish().context("finishing the PNG")
}
