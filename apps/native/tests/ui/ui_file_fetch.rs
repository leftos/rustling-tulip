//! Remote file fetch specs: for a repo of a remote host held beside This
//! PC the client asks that host's daemon for a file, saves its chunks into the host's download folder on this PC,
//! opens the saved copy by the `:line` rule, and leaves no part file behind
//! when the fetch fails or the connection goes. The local daemon fetches
//! nothing.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a spec fails with the message of the precondition it lost"
)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use gpui::{Modifiers, TestAppContext};
use protocol::{ClientMessage, DaemonMessage, PathKind, SessionFolder, SessionSnapshot};
use rustling_tulip_native::LinkAction;
use rustling_tulip_native::file_fetch::FetchRequest;
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::{Connection, NetEvent, RootView};
use support::{
    Fixture, Harness, HostHandle, Opened, TestDir, remote_in_pane, repo, saved_remote, session,
};

const HOST: &str = "box.tail1234.ts.net";

/// A connection to `target` open on `port`, welcomed with the fake daemon's
/// features.
fn open_on(target: Target, port: u16) -> Connection {
    let mut conn = Connection::for_target(target);
    conn.on_connecting();
    conn.on_socket_open(port);
    conn.on_welcome(support::PROTOCOL, support::daemon_features(), None);
    conn
}

/// [`HOST`] as a target to open on.
fn remote_target() -> Target {
    Target::tailnet(HOST, None)
}

/// A request for `rel` in the repo `r1`'s worktree that opens externally,
/// as a link's Ctrl+click asks, since these specs pin the external route;
/// `ui_viewer` covers the viewer's.
fn request(rel: &str, line: Option<u32>, column: Option<u32>) -> FetchRequest {
    FetchRequest {
        host: HostKey::of(&remote_target()),
        repo_id: "r1".to_owned(),
        repo_name: "repo".to_owned(),
        worktree_path: Some("C:/wt/r1".to_owned()),
        rel_path: rel.to_owned(),
        host_path: false,
        line,
        column,
        open_when_done: true,
        action: LinkAction::DefaultApp,
    }
}

/// Every toast's title and detail, oldest first.
fn toasts(h: &mut Harness<'_>) -> Vec<(String, Option<String>)> {
    h.root(|root, _| {
        root.toasts()
            .iter()
            .map(|toast| (toast.title.clone(), toast.detail.clone()))
            .collect()
    })
}

/// The files and folders directly in `dir`, by name; none when it is missing.
fn names_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| {
            entry
                .expect("read a folder entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// The window on This PC with `target` held beside it, that host's daemon
/// listing the repo `r1` and a session on its worktree; the downloads go
/// under `dir`, and the download root is returned.
fn on_host<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    target: &Target,
) -> (Harness<'a>, PathBuf) {
    on_host_with(cx, dir, target, &[])
}

/// [`on_host`], the host's daemon welcoming with the fake daemon's
/// features and `extra`.
fn on_host_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    target: &Target,
    extra: &[&str],
) -> (Harness<'a>, PathBuf) {
    let mut h = Harness::with(cx, dir, &Fixture::default());
    let mut host = h.host(target);
    host.connect_with_features(extra);
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/repos/repo")],
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![session("s1").worktree("r1").build()],
    });
    host.sent();
    let root = dir.path().join("remote-files");
    let set = root.clone();
    h.root_update(move |view, _, _| view.set_remote_files_root(set));
    h.sent();
    (h, root)
}

/// [`on_host`] on the remote host [`HOST`].
fn on_remote<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, PathBuf) {
    on_host(cx, dir, &remote_target())
}

/// The remote host [`HOST`], as a spec drives its fake daemon.
fn remote<'h, 'a>(h: &'h mut Harness<'a>) -> HostHandle<'h, 'a> {
    h.host(&remote_target())
}

/// Reports [`HOST`]'s connection lost.
fn lose(h: &mut Harness<'_>) {
    remote(h).event(NetEvent::State(Connection::for_target(remote_target())));
}

/// Starts fetching `request`; returns the id the `FetchFile` it sent carries.
fn start(h: &mut Harness<'_>, request: FetchRequest) -> String {
    start_on(h, &remote_target(), request)
}

/// [`start`] on the host `target`.
fn start_on(h: &mut Harness<'_>, target: &Target, mut request: FetchRequest) -> String {
    request.host = HostKey::of(target);
    let rel = request.rel_path.clone();
    let returned = h
        .root_update(move |view, _, cx| view.fetch_remote_file(request, cx))
        .expect("a fetch on a remote host starts");
    let sent = h.host(target).sent();
    let [
        ClientMessage::FetchFile {
            id,
            repo_id,
            worktree_path,
            path,
        },
    ] = sent.as_slice()
    else {
        panic!("one FetchFile is sent, got {sent:?}");
    };
    assert_eq!(id, &returned);
    assert_eq!(repo_id, "r1");
    assert_eq!(worktree_path.as_deref(), Some("C:/wt/r1"));
    assert_eq!(path, &rel);
    id.clone()
}

fn chunk(id: &str, seq: u64, data: &[u8]) -> DaemonMessage {
    DaemonMessage::FileChunk {
        id: id.to_owned(),
        seq,
        data_b64: base64::engine::general_purpose::STANDARD.encode(data),
    }
}

fn started(id: &str, size: u64) -> DaemonMessage {
    DaemonMessage::FileFetchStarted {
        id: id.to_owned(),
        resolved_path: r"\\?\C:\repos\repo\src\file".to_owned(),
        size,
    }
}

/// Streams `first` then `second` as the daemon would, ending with
/// `FileFetchDone`.
fn stream(h: &mut Harness<'_>, id: &str, first: &[u8], second: &[u8]) {
    stream_on(h, &remote_target(), id, first, second);
}

/// [`stream`] from the host `target`.
fn stream_on(h: &mut Harness<'_>, target: &Target, id: &str, first: &[u8], second: &[u8]) {
    let size = u64::try_from(first.len() + second.len()).expect("a small file");
    let mut host = h.host(target);
    host.send(started(id, size));
    host.send(chunk(id, 0, first));
    host.send(chunk(id, 1, second));
    host.send(DaemonMessage::FileFetchDone { id: id.to_owned() });
}

#[gpui::test]
fn a_fetched_file_with_a_line_opens_in_vscode(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("src/main.rs", Some(12), Some(3)));
    assert!(
        toasts(&mut h).contains(&(format!("Fetching main.rs from {HOST}"), None)),
        "the fetch says it started: {:?}",
        toasts(&mut h)
    );
    stream(&mut h, &id, b"fn main() {\n", b"}\n");

    let saved = root.join(HOST).join("repo").join("src").join("main.rs");
    assert_eq!(
        fs::read(&saved).expect("the file is saved"),
        b"fn main() {\n}\n"
    );
    assert_eq!(names_in(saved.parent().expect("a parent")), ["main.rs"]);
    assert_eq!(
        h.opened(),
        vec![Opened::VsCode {
            path: saved,
            line: 12,
            column: 3
        }]
    );
}

