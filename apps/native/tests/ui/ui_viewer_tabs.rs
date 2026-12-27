//! Viewer tab specs: the pill, an open the daemon answers in either
//! order, a refused open, the merge menu, undoing the close of a file that
//! is open again, and a target switch; and a follow tab's pill, body and
//! open.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use crate::support;

use gpui::{Modifiers, TestAppContext};
use protocol::{ClientMessage, DaemonMessage, FollowSource, TabEntry};
use rustling_tulip_native::target::HostKey;
use rustling_tulip_native::{ToastKind, VIEWER_OPEN_FAILED_TITLE, ViewerLoad, ViewerOrigin};
use serde_json::json;
use support::{Fixture, Harness, TestDir, session};

/// A file the daemon stores as an open viewer tab, in this platform's
/// spelling.
const PATH: &str = if cfg!(windows) {
    r"C:\notes\a.md"
} else {
    "/notes/a.md"
};

/// The path a spec types into the open dispatch, trimmed of the spaces and
/// the line break around it.
#[cfg(windows)]
const TYPED: &str = "  C:/notes/a.md \n";
#[cfg(not(windows))]
const TYPED: &str = "  /notes/a.md \n";

/// A viewer tab of `path`, which the daemon named `name`.
fn viewer_tab_named(id: &str, path: &str, name: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "content": { "kind": "viewer", "path": path },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("viewer tab fixture")
}

fn viewer_tab(id: &str, path: &str) -> TabEntry {
    viewer_tab_named(id, path, "a.md")
}

/// Session `s1` in pane `p1` of tab `t1`, and `tabs` after it.
fn with_tabs(tabs: &[TabEntry]) -> Fixture {
    let mut fixture = Fixture::single(session("s1").build());
    fixture.tabs.extend(tabs.iter().cloned());
    fixture
}

fn updated(tab: &TabEntry) -> DaemonMessage {
    DaemonMessage::TabUpdated { tab: tab.clone() }
}

fn opened(id: &str, tab_id: &str) -> DaemonMessage {
    DaemonMessage::ViewerTabOpened {
        id: id.to_owned(),
        tab_id: tab_id.to_owned(),
    }
}

/// The one `OpenViewerTab` the client sent: (id, path).
fn one_open(h: &mut Harness<'_>) -> (String, String) {
    let mut opens: Vec<(String, String)> = h
        .sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenViewerTab { id, path } => Some((id, path)),
            _ => None,
        })
        .collect();
    assert_eq!(opens.len(), 1, "one open: {opens:?}");
    opens.remove(0)
}

fn open_viewer(h: &mut Harness<'_>, path: &str, line: Option<u32>) -> (String, String) {
    let path = path.to_owned();
    h.root_update(move |root, _, _| root.open_viewer(&path, line));
    one_open(h)
}

fn active(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.active_tab_id().map(str::to_owned))
}

fn focused(h: &mut Harness<'_>, tab_id: &str) -> bool {
    let root = h.root.clone();
    h.cx.update(|window, cx| root.read(cx).viewer_tab_focused(tab_id, window))
}

/// The viewer tab's origin, load state, note and line target.
type Shown = (ViewerOrigin, ViewerLoad, Option<&'static str>, Option<u32>);

fn shown(h: &mut Harness<'_>, tab_id: &str) -> Option<Shown> {
    h.root(|root, _| {
        root.viewer_tab(tab_id)
            .map(|tab| (tab.origin(), tab.load(), tab.note(), tab.line_target()))
    })
}

/// Whether an element tagged `selector` was painted. A spec's window paints
/// a viewer tab's body once, so bounds kept from an earlier frame cannot
/// mislead here.
fn drawn(h: &mut Harness<'_>, selector: &'static str) -> bool {
    h.cx.run_until_parked_with_frame();
    h.cx.debug_bounds(selector).is_some()
}

fn ctrl_click(h: &mut Harness<'_>, selector: &str) {
    let at = h.center(selector);
    h.click(at, Modifiers::control());
}

#[gpui::test]
fn a_viewer_tab_shows_its_file_name_on_the_pill(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = dir.path().join("a.md");
    std::fs::write(&file, "# A\n").expect("write the viewed file");
    let fixture = with_tabs(&[viewer_tab_named("v1", &file.to_string_lossy(), "renamed")]);
    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("v1")).as_deref(),
        Some("a.md"),
        "the file name, with no glyph"
    );
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("t1")).as_deref(),
        Some("t1")
    );

    h.click_on("tab-v1");
    assert!(drawn(&mut h, "viewer-v1"), "the body names the file");
    assert!(
        !drawn(&mut h, "viewer-banner-v1"),
        "a file of this PC has no note"
    );
    assert_eq!(
        shown(&mut h, "v1"),
        Some((ViewerOrigin::Link, ViewerLoad::Loaded, None, None))
    );
}

