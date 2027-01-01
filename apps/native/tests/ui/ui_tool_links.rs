//! A tool card's command lines, Input and Result draw their paths and web
//! addresses as links: a tap or click on one opens it and leaves the card
//! open, a hold selects the word under it, and a followed transcript's card
//! opens nothing.

use crate::support;

use std::path::{Path, PathBuf};

use daemon_client::device_tokens::DeviceTokenStore as _;
use gpui::{Modifiers, Pixels, Point, TestAppContext, point, px};
use protocol::{
    ChatEntry, ChatScreen, ClientMessage, ComposerState, DaemonMessage, GridNode, SplitDirection,
    ToolKind, ToolOutcome, TranscriptSource,
};
use rustling_tulip_native::chat::ChatMode;
use rustling_tulip_native::target::HostKey;
use serde_json::{Value, json};
use support::{
    Fixture, Harness, Opened, REMOTE, TestDir, dispatch_run, follow_pane, pane, repo, saved_remote,
    seed_ui, session, tab,
};

/// A finished `Bash` call `t1` with `input`, whose result is `result`.
fn bash(input: &Value, result: &str) -> ChatEntry {
    tool("Bash", &input.to_string(), result)
}

/// A finished call `t1` of tool `name`.
fn tool(name: &str, input: &str, result: &str) -> ChatEntry {
    ChatEntry::Tool {
        id: "t1".to_owned(),
        name: name.to_owned(),
        summary: format!("{name} t1"),
        input: input.to_owned(),
        result: Some(ToolOutcome {
            text: result.to_owned(),
            is_error: false,
        }),
        parent_id: None,
        tail_paths: Vec::new(),
        kind: ToolKind::Other,
        script: None,
    }
}

/// The daemon's answer to a load of session `id`'s chat: `entry`.
fn chat_reply(id: &str, request_id: Option<String>, entry: ChatEntry) -> DaemonMessage {
    DaemonMessage::Chat {
        session_id: id.to_owned(),
        entries: vec![entry],
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id,
        catching_up: false,
    }
}

/// The request id of the `LoadChat` for session `id` among `sent`.
fn load_of(sent: &[ClientMessage], id: &str) -> Option<String> {
    sent.iter().find_map(|msg| match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } if session_id == id => request_id.clone(),
        _ => None,
    })
}

/// A file at `rel` under `root`, as the path the client resolves it to.
fn write_file(root: &Path, rel: &str) -> PathBuf {
    let path = root.join(rel);
    let parent = path.parent().expect("a file has a parent folder");
    std::fs::create_dir_all(parent).expect("create the file's folder");
    std::fs::write(&path, "x\n").expect("write the file");
    let resolved = std::fs::canonicalize(&path).expect("canonicalize the file");
    let text = resolved.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

/// Whether the last frame drew what `selector` tags.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// A point on the first characters of the first line of what `selector` tags.
fn start_of(h: &mut Harness<'_>, selector: &str) -> Point<Pixels> {
    assert!(drawn(h, selector), "{selector} is drawn");
    let bounds = h.bounds(selector);
    point(bounds.left() + px(8.0), bounds.top() + px(8.0))
}

/// A phone showing session `a`'s page, its chat holding `entry`.
fn phone_with<'a>(cx: &'a mut TestAppContext, dir: &TestDir, entry: ChatEntry) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    let mut host = h.host(&saved_remote());
    host.connect_with_features(&[protocol::FEATURE_HOST_PATHS]);
    host.sent();
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![
            session("a")
                .label("Alpha")
                .in_repo("r1")
                .cwd("C:/r1")
                .status("working")
                .build(),
        ],
    });
    let wire = HostKey::of(&saved_remote())
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned();
    h.click_on(&format!("phone-home-row-{wire}::a"));
    let sent = h.host(&saved_remote()).sent();
    let request = load_of(&sent, "a");
    assert!(request.is_some(), "opening the page loads its chat");
    h.host(&saved_remote())
        .send(chat_reply("a", request, entry));
    h
}