#[gpui::test]
fn a_file_fetched_from_an_ssh_host_lands_under_its_folder(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ssh = Target::parse_ssh("Me@DevBox:2222", None).expect("an SSH host");
    let (mut h, root) = on_host(cx, &dir, &ssh);

    let id = start_on(&mut h, &ssh, request("src/main.rs", Some(1), None));
    stream_on(&mut h, &ssh, &id, b"fn main() {\n", b"}\n");

    let saved = root
        .join("ssh-me@devbox_2222")
        .join("repo")
        .join("src")
        .join("main.rs");
    assert_eq!(
        fs::read(&saved).expect("the file is saved under the SSH host's folder"),
        b"fn main() {\n}\n"
    );
    assert_eq!(names_in(&root), ["ssh-me@devbox_2222"]);
}

#[gpui::test]
fn an_ssh_hosts_fetch_toasts_name_the_host_as_typed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let ssh = Target::parse_ssh("builder@Leftos-Buildbox", None).expect("an SSH host");
    let (mut h, root) = on_host_with(cx, &dir, &ssh, &[protocol::FEATURE_FOLDER_FETCH]);

    let id = start_on(&mut h, &ssh, request("src/main.rs", Some(1), None));
    assert!(
        toasts(&mut h).contains(&(
            "Fetching main.rs from builder@Leftos-Buildbox".to_owned(),
            None
        )),
        "the Fetching toast names the host as typed: {:?}",
        toasts(&mut h)
    );
    stream_on(&mut h, &ssh, &id, b"fn main() {\n", b"}\n");

    assert!(
        toasts(&mut h).contains(&(
            "Fetched main.rs".to_owned(),
            Some("from builder@Leftos-Buildbox".to_owned())
        )),
        "the Fetched toast names the host as typed: {:?}",
        toasts(&mut h)
    );
    assert_eq!(
        names_in(&root),
        ["ssh-builder@leftos-buildbox"],
        "the file still lands under the host's folder"
    );
}

#[gpui::test]
fn a_fetched_file_without_a_line_opens_in_its_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("docs/notes.txt", None, None));
    stream(&mut h, &id, b"first half, ", b"second half");

    let saved = root.join(HOST).join("repo").join("docs").join("notes.txt");
    assert_eq!(
        fs::read(&saved).expect("the file is saved"),
        b"first half, second half"
    );
    assert_eq!(h.opened(), vec![Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn a_daemon_error_leaves_no_part_file(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("src/a.txt", None, None));
    remote(&mut h).send(started(&id, 10));
    remote(&mut h).send(chunk(&id, 0, b"half"));
    remote(&mut h).send(DaemonMessage::FileFetchError {
        id: id.clone(),
        error: "reading the file: access denied".to_owned(),
    });

    let folder = root.join(HOST).join("repo").join("src");
    assert!(
        names_in(&folder).is_empty(),
        "no part file is left: {:?}",
        names_in(&folder)
    );
    let shown = toasts(&mut h);
    assert!(
        shown
            .iter()
            .any(|(title, detail)| title == "Couldn't fetch a.txt"
                && detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("access denied"))),
        "the failure shows the daemon's error: {shown:?}"
    );
    assert!(h.opened().is_empty(), "nothing opens");
}

#[gpui::test]
fn a_lost_connection_deletes_the_part_file(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("src/a.txt", None, None));
    remote(&mut h).send(started(&id, 10));
    remote(&mut h).send(chunk(&id, 0, b"half"));
    let folder = root.join(HOST).join("repo").join("src");
    assert_eq!(
        names_in(&folder).len(),
        1,
        "the part file is written while the fetch runs"
    );

    lose(&mut h);

    assert!(
        names_in(&folder).is_empty(),
        "the part file is deleted: {:?}",
        names_in(&folder)
    );
    assert!(
        toasts(&mut h)
            .iter()
            .any(|(title, _)| title == "Couldn't fetch a.txt"),
        "the fetch ends with a failure toast: {:?}",
        toasts(&mut h)
    );
    assert!(h.opened().is_empty(), "nothing opens");
}

#[gpui::test]
fn a_file_already_fetching_is_not_fetched_twice(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("src/a.txt", None, None));
    let again =
        h.root_update(|view, _, cx| view.fetch_remote_file(request("src/a.txt", None, None), cx));

    assert_eq!(again, None, "the second fetch does not start");
    assert!(remote(&mut h).sent().is_empty(), "nothing more is sent");
    assert!(
        toasts(&mut h).contains(&("Already fetching a.txt".to_owned(), None)),
        "a toast says so: {:?}",
        toasts(&mut h)
    );

    stream(&mut h, &id, b"ab", b"cd");
    let saved = root.join(HOST).join("repo").join("src").join("a.txt");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"abcd");
    start(&mut h, request("src/a.txt", None, None));
}

/// Clicks the run confirm's button `selector`.
fn press(h: &mut Harness<'_>, selector: &str) {
    let at = h.bounds(selector).center();
    h.click(at, Modifiers::none());
}

#[gpui::test]
fn a_fetched_script_asks_first_then_runs(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("tools/run.bat", None, None));
    stream(&mut h, &id, b"@echo ", b"off\r\n");

    let saved = root.join(HOST).join("repo").join("tools").join("run.bat");
    assert_eq!(h.opened(), [], "nothing runs before the answer");
    assert!(h.run_confirm().is_some(), "the run confirm asks first");
    press(&mut h, "run-confirm-run");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn a_fetched_file_falls_back_when_vscode_is_missing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);
    h.fail_vscode_opens();

    let id = start(&mut h, request("src/main.rs", Some(4), None));
    stream(&mut h, &id, b"fn ", b"main() {}\n");

    let saved = root.join(HOST).join("repo").join("src").join("main.rs");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn a_disconnect_after_done_lets_the_file_save_and_open(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("docs/notes.txt", None, None));
    remote(&mut h).send(started(&id, 4));
    remote(&mut h).send(chunk(&id, 0, b"done"));
    remote(&mut h).events_together(vec![
        NetEvent::Message(Box::new(DaemonMessage::FileFetchDone { id: id.clone() })),
        NetEvent::State(Connection::for_target(remote_target())),
    ]);

    let saved = root.join(HOST).join("repo").join("docs").join("notes.txt");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"done");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
    assert!(
        !toasts(&mut h)
            .iter()
            .any(|(title, _)| title.starts_with("Couldn't fetch")),
        "no failure is reported: {:?}",
        toasts(&mut h)
    );
}

/// The member worktree of `session("s1").worktree("r1")`.
const WORKTREE: &str = "C:/wt/x";

/// The `FetchFile`s sent to [`HOST`] since the last look, as `(id,
/// worktree, path)`; every one names the repo `r1`.
fn fetches_sent(h: &mut Harness<'_>) -> Vec<(String, Option<String>, String)> {
    fetches_on(h, &remote_target())
}

/// [`fetches_sent`] on the host `target`.
fn fetches_on(h: &mut Harness<'_>, target: &Target) -> Vec<(String, Option<String>, String)> {
    h.host(target)
        .sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::FetchFile {
                id,
                repo_id,
                worktree_path,
                path,
            } => {
                assert_eq!(repo_id, "r1");
                Some((id, worktree_path, path))
            }
            _ => None,
        })
        .collect()
}

fn missing(id: &str, rel: &str) -> DaemonMessage {
    DaemonMessage::FileFetchError {
        id: id.to_owned(),
        error: format!("path \"{rel}\" does not exist under {WORKTREE}"),
    }
}

/// How many toasts are titled `title`.
fn titled(h: &mut Harness<'_>, title: &str) -> usize {
    toasts(h).iter().filter(|(t, _)| t == title).count()
}

