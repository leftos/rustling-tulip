//! The real `rustling-tulip-native` binary as an update relaunches it: which
//! of its windows come back minimized, and where. Its windows are neither
//! cloaked nor hidden, so each spec refuses to run on the desktop a person
//! uses. Ignored by default; run by `.\rt.ps1 native-smoke`, which the gate
//! gives a hidden desktop.

#![cfg(windows)]
#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

#[expect(dead_code, reason = "each spec file uses its own share of the helper")]
mod support;

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::live::{HANG_GUARD, LiveDaemon, kill_tree};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT};
use windows::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, GetSystemMetricsForDpi,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_HWNDPREV, GetClassNameW, GetWindow, GetWindowPlacement, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SM_CXFRAME,
    SM_CXPADDEDBORDER, SW_RESTORE, ShowWindowAsync, WINDOWPLACEMENT,
};
use windows::core::BOOL;

/// The file the native client keeps its identity in, under the config dir
/// (`CLIENT_ID_FILE` in `apps/native/src/net.rs`).
const CLIENT_ID_FILE: &str = "client-id-native";
/// What the client logs once its handshake with the daemon succeeds
/// (`apps/native/src/net.rs`).
const CONNECTED_LINE: &str = "connected to daemon";
/// The class of every window gpui opens.
const WINDOW_CLASS: &str = "GPUI::Window";
/// The seeded tab's id and name, which its pop-out window is titled by.
const TAB: &str = "rt-relaunch-tab";
/// The main window's saved place and the pop-out's, in logical pixels.
const MAIN_PLACE: [i32; 4] = [100, 100, 900, 600];
const POPOUT_PLACE: [i32; 4] = [200, 150, 800, 500];
/// How many starts in a row must each put the pop-out behind.
const STARTS: usize = 5;

/// The name of the desktop this thread's windows open on.
fn desktop_name() -> String {
    let mut name = [0u16; 128];
    // SAFETY: reads this thread's own desktop handle, which is not ours to
    // close, and copies its name into a buffer of the size passed.
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId()).expect("read this thread's desktop");
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            u32::try_from(size_of_val(&name)).expect("a small buffer"),
            None,
        )
        .expect("read this thread's desktop name");
    }
    text_of(&name)
}

/// The text in `buffer` up to its NUL.
fn text_of(buffer: &[u16]) -> String {
    let text = buffer.split(|unit| *unit == 0).next().unwrap_or_default();
    String::from_utf16_lossy(text)
}

/// Fails unless this run has a desktop of its own: the client opens real
/// windows, which must never show on anyone's screen.
fn refuse_the_users_desktop() {
    let name = desktop_name();
    assert!(
        !name.eq_ignore_ascii_case("Default"),
        "refused: this thread's desktop is {name:?}, the one a person uses, and the client would \
         open windows on it; run it through rt.ps1 native-smoke"
    );
}

/// The client binary, killed with everything under it on drop.
struct Client(Child);

impl Drop for Client {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            kill_tree(self.0.id());
        }
        let _ = self.0.wait();
    }
}

/// One visible window of the client, as Windows says it is.
#[derive(Clone, Copy, Debug)]
struct Seen {
    hwnd: HWND,
    popout: bool,
    iconic: bool,
}

/// The visible gpui windows of process `pid`.
fn windows_of(pid: u32) -> Vec<Seen> {
    unsafe extern "system" fn collect(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector `windows_of` passes, alive for the
        // whole `EnumWindows` call.
        let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
        found.push(hwnd);
        BOOL(1)
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only writes through the pointer to `all`, which
    // outlives the call.
    let listed = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut all as isize)) };
    if let Err(err) = listed {
        // A desktop with no window yet: a failure that names no error.
        assert!(err.code().is_ok(), "list the windows: {err}");
    }
    all.into_iter()
        .filter_map(|hwnd| {
            let (mut owner, mut class, mut title) = (0, [0u16; 64], [0u16; 128]);
            // SAFETY: plain queries on a window handle, writing only the
            // locals; one that has just closed answers nothing.
            let (visible, iconic) = unsafe {
                GetWindowThreadProcessId(hwnd, Some(&raw mut owner));
                GetClassNameW(hwnd, &mut class);
                GetWindowTextW(hwnd, &mut title);
                (IsWindowVisible(hwnd).as_bool(), IsIconic(hwnd).as_bool())
            };
            let ours = owner == pid && visible && text_of(&class) == WINDOW_CLASS;
            ours.then(|| Seen {
                hwnd,
                popout: text_of(&title) == TAB,
                iconic,
            })
        })
        .collect()
}

/// A daemon with one tab, and the client's config folder.
struct Relaunch {
    daemon: LiveDaemon,
}

/// One start of the client, and whether the main window and the pop-out have
/// been seen on the screen, not minimized, since it was launched.
struct Started {
    client: Client,
    log: PathBuf,
    main_on_screen: bool,
    popout_on_screen: bool,
}