/// [`phone_with`] with card `t1` open.
fn phone_card_open<'a>(cx: &'a mut TestAppContext, dir: &TestDir, entry: ChatEntry) -> Harness<'a> {
    let mut h = phone_with(cx, dir, entry);
    h.click_on("chat-tool-header-phone-t1");
    assert!(
        drawn(&mut h, "chat-tool-result-section-t1"),
        "the card is open"
    );
    h.host(&saved_remote()).sent();
    h
}

/// What the phone sent its host since the last read, without the random ids.
fn host_messages(h: &mut Harness<'_>) -> Vec<Value> {
    h.host(&saved_remote())
        .sent()
        .iter()
        .map(|msg| {
            let mut value = serde_json::to_value(msg).expect("a client message serializes");
            if let Some(fields) = value.as_object_mut() {
                fields.remove("request_id");
                fields.remove("id");
            }
            value
        })
        .collect()
}

/// What `phone_chat_file_link` of `path` sends the host.
fn messages_of_a_file_link(cx: &mut TestAppContext, entry: ChatEntry, path: &str) -> Vec<Value> {
    let dir = TestDir::new();
    let mut h = phone_card_open(cx, &dir, entry);
    let path = PathBuf::from(path);
    h.root_update(move |root, window, cx| root.phone_chat_file_link("a", &path, window, cx));
    host_messages(&mut h)
}

/// Taps the link at the start of `selector` and checks it sends what a file
/// link to `path` does, leaving the card open.
fn tap_follows_as_a_file_link(
    cx: &mut TestAppContext,
    entry: &ChatEntry,
    selector: &str,
    path: &str,
) {
    let expected = messages_of_a_file_link(cx, entry.clone(), path);
    assert!(!expected.is_empty(), "a file link asks the host");
    let dir = TestDir::new();
    let mut h = phone_card_open(cx, &dir, entry.clone());
    let at = start_of(&mut h, selector);

    h.click(at, Modifiers::none());

    assert_eq!(host_messages(&mut h), expected);
    assert!(
        drawn(&mut h, "chat-tool-line-phone-t1-0"),
        "the card stays open"
    );
}

#[gpui::test]
fn a_tap_on_a_command_lines_path_opens_it_and_keeps_the_card_open(cx: &mut TestAppContext) {
    let entry = bash(&json!({ "command": "src/a.rs --check" }), "out");

    tap_follows_as_a_file_link(cx, &entry, "chat-tool-links-phone-t1-line-0", "src/a.rs");
}

#[gpui::test]
fn a_tap_on_a_results_path_opens_it_and_keeps_the_card_open(cx: &mut TestAppContext) {
    let entry = bash(&json!({ "command": "ls" }), "src/b.rs");

    tap_follows_as_a_file_link(cx, &entry, "chat-tool-links-phone-t1-result", "src/b.rs");
}

#[gpui::test]
fn a_tap_on_the_cards_header_closes_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let entry = bash(&json!({ "command": "cat src/a.rs" }), "out");
    let mut h = phone_card_open(cx, &dir, entry);

    h.click_on("chat-tool-header-phone-t1");

    assert!(
        !drawn(&mut h, "chat-tool-result-section-t1"),
        "the card closed"
    );
}

#[gpui::test]
fn a_hold_on_a_linked_path_selects_the_word_and_opens_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let entry = bash(&json!({ "command": "src/a.rs --check" }), "out");
    let mut h = phone_card_open(cx, &dir, entry);
    let at = start_of(&mut h, "chat-tool-links-phone-t1-line-0");

    h.long_press_at(at);

    let selected = h.root(|root, _| root.phone_chat_selected_text("a"));
    assert_eq!(selected, "src");
    assert_eq!(host_messages(&mut h), Vec::<Value>::new(), "nothing opened");
    assert!(
        drawn(&mut h, "chat-tool-line-phone-t1-0"),
        "the card stays open"
    );
}