/// `s` in pane `p2` beside This PC's `a1`, on the saved host [`HOST`]
/// listing the repo `r1`, `p2` focused, its downloads under `dir`; returns
/// the download root.
fn linked_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    s: SessionSnapshot,
) -> (Harness<'a>, PathBuf) {
    let ui = serde_json::json!({});
    let mut h = remote_in_pane(cx, dir, &ui, &["r1"], s);
    let root = dir.path().join("remote-files");
    let set = root.clone();
    h.root_update(move |view, _, _| view.set_remote_files_root(set));
    h.sent();
    (h, root)
}

/// [`linked_with`] a session on the worktree [`WORKTREE`] of the repo `r1`.
fn linked<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, PathBuf) {
    linked_with(cx, dir, session("s1").worktree("r1").build())
}

/// Writes `text` to `s1`'s pane `p2` and Ctrl+clicks column `col` of its
/// first row.
fn click_link(h: &mut Harness<'_>, text: &str, col: usize) {
    h.host(&saved_remote()).pty("s1", text.as_bytes());
    click_again(h, col);
}

/// Ctrl+clicks column `col` of `p2`'s first row.
fn click_again(h: &mut Harness<'_>, col: usize) {
    let on = h.cell_center("p2", col, 0);
    h.pick_link(on);
}

/// The one `FetchFile` sent to the saved [`HOST`] since the last look,
/// checked to read `path` in [`WORKTREE`]; returns its id.
fn one_fetch(h: &mut Harness<'_>, path: &str) -> String {
    let sent = fetches_on(h, &saved_remote());
    let [(id, worktree, sent_path)] = sent.as_slice() else {
        panic!("one FetchFile is sent, got {sent:?}");
    };
    assert_eq!(worktree.as_deref(), Some(WORKTREE));
    assert_eq!(sent_path, path);
    id.clone()
}

/// A shell in `C:/wt/x/sub` on the member worktree [`WORKTREE`], so a
/// relative link reads under `sub` first, then under the worktree.
fn shell_in_worktree() -> SessionSnapshot {
    session("s1").shell("C:/wt/x/sub").worktree("r1").build()
}

#[gpui::test]
fn a_download_root_path_in_a_remote_pane_is_fetched_not_run(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked(cx, &dir);
    let file = root.join(HOST).join("repo").join("run.bat");
    fs::create_dir_all(file.parent().expect("a parent")).expect("make the folder");
    fs::write(&file, "@echo off\r\n").expect("write the file");

    click_link(&mut h, &format!("see {}", file.display()), 6);

    assert_eq!(
        h.opened(),
        [],
        "a path's place does not make it a fetched file"
    );
    assert!(h.run_confirm().is_none(), "nothing asks to run it");
    assert!(
        fetches_on(&mut h, &saved_remote()).is_empty(),
        "nothing is asked of the host"
    );
    assert_eq!(
        toasts(&mut h),
        [(
            "Couldn't fetch run.bat".to_owned(),
            Some("Not inside a repo or worktree of this session.".to_owned())
        )],
        "the fetch refuses a path outside the session's roots"
    );
}

#[gpui::test]
fn a_link_fetch_tries_the_next_reading_after_a_missing_file(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked_with(cx, &dir, shell_in_worktree());

    click_link(&mut h, "wrote docs/notes.md", 9);
    let first = one_fetch(&mut h, "sub/docs/notes.md");
    h.host(&saved_remote())
        .send(missing(&first, "sub/docs/notes.md"));
    let second = one_fetch(&mut h, "docs/notes.md");
    assert!(
        !toasts(&mut h)
            .iter()
            .any(|(title, _)| title.starts_with("Couldn't")),
        "a missed reading is not a failure: {:?}",
        toasts(&mut h)
    );
    stream_on(&mut h, &saved_remote(), &second, b"# Notes", b"\n");

    let saved = root.join(HOST).join("r1").join("docs").join("notes.md");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"# Notes\n");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
    assert_eq!(
        titled(&mut h, &format!("Fetching notes.md from {HOST}")),
        1,
        "one toast says the link is fetching: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn a_remote_file_name_with_spaces_is_fetched_after_its_split_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked(cx, &dir);

    click_link(&mut h, r"see C:\wt\x\docs\My Notes.txt now", 4);
    let first = one_fetch(&mut h, "docs/My");
    h.host(&saved_remote()).send(missing(&first, "docs/My"));
    let second = one_fetch(&mut h, "docs/My Notes.txt now");
    h.host(&saved_remote())
        .send(missing(&second, "docs/My Notes.txt now"));
    let third = one_fetch(&mut h, "docs/My Notes.txt");
    stream_on(&mut h, &saved_remote(), &third, b"notes", b"\n");

    let saved = root.join(HOST).join("r1").join("docs").join("My Notes.txt");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn a_link_fetch_with_a_line_opens_in_vscode_at_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked(cx, &dir);

    click_link(&mut h, r"at C:\wt\x\src\main.rs:12:3 here", 6);
    let id = one_fetch(&mut h, "src/main.rs");
    stream_on(&mut h, &saved_remote(), &id, b"fn main() {\n", b"}\n");

    let saved = root.join(HOST).join("r1").join("src").join("main.rs");
    assert_eq!(
        h.opened(),
        [Opened::VsCode {
            path: saved,
            line: 12,
            column: 3
        }]
    );
}

#[gpui::test]
fn a_link_without_a_line_opens_in_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked(cx, &dir);

    click_link(&mut h, "see C:/wt/x/docs/notes.txt", 6);
    let id = one_fetch(&mut h, "docs/notes.txt");
    stream_on(&mut h, &saved_remote(), &id, b"first, ", b"second");

    let saved = root.join(HOST).join("r1").join("docs").join("notes.txt");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn the_folder_entry_on_a_remote_path_reveals_the_fetched_copy(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked(cx, &dir);

    h.host(&saved_remote())
        .pty("s1", b"see C:/wt/x/docs/notes.txt");
    let on = h.cell_center("p2", 6, 0);
    h.click(
        on,
        Modifiers {
            shift: true,
            ..support::secondary_key()
        },
    );
    h.click_on("link-menu-folder");
    let id = one_fetch(&mut h, "docs/notes.txt");
    stream_on(&mut h, &saved_remote(), &id, b"first, ", b"second");

    let saved = root.join(HOST).join("r1").join("docs").join("notes.txt");
    assert_eq!(h.opened(), [Opened::Reveal(saved)]);
}

#[gpui::test]
fn every_reading_missing_shows_one_toast(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = linked_with(cx, &dir, shell_in_worktree());

    click_link(&mut h, "wrote docs/notes.md", 9);
    let first = one_fetch(&mut h, "sub/docs/notes.md");
    h.host(&saved_remote())
        .send(missing(&first, "sub/docs/notes.md"));
    let second = one_fetch(&mut h, "docs/notes.md");
    h.host(&saved_remote())
        .send(missing(&second, "docs/notes.md"));

    assert!(
        fetches_on(&mut h, &saved_remote()).is_empty(),
        "no reading is left to try"
    );
    let failures: Vec<(String, Option<String>)> = toasts(&mut h)
        .into_iter()
        .filter(|(title, _)| title.starts_with("Couldn't"))
        .collect();
    assert_eq!(
        failures,
        [(
            "Couldn't fetch notes.md".to_owned(),
            Some(format!(
                "path \"docs/notes.md\" does not exist under {WORKTREE}"
            ))
        )],
        "one toast names the last reading's error"
    );
    assert_eq!(
        toasts(&mut h).len(),
        1,
        "only the error shows: {:?}",
        toasts(&mut h)
    );
    assert_eq!(
        titled(&mut h, &format!("Fetching notes.md from {HOST}")),
        0,
        "the failed fetch's toast is gone"
    );
    assert!(h.opened().is_empty(), "nothing opens");
    assert!(names_in(&root).is_empty(), "nothing is written");
}

