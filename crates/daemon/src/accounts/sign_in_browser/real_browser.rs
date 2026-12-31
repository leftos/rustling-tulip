//! A proof with the browsers this PC has: a profile started, closed as a user
//! closes it and started again still holds its cookies, and another does not.
//!
//! It touches only processes whose command line names its own scratch folder.
use super::*;
use crate::server::test_support::ScratchDir;
use std::collections::HashSet;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::BOOL;

/// How long a browser may take for one step before the test fails as hung.
const HANG: Duration = Duration::from_secs(180);

/// The pause between two reads of the process table.
const LOOK: Duration = Duration::from_millis(250);

const COOKIE: &str = "rt_probe=kept";

/// One request for a page: its path and its `Cookie` header.
#[derive(Debug)]
struct Asked {
    path: String,
    cookie: Option<String>,
}

/// A loopback server whose every page sets [`COOKIE`] for a day and then asks
/// for `/loaded`: that request says the browser has taken the page's cookie.
fn serve_pages() -> (String, mpsc::Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port can be bound");
    let origin = format!(
        "http://{}",
        listener.local_addr().expect("the listener has an address")
    );
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().filter_map(Result::ok) {
            let tx = tx.clone();
            // A browser opens connections it may never use.
            std::thread::spawn(move || answer(&stream, &tx));
        }
    });
    (origin, rx)
}

fn answer(stream: &TcpStream, tx: &mpsc::Sender<Asked>) {
    let mut lines = BufReader::new(stream).lines().map_while(Result::ok);
    let Some(path) = lines
        .next()
        .and_then(|line| line.split(' ').nth(1).map(str::to_owned))
    else {
        return;
    };
    let cookie = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("cookie")
                .then(|| value.trim().to_owned())
        })
        .last();
    let body = "<!doctype html><title>probe</title><script>fetch('/loaded')</script>";
    let mut out = stream;
    let _ = write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Set-Cookie: {COOKIE}; Max-Age=86400; Path=/\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = tx.send(Asked { path, cookie });
}

/// The next request for `path`, skipping others (an icon, an earlier page).
fn asked_for(requests: &mpsc::Receiver<Asked>, path: &str) -> Asked {
    let deadline = Instant::now() + HANG;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let asked = requests
            .recv_timeout(left)
            .unwrap_or_else(|_| unreachable!("hung: no request for {path} came"));
        if asked.path == path {
            return asked;
        }
    }
}

/// The processes whose command line names `folder`.
fn processes_of(folder: &Path) -> HashSet<u32> {
    let mut sys = System::new();
    refresh(&mut sys);
    named(&sys, folder).map(|(pid, _)| pid).collect()
}

fn refresh(sys: &mut System) {
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::new().with_cmd(UpdateKind::Always),
    );
}

fn named<'a>(
    sys: &'a System,
    folder: &'a Path,
) -> impl Iterator<Item = (u32, &'a sysinfo::Process)> {
    let folder = folder.to_string_lossy().to_lowercase();
    sys.processes().iter().filter_map(move |(pid, process)| {
        process
            .cmd()
            .iter()
            .any(|arg| arg.to_string_lossy().to_lowercase().contains(&folder))
            .then_some((pid.as_u32(), process))
    })
}

/// Collects the visible top-level windows' handles and process ids.
unsafe extern "system" fn collect_window(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` is the pointer `close_windows_of` passes to
    // `EnumWindows`, which calls this only while that vector lives.
    let found = unsafe { &mut *(found.0 as *mut Vec<(HWND, u32)>) };
    let mut pid = 0_u32;
    // SAFETY: `window` is the handle being enumerated and `pid` outlives the
    // call.
    let visible = unsafe {
        GetWindowThreadProcessId(window, Some(&raw mut pid));
        IsWindowVisible(window).as_bool()
    };
    if visible {
        found.push((window, pid));
    }
    true.into()
}

/// Ask every visible window of `pids` on this desktop to close, as its close
/// button does.
fn close_windows_of(pids: &HashSet<u32>) {
    let mut found: Vec<(HWND, u32)> = Vec::new();
    // SAFETY: the callback matches `WNDENUMPROC`, and `found` outlives the
    // call, the only time the callback runs.
    let _ = unsafe { EnumWindows(Some(collect_window), LPARAM(&raw mut found as isize)) };
    for (window, _) in found.into_iter().filter(|(_, pid)| pids.contains(pid)) {
        // SAFETY: a post to a window handle; one gone meanwhile only fails.
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

/// Close the browser running on `folder` and wait until its processes end.
fn close_browser(folder: &Path) {
    let deadline = Instant::now() + HANG;
    loop {
        let pids = processes_of(folder);
        if pids.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "hung: the browser on {} did not end after its windows were closed",
            folder.display()
        );
        close_windows_of(&pids);
        std::thread::sleep(LOOK);
    }
}

/// Ends what still runs on the scratch folder when the test fails.
struct EndLeftovers(PathBuf);

impl Drop for EndLeftovers {
    fn drop(&mut self) {
        let mut sys = System::new();
        refresh(&mut sys);
        for (_, process) in named(&sys, &self.0) {
            process.kill();
        }
    }
}

/// Edge and Firefox, whichever this PC has.
fn installed() -> Vec<Browser> {
    let dirs =
        ["ProgramFiles(x86)", "ProgramFiles"].map(|name| std::env::var_os(name).map(PathBuf::from));
    let firefox = dirs
        .iter()
        .flatten()
        .map(|dir| dir.join("Mozilla Firefox").join("firefox.exe"))
        .find(|program| program.is_file())
        .and_then(Browser::at);
    pick_on_windows(None, dirs, Path::is_file)
        .into_iter()
        .chain(firefox)
        .collect()
}

#[test]
#[ignore = "starts the installed Edge and Firefox; run it on a hidden desktop"]
fn real_browsers_keep_their_profile() {
    let browsers = installed();
    assert!(!browsers.is_empty(), "this PC has neither Edge nor Firefox");
    for browser in browsers {
        let name = &browser.stem;
        let scratch = ScratchDir::new(&format!("real-browser-{name}"));
        let _end = EndLeftovers(scratch.path().to_owned());
        let (origin, requests) = serve_pages();
        let folder = |id: &str, fresh: bool| ProfileFolder {
            id: id.to_owned(),
            path: scratch.path().join(id),
            fresh,
        };
        let visit = |folder: &ProfileFolder, page: &str| {
            std::fs::create_dir_all(&folder.path).expect("the profile folder is made");
            start_browser(&browser, folder, &format!("{origin}{page}"))
                .expect("the browser starts");
            let asked = asked_for(&requests, page);
            asked_for(&requests, "/loaded");
            close_browser(&folder.path);
            asked.cookie
        };

        assert_eq!(visit(&folder("one", true), "/first"), None, "{name}");
        assert_eq!(
            visit(&folder("one", false), "/second").as_deref(),
            Some(COOKIE),
            "{name}: the same profile still holds its cookie"
        );
        assert_eq!(
            visit(&folder("two", true), "/third"),
            None,
            "{name}: another profile holds none"
        );
    }
}