#[gpui::test]
fn viewer_tab_opened_activates_and_focuses_the_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[]));
    h.sent();
    let (id, path) = open_viewer(&mut h, TYPED, Some(7));
    assert_eq!(id, "viewer-open-1");
    assert_eq!(path, PATH, "trimmed, absolute, with this OS's separators");

    h.send(opened(&id, "v1"));
    assert_eq!(
        active(&mut h).as_deref(),
        Some("t1"),
        "v1 is not listed yet"
    );
    h.send(updated(&viewer_tab("v1", PATH)));
    assert_eq!(active(&mut h).as_deref(), Some("v1"));
    assert!(focused(&mut h, "v1"), "the viewer tab takes the keyboard");
    assert_eq!(shown(&mut h, "v1").and_then(|shown| shown.3), Some(7));

    h.click_on("tab-t1");
    assert!(!focused(&mut h, "v1"));
    let (id, _) = open_viewer(&mut h, PATH, Some(30));
    h.send(opened(&id, "v1"));
    assert_eq!(
        active(&mut h).as_deref(),
        Some("v1"),
        "an open of a listed tab"
    );
    assert!(focused(&mut h, "v1"));
    assert_eq!(
        shown(&mut h, "v1").and_then(|shown| shown.3),
        Some(30),
        "the second open moves the line"
    );
}

#[gpui::test]
fn an_open_error_ends_the_wait_and_toasts(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[]));
    h.sent();
    let (id, _) = open_viewer(&mut h, PATH, None);
    h.send(DaemonMessage::Error {
        message: "open viewer tab failed: the path is empty".to_owned(),
        request_id: Some(id.clone()),
        code: None,
    });
    let toasts: Vec<(ToastKind, String, Option<String>)> = h.root(|root, _| {
        root.toasts()
            .iter()
            .map(|toast| (toast.kind, toast.title.clone(), toast.detail.clone()))
            .collect()
    });
    assert_eq!(
        toasts,
        [(
            ToastKind::Error,
            VIEWER_OPEN_FAILED_TITLE.to_owned(),
            Some("open viewer tab failed: the path is empty".to_owned())
        )]
    );
    h.send(updated(&viewer_tab("v1", PATH)));
    h.send(opened(&id, "v1"));
    assert_eq!(active(&mut h).as_deref(), Some("t1"), "the id is forgotten");
}

#[gpui::test]
fn a_viewer_tab_is_not_offered_for_merge(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[viewer_tab("v1", PATH)]));
    h.sent();
    ctrl_click(&mut h, "tab-t1");
    ctrl_click(&mut h, "tab-v1");

    h.right_click_on("tab-t1");
    assert!(
        h.root(|root, _| root.tab_menu_text())
            .contains(&"Viewer tabs can't be merged".to_owned())
    );
    h.click_on("tab-menu-merge-horizontal");
    assert!(
        !h.sent()
            .iter()
            .any(|msg| matches!(msg, ClientMessage::MergeTabs { .. })),
        "the rows are inert"
    );
    assert!(h.in_model("tab-menu"), "and the menu stays");
}

#[gpui::test]
fn undo_of_a_closed_viewer_tab_whose_path_is_open_focuses_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[viewer_tab("v1", PATH)]));
    h.click_on("tab-v1");
    h.sent();
    h.click_on("tab-close-v1");
    let sent = h.sent();
    assert!(
        matches!(sent.as_slice(), [ClientMessage::CloseTab { tab_id }] if tab_id == "v1"),
        "sent {sent:?}"
    );
    let id = h
        .root(|root, _| root.undo_entries().first().map(|entry| entry.id))
        .expect("an undo entry");

    h.send(DaemonMessage::TabRemoved {
        tab_id: "v1".to_owned(),
    });
    h.send(updated(&viewer_tab("v2", PATH)));
    h.sent();
    assert_eq!(active(&mut h).as_deref(), Some("t1"));

    h.click_on(&format!("undo-action-{id}"));
    let sent = h.sent();
    assert!(
        !sent.iter().any(|msg| matches!(
            msg,
            ClientMessage::RestoreTab { .. } | ClientMessage::RestoreTabSnapshot { .. }
        )),
        "no second tab of the same file: sent {sent:?}"
    );
    assert_eq!(active(&mut h).as_deref(), Some("v2"), "the open one shows");
    assert!(focused(&mut h, "v2"));
}