#[gpui::test]
fn a_path_outside_every_root_toasts_without_sending(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = linked(cx, &dir);

    click_link(&mut h, r"see D:\elsewhere\a.rs", 6);

    assert!(
        fetches_on(&mut h, &saved_remote()).is_empty(),
        "nothing is asked of the host"
    );
    assert_eq!(
        toasts(&mut h),
        [(
            "Couldn't fetch a.rs".to_owned(),
            Some("Not inside a repo or worktree of this session.".to_owned())
        )]
    );
    assert!(h.opened().is_empty(), "nothing opens");
}

/// The session folder naming `path` in the repo `repo`.
fn session_folder(repo: &str, path: &str) -> SessionFolder {
    SessionFolder {
        repo_id: repo.to_owned(),
        repo_name: repo.to_owned(),
        path: path.to_owned(),
    }
}

/// A host listing `features` beside the fake daemon's own, its session `s` in
/// pane `p2` beside This PC's `a1`; returns the harness and the download
/// root.
fn asking_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    s: SessionSnapshot,
    features: &[&str],
) -> (Harness<'a>, PathBuf) {
    let ui = serde_json::json!({});
    let mut h = support::remote_in_pane_with_features(cx, dir, &ui, &["r1"], s, features);
    let root = dir.path().join("remote-files");
    let set = root.clone();
    h.root_update(move |view, _, _| view.set_remote_files_root(set));
    h.sent();
    (h, root)
}

/// [`asking_with`] a host that sends folders and lists a session's folders.
fn asking<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    s: SessionSnapshot,
) -> (Harness<'a>, PathBuf) {
    asking_with(
        cx,
        dir,
        s,
        &[
            protocol::FEATURE_FOLDER_FETCH,
            protocol::FEATURE_SESSION_FOLDERS,
        ],
    )
}

/// The `ListSessionFolders` asks in `sent`, as `(id, session)`.
fn asks_in(sent: &[ClientMessage]) -> Vec<(&str, &str)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::ListSessionFolders { id, session_id } => {
                Some((id.as_str(), session_id.as_str()))
            }
            _ => None,
        })
        .collect()
}

/// The `StatPath`s in `sent`, as `(worktree, path)`.
fn stats_in(sent: &[ClientMessage]) -> Vec<(Option<&str>, &str)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::StatPath {
                worktree_path,
                path,
                ..
            } => Some((worktree_path.as_deref(), path.as_str())),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_link_inside_own_roots_asks_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, "see C:/wt/x/docs/notes.txt", 6);

    let sent = h.host(&saved_remote()).sent();
    assert!(asks_in(&sent).is_empty(), "no ask is made: {sent:?}");
    assert_eq!(
        stats_in(&sent),
        [(Some(WORKTREE), "docs/notes.txt")],
        "the link's own root is read at once"
    );
}

#[gpui::test]
fn a_link_in_a_sibling_worktree_is_fetched_after_asking(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see C:\wt\s\r1\docs\notes.md", 6);

    let sent = h.host(&saved_remote()).sent();
    let asks = asks_in(&sent);
    assert_eq!(asks.len(), 1, "the host is asked once: {sent:?}");
    assert_eq!(asks[0].1, "s1", "the ask names the pane's session");
    assert!(
        stats_in(&sent).is_empty(),
        "nothing is read before the host answers"
    );
    assert_eq!(
        toasts(&mut h),
        [(format!("Fetching notes.md from {HOST}"), None)],
        "the fetch's toast shows while the host is asked"
    );

    let id = asks[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![
            session_folder("r1", "C:/wt/x"),
            session_folder("r1", "C:/wt/s/r1"),
        ],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        stats_in(&sent),
        [(Some("C:/wt/s/r1"), "docs/notes.md")],
        "the sibling worktree the host lists is read"
    );
}

#[gpui::test]
fn a_relative_link_from_a_sibling_cwd_asks_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(
        cx,
        &dir,
        session("s1").shell("C:/wt/s").worktree("r1").build(),
    );

    click_link(&mut h, "wrote docs/notes.md", 9);

    let sent = h.host(&saved_remote()).sent();
    let asks = asks_in(&sent);
    assert_eq!(asks.len(), 1, "the host is asked: {sent:?}");
    assert!(
        stats_in(&sent).is_empty(),
        "nothing is read before the host answers"
    );

    let id = asks[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![
            session_folder("r1", "C:/wt/x"),
            session_folder("r1", "C:/wt/s"),
        ],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        stats_in(&sent),
        [(Some("C:/wt/s"), "docs/notes.md")],
        "the cwd's reading is asked about first"
    );
}

#[gpui::test]
fn a_name_after_a_sibling_path_asks_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see C:\wt\s\r1\docs\notes.md b.md", 29);

    let sent = h.host(&saved_remote()).sent();
    let asks = asks_in(&sent);
    assert_eq!(asks.len(), 1, "the host is asked: {sent:?}");

    let id = asks[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![session_folder("r1", "C:/wt/s/r1")],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert_eq!(
        stats_in(&sent).first(),
        Some(&(Some("C:/wt/s/r1"), "docs/b.md")),
        "the name's joined reading comes first: {sent:?}"
    );
}

#[gpui::test]
fn a_relative_link_is_not_read_against_other_worktrees(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see D:\logs\run.log b.md", 20);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![
            session_folder("r1", "C:/wt/x"),
            session_folder("r1", "C:/repo"),
        ],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    let mut stat = None;
    for msg in &sent {
        if let ClientMessage::StatPath {
            id,
            worktree_path,
            path,
            ..
        } = msg
        {
            stat = Some((id.clone(), worktree_path.clone(), path.clone()));
        }
    }
    let (stat_id, worktree, path) = stat.expect("one StatPath is sent");
    assert_eq!(
        worktree.as_deref(),
        Some("C:/wt/x"),
        "the name joins the session's own root"
    );
    assert_eq!(path, "b.md");

    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: stat_id,
        kind: PathKind::Missing,
        size: 0,
        modified: None,
    });

    let sent = h.host(&saved_remote()).sent();
    let named: Vec<&str> = sent
        .iter()
        .filter_map(|msg| match msg {
            ClientMessage::StatPath { worktree_path, .. }
            | ClientMessage::FetchFile { worktree_path, .. } => worktree_path.as_deref(),
            _ => None,
        })
        .collect();
    assert!(
        !named.contains(&"C:/repo"),
        "no reading names another worktree: {sent:?}"
    );
}