impl Relaunch {
    fn new(test: &str) -> Self {
        refuse_the_users_desktop();
        // SAFETY: sets this process's DPI mode, so rects read in physical
        // pixels; a second call fails harmlessly.
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut daemon = LiveDaemon::start(test);
        let client_id = daemon_client::client_identity_in(&daemon.config_dir(), CLIENT_ID_FILE)
            .expect("create the client's identity")
            .client_id;
        daemon.kill();
        let state = json!({
            "repos": [],
            "workspaces": [],
            "layouts": { client_id.as_str(): {
                "tabs": [{
                    "id": TAB,
                    "name": TAB,
                    "content": { "kind": "diff", "repo_id": "r1", "path": "a.rs", "against": null },
                    "created_at": "2026-01-01T00:00:00Z",
                }],
            } },
        });
        std::fs::write(daemon.config_dir().join("state.json"), state.to_string())
            .expect("seed state.json");
        daemon.restart_after_reboot();
        Self { daemon }
    }

    fn ui_file(&self) -> PathBuf {
        self.daemon.config_dir().join("native-ui.json")
    }

    /// Starts the client over the layout `ui`, as after a clean end, with
    /// `args`.
    fn start(&self, ui: &Value, args: &[&str]) -> Started {
        let config = self.daemon.config_dir();
        std::fs::write(self.ui_file(), ui.to_string()).expect("seed native-ui.json");
        // A client killed before it was stable counts as a crashed start.
        let guard = config.join("start-guard.json");
        if guard.exists() {
            std::fs::remove_file(guard).expect("clear the start guard");
        }
        let log = config.join("logs").join("native.log");
        if log.exists() {
            std::fs::remove_file(&log).expect("clear the last start's log");
        }
        let child = Command::new(env!("CARGO_BIN_EXE_rustling-tulip-native"))
            .args(args)
            .envs(
                self.daemon
                    .envs()
                    .iter()
                    .map(|(key, value)| (*key, value.as_os_str())),
            )
            .env(
                daemon_client::isolation::REMOTE_FILES_DIR_VAR,
                self.daemon.dir().join("remote-files"),
            )
            .env_remove("RUSTLING_TULIP_OFFSCREEN_WINDOW")
            .env_remove("RUSTLING_TULIP_DRIVER")
            .env_remove("RUSTLING_TULIP_UPDATE_FEED")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("launch rustling-tulip-native");
        Started {
            client: Client(child),
            log,
            main_on_screen: false,
            popout_on_screen: false,
        }
    }

    /// Whether the layout file still holds the one-shot field.
    fn field_is_saved(&self) -> bool {
        let text = std::fs::read_to_string(self.ui_file()).expect("read native-ui.json");
        let ui: Value = serde_json::from_str(&text).expect("native-ui.json is JSON");
        ui.get("minimized_for_update").is_some()
    }
}