#[gpui::test]
fn undo_of_a_background_viewer_close_keeps_the_shown_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[viewer_tab("v1", PATH)]));
    assert_eq!(active(&mut h).as_deref(), Some("t1"));
    h.sent();
    h.click_on("tab-close-v1");
    let id = h
        .root(|root, _| root.undo_entries().first().map(|entry| entry.id))
        .expect("an undo entry");
    h.send(DaemonMessage::TabRemoved {
        tab_id: "v1".to_owned(),
    });
    h.send(updated(&viewer_tab("v2", PATH)));
    h.sent();

    h.click_on(&format!("undo-action-{id}"));
    let sent = h.sent();
    assert!(
        !sent.iter().any(|msg| matches!(
            msg,
            ClientMessage::RestoreTab { .. } | ClientMessage::RestoreTabSnapshot { .. }
        )),
        "the file is open already: sent {sent:?}"
    );
    assert_eq!(
        active(&mut h).as_deref(),
        Some("t1"),
        "the closed tab was not the one shown, so the shown tab stays"
    );
}

#[gpui::test]
fn a_viewer_tab_offers_no_rename(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[viewer_tab("v1", PATH)]));
    h.right_click_on("tab-t1");
    assert!(h.in_model("tab-menu-rename"), "a terminal tab renames");
    h.keys("escape");
    h.right_click_on("tab-v1");
    assert!(h.in_model("tab-menu"));
    assert!(
        !h.in_model("tab-menu-rename"),
        "a viewer tab's pill shows its file name, so a rename would show nothing"
    );
}

/// A file a session on another host writes, as that host's daemon names it.
const FOLLOWED: &str = "/work/logs/build.log";

/// A follow tab of [`FOLLOWED`] in session `s1` of `ssh:devbox`, which the
/// daemon named `name`.
fn follow_tab(id: &str, name: &str) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "content": {
            "kind": "follow",
            "source": { "kind": "file", "session_id": "s1", "path": FOLLOWED },
            "host": "ssh:devbox",
        },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("follow tab fixture")
}

#[gpui::test]
fn a_follow_tab_shows_its_file_name_on_the_pill_and_what_it_follows(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[]));
    h.send(updated(&follow_tab("f1", "renamed")));
    assert_eq!(
        h.root(|root, _| root.tab_pill_label("f1")).as_deref(),
        Some("build.log"),
        "the file name, as a viewer tab's pill"
    );

    h.click_on("tab-f1");
    assert!(drawn(&mut h, "follow-tab-f1"), "the body is drawn");
    assert_eq!(
        h.root(|root, _| root.follow_tab_note("f1")).as_deref(),
        Some("Waiting for build.log\u{2026}"),
        "the host is not connected yet"
    );
}

#[gpui::test]
fn opening_a_follow_of_a_remote_session_asks_this_pc_naming_the_host(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[]));
    h.sent();
    h.root_update(|root, _, _| {
        root.open_follow_tab(&HostKey::Remote("ssh:devbox".to_owned()), "s1", FOLLOWED);
    });
    let mut opens: Vec<(String, FollowSource, Option<String>)> = h
        .sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab {
                id, source, host, ..
            } => Some((id, source, host)),
            _ => None,
        })
        .collect();
    assert_eq!(opens.len(), 1, "one open, to This PC: {opens:?}");
    let (id, source, host) = opens.remove(0);
    assert_eq!(
        source,
        FollowSource::File {
            session_id: "s1".to_owned(),
            path: FOLLOWED.to_owned(),
        }
    );
    assert_eq!(
        host.as_deref(),
        Some("ssh:devbox"),
        "it names the session's host"
    );

    h.send(updated(&follow_tab("f1", "build.log")));
    h.send(DaemonMessage::FollowTabOpened {
        id,
        tab_id: "f1".to_owned(),
    });
    assert_eq!(
        active(&mut h).as_deref(),
        Some("f1"),
        "the opened tab is shown"
    );
}

/// The one `OpenFollowTab` the client sent, after asking for a follow of
/// [`FOLLOWED`]: its id.
fn open_follow(h: &mut Harness<'_>) -> String {
    h.sent();
    h.root_update(|root, _, _| {
        root.open_follow_tab(&HostKey::Remote("ssh:devbox".to_owned()), "s1", FOLLOWED);
    });
    let mut ids: Vec<String> = h
        .sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab { id, .. } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 1, "one open: {ids:?}");
    ids.remove(0)
}

#[gpui::test]
fn opening_a_new_follow_tab_shows_it_when_its_reply_comes_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &with_tabs(&[]));
    let id = open_follow(&mut h);
    h.send(DaemonMessage::FollowTabOpened {
        id,
        tab_id: "f1".to_owned(),
    });
    assert_eq!(
        active(&mut h).as_deref(),
        Some("t1"),
        "f1 is not listed yet"
    );
    h.send(updated(&follow_tab("f1", "build.log")));
    assert_eq!(
        active(&mut h).as_deref(),
        Some("f1"),
        "the tab is shown once it is listed"
    );

    h.click_on("tab-t1");
    h.send(updated(&follow_tab("f1", "build.log")));
    assert_eq!(
        active(&mut h).as_deref(),
        Some("t1"),
        "the open activated its tab once"
    );
}