#[gpui::test]
fn a_plain_ctrl_click_after_asking_opens_by_the_gesture(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see C:\wt\s\r1\docs\notes.md", 6);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![session_folder("r1", "C:/wt/s/r1")],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    let mut stat = None;
    for msg in &sent {
        if let ClientMessage::StatPath {
            id,
            worktree_path,
            path,
            ..
        } = msg
        {
            stat = Some((id.clone(), worktree_path.clone(), path.clone()));
        }
    }
    let (stat_id, worktree, path) = stat.expect("one StatPath is sent");
    assert_eq!(worktree.as_deref(), Some("C:/wt/s/r1"));
    assert_eq!(path, "docs/notes.md");
    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: stat_id,
        kind: PathKind::File,
        size: 0,
        modified: None,
    });

    let sent = h.host(&saved_remote()).sent();
    let mut fetch = None;
    for msg in &sent {
        if let ClientMessage::FetchFile {
            id,
            worktree_path,
            path,
            ..
        } = msg
        {
            fetch = Some((id.clone(), worktree_path.clone(), path.clone()));
        }
    }
    let (fetch_id, worktree, path) = fetch.expect("the file is fetched");
    assert_eq!(worktree.as_deref(), Some("C:/wt/s/r1"));
    assert_eq!(path, "docs/notes.md");
    stream_on(&mut h, &saved_remote(), &fetch_id, b"# Notes", b"\n");

    let saved = root.join(HOST).join("r1").join("docs").join("notes.md");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"# Notes\n");
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(saved)],
        "a plain Ctrl+click opens in the default app, not the viewer"
    );
    assert_eq!(
        titled(&mut h, "Fetched notes.md"),
        1,
        "{:?}",
        toasts(&mut h)
    );
    assert_eq!(
        toasts(&mut h).len(),
        1,
        "the ask's toast gave way to the fetch's: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn an_older_host_keeps_the_not_inside_toast(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking_with(
        cx,
        &dir,
        session("s1").worktree("r1").build(),
        &[protocol::FEATURE_FOLDER_FETCH],
    );

    click_link(&mut h, r"see C:\wt\s\r1\docs\notes.md", 6);

    let sent = h.host(&saved_remote()).sent();
    assert!(asks_in(&sent).is_empty(), "an older host is not asked");
    assert!(stats_in(&sent).is_empty(), "nothing is read");
    assert_eq!(
        toasts(&mut h),
        [(
            "Couldn't fetch notes.md".to_owned(),
            Some("Not inside a repo or worktree of this session.".to_owned())
        )]
    );
}

#[gpui::test]
fn a_link_outside_every_worktree_is_refused_naming_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see D:\elsewhere\a.rs", 6);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![session_folder("r1", "C:/wt/x")],
        error: None,
    });

    assert!(
        stats_in(&h.host(&saved_remote()).sent()).is_empty(),
        "nothing is fetched from outside every folder"
    );
    assert_eq!(
        toasts(&mut h),
        [(
            "Couldn't fetch a.rs".to_owned(),
            Some(r"D:\elsewhere\a.rs is outside r1 and its git worktrees.".to_owned())
        )]
    );
}

#[gpui::test]
fn a_failed_listing_shows_why(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see D:\elsewhere\a.rs", 6);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: Vec::new(),
        error: Some("git worktree list failed".to_owned()),
    });

    assert!(
        stats_in(&h.host(&saved_remote()).sent()).is_empty(),
        "nothing is fetched"
    );
    assert_eq!(
        toasts(&mut h),
        [(
            "Couldn't fetch a.rs".to_owned(),
            Some(format!(
                "Couldn't read the git worktrees on {HOST}: git worktree list failed."
            ))
        )]
    );
}

/// [`asking_with`] a host that sends folders, lists a session's folders and
/// serves any absolute path.
fn serving_paths<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    s: SessionSnapshot,
) -> (Harness<'a>, PathBuf) {
    asking_with(
        cx,
        dir,
        s,
        &[
            protocol::FEATURE_FOLDER_FETCH,
            protocol::FEATURE_SESSION_FOLDERS,
            protocol::FEATURE_HOST_PATHS,
        ],
    )
}

/// The host-path messages in `sent`, as `(kind, id, path)`.
fn host_path_messages(sent: &[ClientMessage]) -> Vec<(&'static str, &str, &str)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::StatHostPath { id, path } => Some(("stat", id.as_str(), path.as_str())),
            ClientMessage::FetchHostFile { id, path } => Some(("file", id.as_str(), path.as_str())),
            ClientMessage::FetchHostFolder { id, path } => {
                Some(("folder", id.as_str(), path.as_str()))
            }
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_link_outside_every_folder_is_fetched_by_its_host_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = serving_paths(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see D:\elsewhere\a.rs", 6);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![session_folder("r1", "C:/wt/x")],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert!(
        stats_in(&sent).is_empty(),
        "no repo-relative stat: {sent:?}"
    );
    let [("stat", stat_id, r"D:\elsewhere\a.rs")] = host_path_messages(&sent)[..] else {
        panic!("one StatHostPath for the link's host path, got {sent:?}");
    };
    let stat_id = stat_id.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: stat_id,
        kind: PathKind::File,
        size: 0,
        modified: None,
    });

    let sent = h.host(&saved_remote()).sent();
    let [("file", fetch_id, r"D:\elsewhere\a.rs")] = host_path_messages(&sent)[..] else {
        panic!("one FetchHostFile for the link's host path, got {sent:?}");
    };
    let fetch_id = fetch_id.to_owned();
    assert!(
        !sent
            .iter()
            .any(|msg| matches!(msg, ClientMessage::FetchFile { .. })),
        "no repo-relative fetch: {sent:?}"
    );
    stream_on(&mut h, &saved_remote(), &fetch_id, b"fn a() {", b"}\n");

    let saved = root.join(HOST).join("D").join("elsewhere").join("a.rs");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"fn a() {}\n");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
    assert!(
        !toasts(&mut h)
            .iter()
            .any(|(title, _)| title.starts_with("Couldn't")),
        "nothing is refused: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn a_link_inside_a_session_folder_stays_repo_relative_on_a_host_serving_paths(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (mut h, root) = serving_paths(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, "see C:/wt/x/docs/notes.txt", 6);
    let sent = h.host(&saved_remote()).sent();
    assert!(asks_in(&sent).is_empty(), "no ask is made: {sent:?}");
    assert!(host_path_messages(&sent).is_empty(), "{sent:?}");
    let mut stat = None;
    for msg in &sent {
        if let ClientMessage::StatPath { id, .. } = msg {
            stat = Some(id.clone());
        }
    }
    assert_eq!(stats_in(&sent), [(Some(WORKTREE), "docs/notes.txt")]);
    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: stat.expect("one StatPath is sent"),
        kind: PathKind::File,
        size: 0,
        modified: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert!(host_path_messages(&sent).is_empty(), "{sent:?}");
    let mut fetch = None;
    for msg in &sent {
        if let ClientMessage::FetchFile {
            id,
            repo_id,
            worktree_path,
            path,
        } = msg
        {
            fetch = Some((
                id.clone(),
                repo_id.clone(),
                worktree_path.clone(),
                path.clone(),
            ));
        }
    }
    let (id, repo_id, worktree, path) = fetch.expect("one FetchFile is sent");
    assert_eq!(repo_id, "r1");
    assert_eq!(worktree.as_deref(), Some(WORKTREE));
    assert_eq!(path, "docs/notes.txt");
    stream_on(&mut h, &saved_remote(), &id, b"first, ", b"second");

    let saved = root.join(HOST).join("r1").join("docs").join("notes.txt");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn a_relative_link_from_an_outside_cwd_tries_its_host_path_first(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = serving_paths(
        cx,
        &dir,
        session("s1").shell("D:/work").worktree("r1").build(),
    );

    click_link(&mut h, "wrote logs/run.log", 9);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![session_folder("r1", WORKTREE)],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert!(
        stats_in(&sent).is_empty(),
        "the root-joined reading waits: {sent:?}"
    );
    let [("stat", stat_id, r"D:\work\logs\run.log")] = host_path_messages(&sent)[..] else {
        panic!("one StatHostPath for the cwd's reading first, got {sent:?}");
    };
    let stat_id = stat_id.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: stat_id,
        kind: PathKind::File,
        size: 0,
        modified: None,
    });

    let sent = h.host(&saved_remote()).sent();
    let [("file", fetch_id, r"D:\work\logs\run.log")] = host_path_messages(&sent)[..] else {
        panic!("one FetchHostFile for the cwd's reading, got {sent:?}");
    };
    let fetch_id = fetch_id.to_owned();
    stream_on(&mut h, &saved_remote(), &fetch_id, b"log ", b"line\n");

    let saved = root
        .join(HOST)
        .join("D")
        .join("work")
        .join("logs")
        .join("run.log");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"log line\n");
    assert_eq!(h.opened(), [Opened::DefaultApp(saved)]);
}