impl Started {
    /// Watches the client's windows until `done` says so of what is open.
    fn watch_until(&mut self, what: &str, mut done: impl FnMut(&[Seen]) -> bool) -> Vec<Seen> {
        let deadline = Instant::now() + HANG_GUARD;
        loop {
            let open = windows_of(self.client.0.id());
            for seen in open.iter().filter(|seen| !seen.iconic) {
                if seen.popout {
                    self.popout_on_screen = true;
                } else {
                    self.main_on_screen = true;
                }
            }
            if done(&open) {
                return open;
            }
            let ended = self.client.0.try_wait().expect("poll the client");
            assert!(
                ended.is_none(),
                "the client ended ({ended:?}) before {what}"
            );
            assert!(
                Instant::now() < deadline,
                "hung waiting for {what}: {open:?}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The main window, once it is open and the client has connected.
    fn main_window(&mut self) -> Seen {
        let log = self.log.clone();
        let open = self.watch_until("the connected main window", |open| {
            open.iter().any(|seen| !seen.popout)
                && std::fs::read_to_string(&log).is_ok_and(|text| text.contains(CONNECTED_LINE))
        });
        *open.iter().find(|seen| !seen.popout).expect("just seen")
    }

    /// The main window and the pop-out, once both are open.
    fn both_windows(&mut self) -> (Seen, Seen) {
        let open = self.watch_until("both windows", |open| {
            open.iter().any(|seen| seen.popout) && open.iter().any(|seen| !seen.popout)
        });
        let of = |popout| {
            *open
                .iter()
                .find(|seen| seen.popout == popout)
                .expect("seen")
        };
        (of(false), of(true))
    }

    /// Restores `hwnd` as its taskbar button does.
    fn restore(&mut self, hwnd: HWND) {
        // SAFETY: posts a show request to a live window of the client.
        let _ = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
        self.watch_until("the restored window", |open| {
            open.iter().any(|seen| seen.hwnd == hwnd && !seen.iconic)
        });
    }
}

/// `place` as a window's saved place.
fn saved(place: [i32; 4], maximized: bool) -> Value {
    let [x, y, width, height] = place;
    json!({
        "x": x, "y": y, "width": width, "height": height,
        "maximized": maximized, "frame": true,
    })
}

/// The window rect of a window saved at `place`, on the monitor `hwnd` is
/// on: the place is its visible frame, inside invisible resize borders.
fn window_rect_of(place: [i32; 4], hwnd: HWND) -> [i32; 4] {
    // SAFETY: plain queries on a live window's handle.
    let (dpi, border) = unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let border = GetSystemMetricsForDpi(SM_CXFRAME, dpi)
            + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
        (i32::try_from(dpi).expect("a small dpi"), border - 1)
    };
    let [x, y, width, height] = place.map(|side| side * dpi / 96);
    [x - border, y, x + width + border, y + height + border]
}

/// The window rect of `hwnd`, whether it is maximized, and the rect it has
/// when it is neither that nor minimized.
fn read_place(hwnd: HWND) -> ([i32; 4], bool, [i32; 4]) {
    let mut rect = RECT::default();
    let mut placement = WINDOWPLACEMENT {
        length: u32::try_from(size_of::<WINDOWPLACEMENT>()).expect("a small struct"),
        ..Default::default()
    };
    // SAFETY: plain queries on a live window, writing only the locals.
    let maximized = unsafe {
        GetWindowRect(hwnd, &raw mut rect).expect("the window's rect");
        GetWindowPlacement(hwnd, &raw mut placement).expect("the window's placement");
        IsZoomed(hwnd).as_bool()
    };
    let sides = |rect: RECT| [rect.left, rect.top, rect.right, rect.bottom];
    (sides(rect), maximized, sides(placement.rcNormalPosition))
}

/// Whether `upper` is among the windows above `lower`.
fn is_above(upper: HWND, lower: HWND) -> bool {
    // SAFETY: plain queries on window handles; one that has just closed ends
    // the walk with an error.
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

const UPDATED: [&str; 2] = ["--updated-from", "0.0.1"];

fn main_minimized(maximized: bool) -> Value {
    json!({
        "window": saved(MAIN_PLACE, maximized),
        "minimized_for_update": { "main": true, "popouts": [] },
    })
}

fn with_popout(minimized: bool) -> Value {
    let key = json!({ "kind": "tab", "tab_id": TAB });
    let popouts = if minimized {
        vec![key.clone()]
    } else {
        Vec::new()
    };
    json!({
        "window": saved(MAIN_PLACE, false),
        "popouts": [{ "key": key, "window": saved(POPOUT_PLACE, false) }],
        "minimized_for_update": { "main": false, "popouts": popouts },
    })
}

#[test]
#[ignore = "opens real windows: run through rt.ps1 native-smoke"]
fn a_minimized_client_comes_back_minimized_after_an_update() {
    let relaunch = Relaunch::new("relaunch-minimized");
    for maximized in [false, true] {
        let mut started = relaunch.start(&main_minimized(maximized), &UPDATED);
        let main = started.main_window();

        assert!(main.iconic, "maximized {maximized}: {main:?}");
        assert!(
            !started.main_on_screen,
            "maximized {maximized}: it showed first"
        );
        assert!(!relaunch.field_is_saved(), "maximized {maximized}");

        started.restore(main.hwnd);
        let (rect, zoomed, normal) = read_place(main.hwnd);
        let expected = window_rect_of(MAIN_PLACE, main.hwnd);
        assert_eq!(zoomed, maximized);
        assert_eq!(normal, expected, "maximized {maximized}");
        assert_eq!(rect == expected, !maximized, "{rect:?}");
    }
}

#[test]
#[ignore = "opens real windows: run through rt.ps1 native-smoke"]
fn a_start_without_an_update_opens_normally_and_clears_the_field() {
    let relaunch = Relaunch::new("relaunch-by-hand");
    let mut started = relaunch.start(&main_minimized(false), &[]);
    let main = started.main_window();

    assert!(!main.iconic, "{main:?}");
    assert!(!relaunch.field_is_saved());
    let (rect, zoomed, _) = read_place(main.hwnd);
    assert!(!zoomed);
    assert_eq!(rect, window_rect_of(MAIN_PLACE, main.hwnd));
}

#[test]
#[ignore = "opens real windows: run through rt.ps1 native-smoke"]
fn a_minimized_popout_comes_back_minimized_beside_a_showing_main_window() {
    let relaunch = Relaunch::new("relaunch-popout");
    let mut started = relaunch.start(&with_popout(true), &UPDATED);
    let (main, popout) = started.both_windows();

    assert!(popout.iconic, "{popout:?}");
    assert!(!started.popout_on_screen, "it showed first");
    assert!(!main.iconic, "{main:?}");
}

#[test]
#[ignore = "opens real windows: run through rt.ps1 native-smoke"]
fn a_showing_popout_comes_back_behind_the_main_window_every_time() {
    let relaunch = Relaunch::new("relaunch-behind");
    for start in 0..STARTS {
        let mut started = relaunch.start(&with_popout(false), &UPDATED);
        let (main, popout) = started.both_windows();
        assert!(!main.iconic && !popout.iconic, "start {start}");

        started.watch_until("the pop-out behind the main window", |_| {
            is_above(main.hwnd, popout.hwnd)
        });
    }
}