/// Agent session `s1` in `dir`, its chat holding `entry`, its card open.
fn desktop_card_open<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    entry: ChatEntry,
) -> Harness<'a> {
    let s1 = session("s1").cwd(&dir.path().to_string_lossy()).build();
    desktop_card_open_for(cx, dir, s1, entry)
}

/// Session `s1`, its chat holding `entry`, its card open.
fn desktop_card_open_for<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    s1: protocol::SessionSnapshot,
    entry: ChatEntry,
) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, &Fixture::single(s1));
    h.answer_scrollback("s1", b"");
    h.sent();
    h.click_on("pane-view-chat-p1");
    let request = load_of(&h.sent(), "s1");
    assert!(request.is_some(), "the toggle asks for the chat");
    h.send(chat_reply("s1", request, entry));
    if h.root(|root, _| root.chat_mode()) == ChatMode::Compact {
        h.click_on("chat-compact-p1");
    }
    h.click_on("chat-tool-header-p1-t1");
    assert!(
        drawn(&mut h, "chat-tool-result-section-t1"),
        "the card is open"
    );
    h
}

#[gpui::test]
fn a_click_on_a_results_path_opens_it_and_keeps_the_card_open(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/b.rs");
    let entry = bash(&json!({ "command": "ls" }), "src/b.rs");
    let mut h = desktop_card_open(cx, &dir, entry);
    let at = start_of(&mut h, "chat-tool-links-p1-t1-result");

    h.click(at, Modifiers::none());

    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
    assert!(
        drawn(&mut h, "chat-tool-result-section-t1"),
        "the card stays open"
    );
}

#[gpui::test]
fn a_click_on_a_path_with_a_line_opens_vscode_at_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/main.rs");
    let entry = bash(&json!({ "command": "ls" }), "src/main.rs:7");
    let mut h = desktop_card_open(cx, &dir, entry);
    let at = start_of(&mut h, "chat-tool-links-p1-t1-result");

    h.click(at, Modifiers::none());

    assert_eq!(
        h.opened(),
        [Opened::VsCode {
            path: file,
            line: 7,
            column: 1,
        }]
    );
}

#[gpui::test]
fn a_click_on_the_file_path_of_a_read_cards_input_opens_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/a.rs");
    let entry = tool("Read", r#"{"file_path":"src/a.rs"}"#, "out");
    let mut h = desktop_card_open(cx, &dir, entry);
    let selector = "chat-tool-links-p1-t1-input";
    assert!(drawn(&mut h, selector), "the input has a link");
    let bounds = h.bounds(selector);
    let y = bounds.top() + px(8.0);
    let mut x = bounds.left() + px(8.0);
    // The link sits after the key, so walk along the line until a click opens
    // it, opening the card again after a click beside the link closed it.
    while h.opened().is_empty() && x < bounds.right() {
        h.click(point(x, y), Modifiers::none());
        if !drawn(&mut h, selector) {
            h.click_on("chat-tool-header-p1-t1");
        }
        x += px(8.0);
    }

    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

/// The request id of the one follow sent since the last read.
fn follow_id(h: &mut Harness<'_>) -> Option<String> {
    h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::FollowTranscript { request_id, .. } => request_id,
        _ => None,
    })
}