#[gpui::test]
fn a_link_in_a_sibling_worktree_stays_repo_relative_on_a_host_serving_paths(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (mut h, _) = serving_paths(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see C:\wt\s\r2\docs\notes.md", 6);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![
            session_folder("r1", WORKTREE),
            session_folder("r2", "C:/wt/s/r2"),
        ],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert!(host_path_messages(&sent).is_empty(), "{sent:?}");
    assert_eq!(stats_in(&sent), [(Some("C:/wt/s/r2"), "docs/notes.md")]);
    let mut stat = None;
    for msg in &sent {
        if let ClientMessage::StatPath { id, .. } = msg {
            stat = Some(id.clone());
        }
    }
    h.host(&saved_remote()).send(DaemonMessage::PathStat {
        id: stat.expect("one StatPath is sent"),
        kind: PathKind::File,
        size: 0,
        modified: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert!(host_path_messages(&sent).is_empty(), "{sent:?}");
    let fetched: Vec<(&str, Option<&str>, &str)> = sent
        .iter()
        .filter_map(|msg| match msg {
            ClientMessage::FetchFile {
                repo_id,
                worktree_path,
                path,
                ..
            } => Some((repo_id.as_str(), worktree_path.as_deref(), path.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(fetched, [("r2", Some("C:/wt/s/r2"), "docs/notes.md")]);
}

#[gpui::test]
fn the_fetch_dialog_reads_a_path_under_another_root_against_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s = session("s1")
        .members(&[("r1", "main", "C:/wt/x"), ("r2", "main", "C:/wt/y")])
        .cwd("C:/wt/x")
        .build();
    let (mut h, _) = serving_paths(cx, &dir, s);

    h.open_fetch_dialog_from_more();
    assert_eq!(
        h.root(|root, _| root.fetch_dialog_scope()).as_deref(),
        Some("r1")
    );
    for text in ["C:", "/"] {
        let keys: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        h.keys(&keys.join(" "));
        assert!(
            !h.root(RootView::fetch_dialog_can_submit),
            "{text:?} cannot be fetched"
        );
        h.keys("enter");
        let refusal = if text == "/" {
            "/ is a filesystem root".to_owned()
        } else {
            r"C:\ is a filesystem root".to_owned()
        };
        assert_eq!(h.root(|root, _| root.fetch_dialog_error()), Some(refusal));
        let erase = vec!["backspace"; text.len()].join(" ");
        h.keys(&erase);
    }
    assert!(h.host(&saved_remote()).sent().iter().all(|msg| !matches!(
        msg,
        ClientMessage::FetchFile { .. } | ClientMessage::FetchHostFile { .. }
    )));

    let keys: Vec<String> = "C:/wt/y/src/lib.rs"
        .chars()
        .map(|c| c.to_string())
        .collect();
    h.keys(&keys.join(" "));
    h.keys("enter");

    let sent = h.host(&saved_remote()).sent();
    assert!(host_path_messages(&sent).is_empty(), "{sent:?}");
    let fetched: Vec<(&str, Option<&str>, &str)> = sent
        .iter()
        .filter_map(|msg| match msg {
            ClientMessage::FetchFile {
                repo_id,
                worktree_path,
                path,
                ..
            } => Some((repo_id.as_str(), worktree_path.as_deref(), path.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(fetched, [("r2", Some("C:/wt/y"), "src/lib.rs")]);
}

#[gpui::test]
fn the_fetch_dialog_fetches_an_outside_path_by_its_host_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = serving_paths(cx, &dir, session("s1").worktree("r1").build());

    h.open_fetch_dialog_from_more();
    let keys: Vec<String> = "D:/logs/run.log".chars().map(|c| c.to_string()).collect();
    h.keys(&keys.join(" "));
    assert!(
        h.root(RootView::fetch_dialog_can_submit),
        "an outside path can be fetched"
    );
    h.keys("enter");

    let sent = h.host(&saved_remote()).sent();
    let [("file", id, r"D:\logs\run.log")] = host_path_messages(&sent)[..] else {
        panic!("one FetchHostFile for the typed path, got {sent:?}");
    };
    let id = id.to_owned();
    assert_eq!(h.root(|root, _| root.fetch_dialog_error()), None);
    stream_on(&mut h, &saved_remote(), &id, b"log ", b"line\n");

    let saved = root.join(HOST).join("D").join("logs").join("run.log");
    assert_eq!(fs::read(&saved).expect("the file is saved"), b"log line\n");
}

#[gpui::test]
fn a_lost_connection_ends_the_ask(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = asking(cx, &dir, session("s1").worktree("r1").build());

    click_link(&mut h, r"see C:\wt\s\r1\docs\notes.md", 6);
    let sent = h.host(&saved_remote()).sent();
    let id = asks_in(&sent)[0].0.to_owned();

    h.host(&saved_remote())
        .event(NetEvent::State(Connection::for_target(saved_remote())));
    h.host(&saved_remote()).connect_with_features(&[
        protocol::FEATURE_FOLDER_FETCH,
        protocol::FEATURE_SESSION_FOLDERS,
    ]);
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: vec![session_folder("r1", "C:/wt/s/r1")],
        error: None,
    });

    let sent = h.host(&saved_remote()).sent();
    assert!(
        !sent.iter().any(|msg| matches!(
            msg,
            ClientMessage::StatPath { .. }
                | ClientMessage::FetchFile { .. }
                | ClientMessage::FetchFolder { .. }
        )),
        "the late reply starts nothing: {sent:?}"
    );
    assert_eq!(
        titled(&mut h, &format!("Fetching notes.md from {HOST}")),
        0,
        "the ask's toast goes with the connection: {:?}",
        toasts(&mut h)
    );
    assert!(
        titled_like(&mut h, "Couldn't").is_empty(),
        "a reply no ask waits on says nothing: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn a_second_click_on_a_fetching_file_says_already_fetching(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = linked(cx, &dir);

    click_link(&mut h, "see C:/wt/x/docs/notes.txt", 6);
    one_fetch(&mut h, "docs/notes.txt");
    click_again(&mut h, 6);

    assert!(
        fetches_on(&mut h, &saved_remote()).is_empty(),
        "the file is not asked for twice"
    );
    assert_eq!(titled(&mut h, "Already fetching notes.txt"), 1);
}

/// What the fake host has at a path, for [`serve`].
#[derive(Clone, Copy)]
enum Remote<'a> {
    /// A file with these bytes.
    File(&'a [u8]),
    /// No file: the daemon's "does not exist" error.
    Missing,
    /// A file of this size whose transfer starts and sends nothing more.
    Sized(u64),
}

/// What [`serve`] was asked for: the `FetchFile` paths in the order sent,
/// and the paths of the fetches the client cancelled.
#[derive(Default)]
struct Served {
    asked: Vec<String>,
    cancelled: Vec<String>,
}

/// Answers every `FetchFile` the client sends from `files` (a path not
/// listed is missing), until it sends no more.
fn serve(h: &mut Harness<'_>, files: &[(&str, Remote<'_>)]) -> Served {
    let mut served = Served::default();
    let mut paths: Vec<(String, String)> = Vec::new();
    loop {
        let sent = remote(h).sent();
        if sent.is_empty() {
            return served;
        }
        for msg in sent {
            match msg {
                ClientMessage::FetchFile { id, path, .. } => {
                    let held = files
                        .iter()
                        .find(|(rel, _)| *rel == path)
                        .map_or(Remote::Missing, |(_, held)| *held);
                    match held {
                        Remote::File(bytes) => {
                            let (first, second) = bytes.split_at(bytes.len() / 2);
                            stream(h, &id, first, second);
                        }
                        Remote::Missing => remote(h).send(missing(&id, &path)),
                        Remote::Sized(size) => remote(h).send(started(&id, size)),
                    }
                    served.asked.push(path.clone());
                    paths.push((id, path));
                }
                ClientMessage::CancelFetch { id } => {
                    let (_, path) = paths
                        .iter()
                        .find(|(asked, _)| *asked == id)
                        .expect("a cancel names a fetch that was sent");
                    served.cancelled.push(path.clone());
                }
                _ => {}
            }
        }
    }
}

/// Starts fetching the page `rel` and streams `html` as its contents;
/// returns the page's fetch id.
fn fetch_page(h: &mut Harness<'_>, rel: &str, html: &str) -> String {
    let id = start(h, request(rel, None, None));
    let (first, second) = html.as_bytes().split_at(html.len() / 2);
    stream(h, &id, first, second);
    id
}

/// Where `rel` of the repo `repo` lands under the download root `root`.
fn landed(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.join(HOST).join("repo"), |path, segment| {
            path.join(segment)
        })
}

/// The summary toast of a page whose media partly failed.
fn summary(page: &str, missed: usize, total: usize) -> (String, Option<String>) {
    (
        format!("Some of {page}'s media didn't load"),
        Some(format!("{missed} of {total} files failed or were skipped.")),
    )
}

/// The toasts whose title starts with `prefix`.
fn titled_like(h: &mut Harness<'_>, prefix: &str) -> Vec<(String, Option<String>)> {
    toasts(h)
        .into_iter()
        .filter(|(title, _)| title.starts_with(prefix))
        .collect()
}

#[gpui::test]
fn an_html_page_fetches_its_relative_media_beside_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<img src="img/x.png"><video src="../clips/c.mp4"></video>"#,
    );
    let served = serve(
        &mut h,
        &[
            ("docs/a/img/x.png", Remote::File(b"png bytes")),
            ("docs/clips/c.mp4", Remote::File(b"mp4 bytes")),
        ],
    );

    assert_eq!(served.asked, ["docs/a/img/x.png", "docs/clips/c.mp4"]);
    assert_eq!(
        fs::read(landed(&root, "docs/a/img/x.png")).expect("the image is saved"),
        b"png bytes"
    );
    assert_eq!(
        fs::read(landed(&root, "docs/clips/c.mp4")).expect("the clip is saved"),
        b"mp4 bytes"
    );
    assert_eq!(names_in(&landed(&root, "docs/a/img")), ["x.png"]);
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
    assert!(
        titled_like(&mut h, "Some of").is_empty(),
        "nothing failed: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn the_page_opens_only_after_its_media_land(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(&mut h, "docs/a/page.html", r#"<img src="x.png">"#);
    let sent = fetches_sent(&mut h);
    let [(image, _, path)] = sent.as_slice() else {
        panic!("one media fetch is sent, got {sent:?}");
    };
    assert_eq!(path, "docs/a/x.png");
    assert!(h.opened().is_empty(), "the page waits for its image");

    stream(&mut h, image, b"pn", b"g");

    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
}

#[gpui::test]
fn missing_media_show_one_summary_toast_and_the_page_still_opens(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<img src="a.png"><img src="b.png"><img src="c.png">"#,
    );
    serve(&mut h, &[("docs/a/a.png", Remote::File(b"a"))]);

    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
    assert_eq!(titled_like(&mut h, "Some of"), [summary("page.html", 2, 3)]);
    assert!(
        titled_like(&mut h, "Couldn't").is_empty(),
        "no toast per missing file: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn a_reference_outside_the_root_is_not_requested(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "index.html",
        r#"<img src="../up.png"><img src="ok.png">"#,
    );
    let served = serve(&mut h, &[("ok.png", Remote::File(b"ok"))]);

    assert_eq!(served.asked, ["ok.png"]);
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "index.html"))]
    );
    assert_eq!(
        titled_like(&mut h, "Some of"),
        [summary("index.html", 1, 2)]
    );
}

#[gpui::test]
fn a_media_file_over_the_size_cap_is_cancelled(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<video src="media/big.mp4"></video><img src="media/small.png">"#,
    );
    let served = serve(
        &mut h,
        &[
            ("docs/a/media/big.mp4", Remote::Sized(25 * 1024 * 1024 + 1)),
            ("docs/a/media/small.png", Remote::File(b"small")),
        ],
    );

    assert_eq!(served.cancelled, ["docs/a/media/big.mp4"]);
    assert_eq!(
        names_in(&landed(&root, "docs/a/media")),
        ["small.png"],
        "the big file left no part file"
    );
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
    assert_eq!(titled_like(&mut h, "Some of"), [summary("page.html", 1, 2)]);
}

#[gpui::test]
fn a_stylesheet_page_follows_its_css_urls_one_level(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<link rel="stylesheet" href="css/site.css"><img src="img/bg.png">"#,
    );
    let site = br#"@import "more.css";
        body { background: url(../img/bg.png) }
        @font-face { src: url("../fonts/f.woff2") }"#;
    let served = serve(
        &mut h,
        &[
            ("docs/a/css/site.css", Remote::File(site)),
            ("docs/a/img/bg.png", Remote::File(b"bg")),
            (
                "docs/a/css/more.css",
                Remote::File(b".x { background: url(deep.png) }"),
            ),
            ("docs/a/fonts/f.woff2", Remote::File(b"font")),
        ],
    );

    let mut asked = served.asked;
    asked.sort();
    assert_eq!(
        asked,
        [
            "docs/a/css/more.css",
            "docs/a/css/site.css",
            "docs/a/fonts/f.woff2",
            "docs/a/img/bg.png"
        ],
        "each file once, and the imported sheet is not read"
    );
    assert_eq!(
        fs::read(landed(&root, "docs/a/fonts/f.woff2")).expect("the font is saved"),
        b"font"
    );
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
    assert_eq!(
        titled_like(&mut h, "Some of"),
        [],
        "nothing failed or was skipped"
    );
}