/// Tab `t1`: session `s1` in `p1` and pane `f2` following run `r1`, whose
/// worktree is `dir` and whose transcript holds `entry`, in Chat with its
/// card open.
fn transcript_card_open<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    entry: ChatEntry,
) -> Harness<'a> {
    let grid = GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p1", Some("s1"))),
        second: Box::new(follow_pane("f2", "r1")),
    };
    let fixture = Fixture {
        repos: vec![repo("r1", "C:/r1")],
        sessions: vec![session("s1").in_repo("r1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.reconnect_with_features(&[protocol::FEATURE_DISPATCH_RUNS]);
    h.send(DaemonMessage::DispatchRuns {
        runs: vec![
            dispatch_run("r1")
                .worktree(&dir.path().to_string_lossy())
                .build(),
        ],
    });
    let request_id = follow_id(&mut h);
    h.send(DaemonMessage::Transcript {
        source: TranscriptSource::DispatchRun {
            run_id: "r1".to_owned(),
        },
        entries: vec![entry],
        hidden: 0,
        request_id,
    });
    h.click_on("transcript-chat-f2");
    if h.root(|root, _| root.chat_mode()) == ChatMode::Compact {
        h.click_on("chat-compact-f2");
    }
    h.click_on("chat-tool-header-f2-t1");
    assert!(
        drawn(&mut h, "chat-tool-result-section-t1"),
        "the card is open"
    );
    h
}

#[gpui::test]
fn a_plain_click_on_a_path_in_a_transcripts_card_opens_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "src/b.rs");
    let entry = bash(&json!({ "command": "ls" }), "src/b.rs");
    let mut h = transcript_card_open(cx, &dir, entry);
    let at = start_of(&mut h, "chat-tool-result-section-t1");
    let section = h.bounds("chat-tool-result-section-t1");
    let on_path = point(at.x, section.bottom() - px(8.0));

    let hit = h.root(|root, _| root.transcript_hit("f2", on_path));
    let on_result = matches!(&hit, Some((entry, 3, byte)) if entry == "t1" && *byte < 8);
    assert!(on_result, "the click is on the path: {hit:?}");

    h.click(on_path, Modifiers::none());

    assert_eq!(h.opened(), []);
    assert!(
        drawn(&mut h, "chat-tool-result-section-t1"),
        "the card stays open"
    );
}

/// A shell card's input running `command`.
fn searching(command: &str) -> ChatEntry {
    bash(&json!({ "command": command }), "src/a.rs")
}

/// Opens the Result's link of a desktop card running `command`, its session
/// in `dir/session`.
fn opened_by_result(cx: &mut TestAppContext, dir: &TestDir, command: &str) -> Vec<Opened> {
    let s1 = session("s1")
        .cwd(&dir.path().join("session").to_string_lossy())
        .build();
    let mut h = desktop_card_open_for(cx, dir, s1, searching(command));
    let at = start_of(&mut h, "chat-tool-links-p1-t1-result");
    h.click(at, Modifiers::none());
    h.opened()
}

#[gpui::test]
fn a_results_path_opens_in_the_folder_the_command_changed_into(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "session/src/a.rs");
    let other = write_file(dir.path(), "other/src/a.rs");
    let tree = dir
        .path()
        .join("other")
        .to_string_lossy()
        .replace('\\', "/");
    let command = format!("cd \"{tree}\" && rg -l foo");

    let opened = opened_by_result(cx, &dir, &command);

    assert_eq!(opened, [Opened::DefaultApp(other)]);
}

#[gpui::test]
fn a_results_path_without_a_cd_opens_in_the_sessions_folder(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let own = write_file(dir.path(), "session/src/a.rs");
    write_file(dir.path(), "other/src/a.rs");

    let opened = opened_by_result(cx, &dir, "rg -l foo");

    assert_eq!(opened, [Opened::DefaultApp(own)]);
}

/// What tapping the Result's link of a phone card running `command` sends.
fn sent_by_result(cx: &mut TestAppContext, command: &str) -> Vec<Value> {
    let dir = TestDir::new();
    let mut h = phone_card_open(cx, &dir, searching(command));
    let at = start_of(&mut h, "chat-tool-links-phone-t1-result");
    h.click(at, Modifiers::none());
    host_messages(&mut h)
}

#[gpui::test]
fn a_phones_results_path_is_read_in_the_folder_the_command_changed_into(cx: &mut TestAppContext) {
    let moved = sent_by_result(cx, "cd X:/other/tree && rg -l foo");
    let plain = sent_by_result(cx, "rg -l foo");

    let path = |sent: &[Value]| sent.first().map(|msg| msg["path"].clone());
    assert_eq!(path(&moved), Some(json!(r"X:\other\tree\src\a.rs")));
    assert_eq!(path(&plain), Some(json!(r"C:\r1\src\a.rs")));
}