#[gpui::test]
fn a_media_file_two_pages_share_does_not_fail_the_second_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(&mut h, "docs/a/one.html", r#"<img src="shared.png">"#);
    let first = one_shared(&mut h);
    fetch_page(&mut h, "docs/a/two.html", r#"<img src="shared.png">"#);

    assert!(
        fetches_sent(&mut h).is_empty(),
        "the shared file is not asked for twice"
    );
    assert!(
        h.opened()
            .contains(&Opened::DefaultApp(landed(&root, "docs/a/two.html"))),
        "the second page counts the shared file as done"
    );

    stream(&mut h, &first, b"sha", b"red");

    assert!(
        h.opened()
            .contains(&Opened::DefaultApp(landed(&root, "docs/a/one.html"))),
        "the first page opens once its fetch lands"
    );
    assert!(
        titled_like(&mut h, "Some of").is_empty(),
        "nothing failed: {:?}",
        toasts(&mut h)
    );
}

/// The one media fetch sent since the last look, for `docs/a/shared.png`;
/// returns its id.
fn one_shared(h: &mut Harness<'_>) -> String {
    let sent = fetches_sent(h);
    let [(id, _, path)] = sent.as_slice() else {
        panic!("one media fetch is sent, got {sent:?}");
    };
    assert_eq!(path, "docs/a/shared.png");
    id.clone()
}

#[gpui::test]
fn a_second_click_on_a_page_whose_media_is_fetching_says_already_fetching(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = on_remote(cx, &dir);

    fetch_page(&mut h, "docs/a/page.html", r#"<img src="x.png">"#);
    assert_eq!(fetches_sent(&mut h).len(), 1, "the image is fetching");

    let again = h.root_update(|view, _, cx| {
        view.fetch_remote_file(request("docs/a/page.html", None, None), cx)
    });

    assert_eq!(again, None, "the page does not fetch again");
    assert!(remote(&mut h).sent().is_empty(), "nothing more is sent");
    assert_eq!(titled(&mut h, "Already fetching page.html"), 1);
}

#[gpui::test]
fn a_disconnect_during_media_fetch_leaves_no_part_files_and_does_not_open_the_page(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<img src="img/a.png"><img src="img/b.png">"#,
    );
    let sent = fetches_sent(&mut h);
    let [(a, _, _), (b, _, _)] = sent.as_slice() else {
        panic!("two media fetches are sent, got {sent:?}");
    };
    for id in [a, b] {
        remote(&mut h).send(started(id, 10));
        remote(&mut h).send(chunk(id, 0, b"half"));
    }
    let images = landed(&root, "docs/a/img");
    assert_eq!(names_in(&images).len(), 2, "both part files are written");

    lose(&mut h);

    assert!(
        names_in(&images).is_empty(),
        "the part files are deleted: {:?}",
        names_in(&images)
    );
    assert!(h.opened().is_empty(), "the page does not open");
    assert_eq!(
        titled_like(&mut h, "Couldn't"),
        [(
            "Couldn't fetch page.html's media".to_owned(),
            Some("The connection was lost.".to_owned())
        )],
        "one toast for the batch"
    );
    assert!(
        landed(&root, "docs/a/page.html").exists(),
        "the page itself stays"
    );
    assert_eq!(
        toasts(&mut h)
            .iter()
            .filter(|(title, _)| title.contains("page.html"))
            .count(),
        1,
        "the batch's toast replaces its progress toast: {:?}",
        toasts(&mut h)
    );
}

#[gpui::test]
fn a_page_saved_after_a_disconnect_opens_without_fetching_media(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    let id = start(&mut h, request("docs/a/page.html", None, None));
    let html = br#"<img src="x.png">"#;
    remote(&mut h).send(started(
        &id,
        u64::try_from(html.len()).expect("a small file"),
    ));
    remote(&mut h).send(chunk(&id, 0, html));
    remote(&mut h).events_together(vec![
        NetEvent::Message(Box::new(DaemonMessage::FileFetchDone { id: id.clone() })),
        NetEvent::State(Connection::for_target(remote_target())),
    ]);

    assert!(
        fetches_sent(&mut h).is_empty(),
        "no media is asked of a lost connection"
    );
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
    assert_eq!(
        titled_like(&mut h, "Couldn't"),
        [(
            "Couldn't fetch page.html's media".to_owned(),
            Some("The connection was lost.".to_owned())
        )]
    );
}

#[gpui::test]
fn the_progress_toast_does_not_outlive_the_batch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = on_remote(cx, &dir);

    fetch_page(&mut h, "docs/a/one.html", r#"<img src="a.png">"#);
    serve(&mut h, &[("docs/a/a.png", Remote::File(b"a"))]);
    fetch_page(&mut h, "docs/a/two.html", r#"<img src="b.png">"#);
    serve(&mut h, &[]);

    assert_eq!(
        titled_like(&mut h, "Fetching"),
        [],
        "no progress toast is left"
    );
    assert_eq!(
        titled_like(&mut h, "Fetched"),
        [],
        "the page that opened says it fetched"
    );
    assert_eq!(titled_like(&mut h, "Some of"), [summary("two.html", 1, 1)]);
}

#[gpui::test]
fn a_non_html_file_scans_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(&mut h, "docs/a/notes.txt", r#"<img src="x.png">"#);

    assert!(fetches_sent(&mut h).is_empty(), "nothing more is asked for");
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/notes.txt"))]
    );
}

#[gpui::test]
fn a_page_with_no_relative_media_opens_at_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<img src="https://x.test/a.png"><img src="data:image/gif;base64,R0lG">"#,
    );

    assert!(fetches_sent(&mut h).is_empty(), "nothing more is asked for");
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
    assert_eq!(
        titled_like(&mut h, "Some of"),
        [],
        "nothing failed or was skipped"
    );
}

#[gpui::test]
fn the_fetching_toast_counts_the_media(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, root) = on_remote(cx, &dir);

    fetch_page(
        &mut h,
        "docs/a/page.html",
        r#"<img src="a.png"><img src="b.png">"#,
    );
    let sent = fetches_sent(&mut h);
    let [(a, _, _), (b, _, _)] = sent.as_slice() else {
        panic!("two media fetches are sent, got {sent:?}");
    };
    assert_eq!(
        titled_like(&mut h, "Fetching page.html"),
        [("Fetching page.html and its media (0 of 2)".to_owned(), None)],
        "the page's toast is updated in place"
    );

    stream(&mut h, a, b"a", b"a");
    assert_eq!(
        titled_like(&mut h, "Fetching page.html"),
        [("Fetching page.html and its media (1 of 2)".to_owned(), None)]
    );

    stream(&mut h, b, b"b", b"b");
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(landed(&root, "docs/a/page.html"))]
    );
}

#[gpui::test]
fn the_local_daemon_fetches_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(
        cx,
        &dir,
        &Fixture::single(session("s1").worktree("r1").build()),
    );
    h.set_connection(open_on(Target::Local, 4242));
    let root = dir.path().join("remote-files");
    let set = root.clone();
    h.root_update(move |view, _, _| view.set_remote_files_root(set));
    h.sent();

    let id = h.root_update(|view, _, cx| view.fetch_remote_file(request("a.txt", None, None), cx));

    assert_eq!(id, None, "no fetch starts on the local daemon");
    assert!(h.sent().is_empty(), "nothing is sent");
    assert!(
        toasts(&mut h)
            .iter()
            .any(|(title, _)| title == "Couldn't fetch a.txt"),
        "a toast says why: {:?}",
        toasts(&mut h)
    );
    assert!(!root.exists(), "no download folder is made");
}
