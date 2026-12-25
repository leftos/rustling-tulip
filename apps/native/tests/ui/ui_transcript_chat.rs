//! A pane that follows a run or a subagent switches its transcript between
//! Chat and Log from its header: Chat, which it opens in until switched,
//! draws the transcript with the chat pane's rows, read-only, under the
//! global Compact mode, Log is the restyled log, and every transcript
//! feature keeps working. The choice is saved per pane and survives a
//! restart.

use crate::support;

use std::path::{Path, PathBuf};

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, point, px,
};
use protocol::{
    ChatEntry, ClientMessage, DaemonMessage, GridNode, SplitDirection, ToolKind, ToolOutcome,
    TranscriptSource,
};
use rustling_tulip_native::chat::ChatMode;
use rustling_tulip_native::{RootView, TranscriptView};
use serde_json::json;
use support::{
    DispatchRunBuilder, Fixture, Harness, Opened, TestDir, dispatch_run, follow_pane,
    follow_subagent_pane, pane, repo, saved_ui, seed_ui, session, show_log, split, subagent, tab,
};

/// Tab `t1`: session `s1` in `p1` and a pane `f2` following run `r1`,
/// split at `ratio`.
fn t1_grid(ratio: f32) -> GridNode {
    GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio,
        first: Box::new(pane("p1", Some("s1"))),
        second: Box::new(follow_pane("f2", "r1")),
    }
}

/// Repo `r1`; tab `t1`: session `s1` in `p1` and a pane `f2` following run
/// `r1`, split at `ratio`.
fn fixture_at(ratio: f32) -> Fixture {
    Fixture {
        repos: vec![repo("r1", "C:/r1")],
        sessions: vec![session("s1").in_repo("r1").build()],
        tabs: vec![tab("t1", &t1_grid(ratio))],
        ..Fixture::default()
    }
}

/// Run `r1`, working, with two recent actions.
fn r1() -> DispatchRunBuilder {
    dispatch_run("r1").actions(&["read a.rs", "edit b.rs"])
}

fn source() -> TranscriptSource {
    TranscriptSource::DispatchRun {
        run_id: "r1".to_owned(),
    }
}

/// The request id of the one follow of `r1` sent since the last read.
fn follow_id(h: &mut Harness<'_>) -> Option<String> {
    h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::FollowTranscript {
            source: s,
            request_id,
        } if s == source() => request_id,
        _ => None,
    })
}

/// [`fixture_at`] `ratio` on a connection with dispatch runs, `run` listed
/// and its transcript holding `entries`.
fn held_at<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    (ratio, run): (f32, DispatchRunBuilder),
    entries: Vec<ChatEntry>,
) -> Harness<'a> {
    let mut h = Harness::with(cx, dir, &fixture_at(ratio));
    h.reconnect_with_features(&[protocol::FEATURE_DISPATCH_RUNS]);
    h.send(DaemonMessage::DispatchRuns {
        runs: vec![run.build()],
    });
    let id = follow_id(&mut h);
    h.send(DaemonMessage::Transcript {
        source: source(),
        entries,
        hidden: 0,
        request_id: id,
    });
    h
}

/// [`held_at`] a half-width split with run [`r1`].
fn held<'a>(cx: &'a mut TestAppContext, dir: &TestDir, entries: Vec<ChatEntry>) -> Harness<'a> {
    held_at(cx, dir, (0.5, r1()), entries)
}

fn answer(id: &str, text: &str) -> ChatEntry {
    ChatEntry::Answer {
        id: id.to_owned(),
        text: text.to_owned(),
        live: false,
    }
}

fn tool(id: &str, summary: &str, result: Option<&str>) -> ChatEntry {
    ChatEntry::Tool {
        id: id.to_owned(),
        name: "Bash".to_owned(),
        summary: summary.to_owned(),
        input: String::new(),
        result: result.map(|text| ToolOutcome {
            text: text.to_owned(),
            is_error: false,
        }),
        parent_id: None,
        tail_paths: Vec::new(),
        kind: ToolKind::Run,
        script: None,
    }
}

/// Seven output lines: a log draws five and a count, an open card all.
const SEVEN: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7";

fn lines(h: &mut Harness<'_>) -> Vec<String> {
    h.root(|root, _| root.dispatch_view_lines("f2"))
}

/// Whether call `t1`'s output is open: the log's lines show all seven
/// output lines and `show less` rather than five and a count.
fn t1_open(h: &mut Harness<'_>) -> bool {
    lines(h).len() == 9
}

/// Whether an element tagged `selector` was painted.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    h.cx.run_until_parked_with_frame();
    h.cx.debug_bounds(selector).is_some()
}

/// Switches pane `f2` to Chat from its header.
fn show_chat(h: &mut Harness<'_>) {
    h.click_on("transcript-chat-f2");
    h.cx.run_until_parked_with_frame();
}

/// Switches pane `f2` to Chat and the global chat mode to Comfortable, so
/// each call draws as its own card.
fn show_cards(h: &mut Harness<'_>) {
    show_chat(h);
    if h.root(|root, _| root.chat_mode()) == ChatMode::Compact {
        h.click_on("chat-compact-f2");
    }
}

/// The first point in the element tagged `row` that pane `f2` maps to a
/// byte in `bytes` of unit `unit` of entry `entry`, with that byte.
fn on_text(
    h: &mut Harness<'_>,
    row: &str,
    (entry, unit): (&str, u32),
    bytes: std::ops::Range<usize>,
) -> (Point<Pixels>, usize) {
    h.cx.run_until_parked_with_frame();
    let bounds = h.bounds(row);
    let mut found = None;
    let mut y = bounds.top() + px(1.0);
    while found.is_none() && y < bounds.bottom() {
        let mut x = bounds.left() + px(1.0);
        while found.is_none() && x < bounds.right() {
            let at = point(x, y);
            let hit = h.root(|root, _| root.transcript_hit("f2", at));
            if let Some((hit_entry, hit_unit, byte)) = hit
                && hit_entry == entry
                && hit_unit == unit
                && bytes.contains(&byte)
            {
                found = Some((at, byte));
            }
            x += px(1.0);
        }
        y += px(2.0);
    }
    found.expect("the row draws those bytes")
}

/// `count` clicks at `at` as the platform sends them: a left press and
/// release with click count 1, then 2, up to `count`.
fn clicks(h: &mut Harness<'_>, at: Point<Pixels>, count: usize) {
    for click_count in 1..=count {
        h.cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        h.cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
        h.cx.run_until_parked_with_frame();
    }
}

/// The text pane `f2`'s transcript selection copies.
fn selected(h: &mut Harness<'_>) -> String {
    h.cx.run_until_parked_with_frame();
    h.root(|root, _| root.transcript_selected_text("f2"))
}

/// Ctrl+C over a cleared clipboard, and what it then holds.
fn ctrl_c(h: &mut Harness<'_>) -> Option<String> {
    h.set_clipboard("other");
    h.keys("ctrl-c");
    h.clipboard()
}

fn ctrl() -> Modifiers {
    support::secondary_key()
}

/// Writes `rel` under `root`; returns the path a link to it resolves to.
fn write_file(root: &Path, rel: &str) -> PathBuf {
    let path = root.join(rel);
    let parent = path.parent().expect("a file has a parent folder");
    std::fs::create_dir_all(parent).expect("create the file's folder");
    std::fs::write(&path, "x\n").expect("write the file");
    let resolved = std::fs::canonicalize(&path).expect("canonicalize the file");
    let text = resolved.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

/// Clicks down the left of the element tagged `selector` until something
/// opens; what opened, nothing when no click did.
fn click_until_opened(h: &mut Harness<'_>, selector: &str) -> Vec<Opened> {
    let bounds = h.bounds(selector);
    let bottom = bounds.bottom().min(bounds.top() + px(60.0));
    let mut y = bounds.top() + px(2.0);
    while y < bottom {
        let mut x = bounds.left() + px(2.0);
        while x < bounds.left() + px(160.0) {
            h.click(point(x, y), Modifiers::none());
            let opened = h.opened();
            if !opened.is_empty() {
                return opened;
            }
            x += px(4.0);
        }
        y += px(4.0);
    }
    Vec::new()
}

/// [`held_at`] a half-width split with run `r1` working in a worktree
/// under `dir` whose main checkout holds the same `rel`; also returns the
/// worktree's file.
fn run_with_file<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    rel: &str,
    entries: Vec<ChatEntry>,
) -> (Harness<'a>, PathBuf) {
    let (worktree, main) = (dir.path().join("wt"), dir.path().join("main"));
    let file = write_file(&worktree, rel);
    write_file(&main, rel);
    let run = r1()
        .worktree(&worktree.to_string_lossy())
        .main_checkout(&main.to_string_lossy());
    (held_at(cx, dir, (0.5, run), entries), file)
}

/// Tab `t1`: session `s1`, working in `dir`, in `p1` and a pane `f2`
/// following its subagent `a1`, whose transcript holds `entries`.
fn subagent_held<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    entries: Vec<ChatEntry>,
) -> Harness<'a> {
    let s1 = session("s1")
        .shell(&dir.path().to_string_lossy())
        .subagents(vec![subagent("a1")])
        .build();
    let fixture = Fixture {
        sessions: vec![s1],
        tabs: vec![tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("s1")),
                follow_subagent_pane("f2", "s1", "a1"),
            ),
        )],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.sent();
    h.reconnect_with_features(&[]);
    let of = TranscriptSource::Subagent {
        session_id: "s1".to_owned(),
        agent_id: "a1".to_owned(),
    };
    let id = h.sent().into_iter().find_map(|msg| match msg {
        ClientMessage::FollowTranscript { source, request_id } if source == of => request_id,
        _ => None,
    });
    h.send(DaemonMessage::Transcript {
        source: of,
        entries,
        hidden: 0,
        request_id: id,
    });
    h
}

#[gpui::test]
fn the_chat_log_switch_shows_on_run_and_subagent_panes_and_starts_in_chat(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1")
        .in_repo("r1")
        .subagents(vec![subagent("a1")])
        .build();
    let fixture = Fixture {
        repos: vec![repo("r1", "C:/r1")],
        sessions: vec![s1],
        tabs: vec![tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("s1")),
                split(
                    SplitDirection::Vertical,
                    follow_pane("f2", "r1"),
                    follow_subagent_pane("f3", "s1", "a1"),
                ),
            ),
        )],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.reconnect_with_features(&[protocol::FEATURE_DISPATCH_RUNS]);
    h.send(DaemonMessage::DispatchRuns {
        runs: vec![r1().build()],
    });
    let id = follow_id(&mut h);
    h.send(DaemonMessage::Transcript {
        source: source(),
        entries: vec![tool("t1", "ls", Some("a.rs"))],
        hidden: 0,
        request_id: id,
    });

    for pane in ["f2", "f3"] {
        for segment in ["transcript-chat", "transcript-log"] {
            let selector = format!("{segment}-{pane}");
            assert!(drawn(&mut h, &selector), "{pane} offers {selector}");
        }
        let compact = format!("chat-compact-{pane}");
        assert!(drawn(&mut h, &compact), "{pane} offers Compact in Chat");
    }
    assert_eq!(
        h.root(|root, _| root.pane_transcript_view("f2")),
        TranscriptView::Chat,
        "the run pane starts in Chat"
    );
    assert!(!drawn(&mut h, "transcript-call-f2-t1"), "with no log lines");
    assert!(
        !drawn(&mut h, "transcript-chat-p1"),
        "a session pane has no transcript switch"
    );
}

#[gpui::test]
fn chat_mode_draws_chat_rows_and_no_composer_tail_or_show_all(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut cut = tool("t1", "ls", Some("a.rs\n\u{2026} 40 more characters"));
    if let ChatEntry::Tool { tail_paths, .. } = &mut cut {
        tail_paths.push("C:/r1/a.log".to_owned());
    }
    let mut h = held(cx, &dir, vec![answer("a1", "Looking."), cut]);

    show_chat(&mut h);
    h.click_on("chat-row-f2-t1");

    assert!(drawn(&mut h, "chat-row-f2-t1"), "the call draws as a card");
    assert!(drawn(&mut h, "chat-row-f2-a1"), "the answer as a chat row");
    assert!(
        !drawn(&mut h, "transcript-call-f2-t1"),
        "and the log's call line is gone"
    );
    for selector in [
        "chat-composer",
        "chat-send",
        "chat-tail-t1-0",
        "chat-show-all-t1",
    ] {
        assert!(!drawn(&mut h, selector), "a transcript draws no {selector}");
    }
}

#[gpui::test]
fn compact_shows_only_in_chat_and_toggles_the_global_chat_mode(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let calls = vec![
        tool("t1", "ls", Some("a")),
        tool("t2", "pwd", Some("b")),
        tool("t3", "date", Some("c")),
    ];
    let mut h = held(cx, &dir, calls);
    show_log(&mut h, "f2");
    assert!(!drawn(&mut h, "chat-compact-f2"), "Log offers no Compact");
    assert_eq!(h.root(|root, _| root.chat_mode()), ChatMode::Compact);

    show_chat(&mut h);

    assert!(drawn(&mut h, "chat-compact-f2"), "Chat offers Compact");
    assert!(
        drawn(&mut h, "chat-run-f2-t1"),
        "Compact folds the three calls into one line"
    );
    assert!(!drawn(&mut h, "chat-row-f2-t2"), "with no card of its own");

    h.click_on("chat-compact-f2");

    assert_eq!(
        h.root(|root, _| root.chat_mode()),
        ChatMode::Comfortable,
        "the global mode toggles"
    );
    assert!(!drawn(&mut h, "chat-run-f2-t1"), "the run line is gone");
    for card in ["chat-row-f2-t1", "chat-row-f2-t2", "chat-row-f2-t3"] {
        assert!(drawn(&mut h, card), "{card} draws as its own card");
    }
}

#[gpui::test]
fn a_chat_mode_card_opens_on_a_click_and_not_on_a_drag(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls", Some(SEVEN))]);
    show_cards(&mut h);
    let card = h.bounds("chat-row-f2-t1");
    let from = point(card.left() + px(6.0), card.center().y);
    let to = point(card.right() - px(6.0), card.center().y);

    h.drag(from, to, [Modifiers::none(); 2]);
    assert!(!t1_open(&mut h), "a drag across the card leaves it closed");

    h.click_on("chat-row-f2-t1");
    assert!(t1_open(&mut h), "a click opens it");

    h.click_on("chat-tool-header-f2-t1");
    assert!(!t1_open(&mut h), "a second click closes it");
}

#[gpui::test]
fn a_double_click_on_a_chat_mode_card_leaves_it_as_it_was(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls -la", Some(SEVEN))]);
    show_cards(&mut h);
    let (at, _) = on_text(&mut h, "chat-row-f2-t1", ("t1", 0), 2..4);

    clicks(&mut h, at, 2);

    assert!(!t1_open(&mut h), "the double click leaves the card closed");
}

/// Tool call `t1` whose Result's first line is [`RESULT_LINE`].
const RESULT: &str = "alpha bravo charlie\ndelta echo";
/// The first line of [`RESULT`].
const RESULT_LINE: &str = "alpha bravo charlie";

/// Whether call `t1`'s card is open: its Result section is drawn.
fn t1_card_open(h: &mut Harness<'_>) -> bool {
    drawn(h, "chat-tool-result-section-t1")
}

/// The first point in call `t1`'s open Result that pane `f2` maps to a
/// byte in `bytes` of the Result's text, with that byte.
fn on_result(h: &mut Harness<'_>, bytes: std::ops::Range<usize>) -> (Point<Pixels>, usize) {
    h.cx.run_until_parked_with_frame();
    let bounds = h.bounds("chat-tool-result-section-t1");
    let mut found = None;
    let mut y = bounds.top() + px(1.0);
    while found.is_none() && y < bounds.bottom() {
        let mut x = bounds.left() + px(1.0);
        while found.is_none() && x < bounds.right() {
            let at = point(x, y);
            if let Some((entry, unit, byte)) = h.root(|root, _| root.transcript_hit("f2", at))
                && entry == "t1"
                && unit > 0
                && bytes.contains(&byte)
            {
                found = Some((at, byte));
            }
            x += px(1.0);
        }
        y += px(2.0);
    }
    found.expect("the Result draws those bytes")
}

#[gpui::test]
fn a_double_click_in_an_open_cards_result_keeps_it_open_and_selects_a_word(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls -la", Some(RESULT))]);
    show_cards(&mut h);
    h.click_on("chat-row-f2-t1");
    assert!(t1_card_open(&mut h), "a click on the closed card opens it");
    let (at, _) = on_result(&mut h, 6..11);

    clicks(&mut h, at, 2);

    assert!(
        t1_card_open(&mut h),
        "the double click leaves the card open"
    );
    assert_eq!(selected(&mut h), "bravo", "and selects the word under it");
}

#[gpui::test]
fn shift_click_in_an_open_card_extends_the_selection_and_leaves_the_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls -la", Some(RESULT))]);
    show_cards(&mut h);
    h.click_on("chat-row-f2-t1");
    assert!(t1_card_open(&mut h), "a click on the closed card opens it");
    let (from, start) = on_result(&mut h, 6..8);
    let (to, _) = on_result(&mut h, 9..11);
    let (far, end) = on_result(&mut h, 13..16);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::none()
    };
    h.drag(from, to, [Modifiers::none(); 2]);

    h.click(far, shift);

    assert!(
        t1_card_open(&mut h),
        "a Shift+click in the Result leaves the card"
    );
    assert_eq!(
        selected(&mut h),
        &RESULT_LINE[start..end],
        "the selection runs to it"
    );

    let (header, _) = on_text(&mut h, "chat-row-f2-t1", ("t1", 0), 0..2);
    h.click(header, shift);
    assert!(
        t1_card_open(&mut h),
        "a Shift+click on the header leaves the card"
    );
}

#[gpui::test]
fn a_double_click_on_a_compact_run_line_leaves_it_as_it_was(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let calls = vec![
        tool("t1", "ls", Some("a")),
        tool("t2", "pwd", Some("b")),
        tool("t3", "date", Some("c")),
    ];
    let mut h = held(cx, &dir, calls);
    show_chat(&mut h);
    assert_eq!(h.root(|root, _| root.chat_mode()), ChatMode::Compact);
    let at = h.bounds("chat-run-f2-t1").center();

    clicks(&mut h, at, 2);
    assert!(
        !drawn(&mut h, "chat-row-f2-t2"),
        "the double click leaves the run closed"
    );

    h.click(at, Modifiers::none());
    assert!(drawn(&mut h, "chat-row-f2-t2"), "a single click opens it");
}

#[gpui::test]
fn a_chat_mode_drag_then_ctrl_c_copies_the_text(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let three = "- alpha bravo\n- charlie delta\n- echo foxtrot";
    let mut h = held(
        cx,
        &dir,
        vec![answer("a1", three), tool("t1", "ls", Some("a.rs"))],
    );
    show_chat(&mut h);
    let (from, start) = on_text(&mut h, "chat-row-f2-a1", ("a1", 0), 8..10);
    let (to, end) = on_text(&mut h, "chat-row-f2-a1", ("a1", 2), 7..9);

    h.drag(from, to, [Modifiers::none(); 2]);

    let rows = ["alpha bravo", "charlie delta", "echo foxtrot"];
    let expected = format!("{}\n{}\n{}", &rows[0][start..], rows[1], &rows[2][..end]);
    assert_eq!(ctrl_c(&mut h), Some(expected));
}

#[gpui::test]
fn ctrl_click_on_a_path_in_a_chat_mode_card_resolves_against_the_runs_worktree(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let entries = vec![tool("t1", "cat docs/notes.md", Some("x"))];
    let (mut h, file) = run_with_file(cx, &dir, "docs/notes.md", entries);
    show_cards(&mut h);
    let (at, _) = on_text(&mut h, "chat-row-f2-t1", ("t1", 0), 6..10);

    h.click(at, ctrl());

    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(file)],
        "the worktree's file, not the main checkout's"
    );
    assert!(!t1_open(&mut h), "and the card stays closed");
}

#[gpui::test]
fn a_chat_mode_answer_file_link_resolves_against_the_runs_worktree(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let entries = vec![answer("a1", "see [a](src/a.rs)")];
    let (mut h, file) = run_with_file(cx, &dir, "src/a.rs", entries);
    show_chat(&mut h);

    assert_eq!(
        click_until_opened(&mut h, "chat-row-f2-a1"),
        [Opened::DefaultApp(file)],
        "the worktree's file, not the main checkout's"
    );
}

#[gpui::test]
fn a_chat_mode_answer_file_link_resolves_against_the_subagents_session_folders(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "docs/notes.md");
    let mut h = subagent_held(cx, &dir, vec![answer("a1", "see [n](docs/notes.md)")]);
    show_chat(&mut h);

    assert_eq!(
        click_until_opened(&mut h, "chat-row-f2-a1"),
        [Opened::DefaultApp(file)],
        "the path resolved against s1's folder"
    );
}

#[gpui::test]
fn chat_mode_keeps_the_stats_line_and_the_ended_note(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![answer("a1", "Done.")]);
    show_chat(&mut h);
    assert!(drawn(&mut h, "dispatch-stats-f2"), "the stats line draws");

    h.send(DaemonMessage::DispatchRunRemoved {
        run_id: "r1".to_owned(),
    });

    assert!(drawn(&mut h, "dispatch-stats-f2"), "the stats line stays");
    assert!(drawn(&mut h, "dispatch-ended-f2"), "the ended note draws");
    assert!(drawn(&mut h, "chat-row-f2-a1"), "over the chat rows");
}

#[gpui::test]
fn switching_back_to_log_draws_the_log_and_clears_the_selection(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let three = "- alpha bravo\n- charlie delta\n- echo foxtrot";
    let mut h = held(
        cx,
        &dir,
        vec![answer("a1", three), tool("t1", "ls", Some("a.rs"))],
    );
    show_chat(&mut h);
    let (from, _) = on_text(&mut h, "chat-row-f2-a1", ("a1", 0), 8..10);
    let (to, _) = on_text(&mut h, "chat-row-f2-a1", ("a1", 2), 7..9);
    h.drag(from, to, [Modifiers::none(); 2]);
    assert!(!selected(&mut h).is_empty(), "the drag selects");

    h.click_on("transcript-log-f2");

    assert!(drawn(&mut h, "transcript-call-f2-t1"), "the log draws");
    assert!(!drawn(&mut h, "chat-row-f2-a1"), "the chat rows are gone");
    assert_eq!(selected(&mut h), "", "the selection is cleared");
}

#[gpui::test]
fn a_narrow_follow_pane_offers_chat_and_log_in_its_overflow_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held_at(cx, &dir, (0.85, r1()), vec![answer("a1", "Done.")]);
    assert!(
        h.root(|root, cx| root.pane_header_collapsed("f2", cx)),
        "the narrow follow pane collapses its header"
    );

    h.click_on("pane-overflow-f2");

    let rows = h.root(RootView::pane_overflow_menu_rows);
    let at = |row: &str| rows.iter().position(|r| r == row);
    let (chat, log) = (
        at("pane-overflow-f2-transcript-chat"),
        at("pane-overflow-f2-transcript-log"),
    );
    assert!(
        chat.is_some() && log.is_some(),
        "the menu lists Chat and Log: {rows:?}"
    );
    assert!(chat < log, "Chat first: {rows:?}");
    assert!(
        log < at("pane-overflow-f2-split-right"),
        "before the split rows: {rows:?}"
    );

    h.click_on("pane-overflow-f2-transcript-chat");

    assert!(drawn(&mut h, "chat-row-f2-a1"), "the row shows Chat");
}

/// How pane `f2` draws its transcript.
fn f2_view(h: &mut Harness<'_>) -> TranscriptView {
    h.root(|root, _| root.pane_transcript_view("f2"))
}

/// The `transcript_views` the window last saved.
fn saved_views(dir: &TestDir) -> serde_json::Value {
    saved_ui(dir)["transcript_views"].clone()
}

#[gpui::test]
fn a_follow_pane_opens_in_chat(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let entries = vec![answer("a1", "Looking."), tool("t1", "ls", Some("a.rs"))];
    let mut h = held(cx, &dir, entries);

    assert_eq!(f2_view(&mut h), TranscriptView::Chat);
    assert!(
        drawn(&mut h, "chat-row-f2-a1"),
        "the answer draws as a chat row"
    );
    assert!(
        !drawn(&mut h, "transcript-call-f2-t1"),
        "and the call has no log line"
    );
}

#[gpui::test]
fn a_panes_log_choice_survives_a_restart(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls", Some("a.rs"))]);
    h.click_on("transcript-log-f2");
    assert_eq!(saved_views(&dir), json!({ "f2": "log" }), "saved at once");
    drop(h);

    let mut h = held(cx, &dir, vec![tool("t1", "ls", Some("a.rs"))]);
    assert_eq!(
        f2_view(&mut h),
        TranscriptView::Log,
        "a fresh client opens f2 in Log"
    );
    assert!(drawn(&mut h, "transcript-call-f2-t1"), "drawing its log");

    h.click_on("transcript-chat-f2");
    assert_eq!(saved_views(&dir), json!({}), "Chat is never written");
}

#[gpui::test]
fn a_save_before_the_layout_arrives_keeps_the_saved_choices(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "transcript_views": { "f2": "log", "f9": "log" } }),
    );
    let mut h = Harness::open(cx, &dir);

    show_log(&mut h, "f8");
    assert_eq!(
        saved_views(&dir),
        json!({ "f2": "log", "f8": "log", "f9": "log" }),
        "no pane counts as closed before the layout arrives"
    );

    h.load(&fixture_at(0.5));
    assert_eq!(f2_view(&mut h), TranscriptView::Log, "f2 opens in its Log");
}

#[gpui::test]
fn a_closed_panes_choice_is_dropped_at_the_next_save(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls", Some("a.rs"))]);
    show_log(&mut h, "f2");
    assert_eq!(saved_views(&dir), json!({ "f2": "log" }));

    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &pane("p1", Some("s1"))),
    });
    h.click_on("sidebar-view-tabs");

    assert_eq!(saved_views(&dir), json!({}), "f2 is in no tab");
}

#[gpui::test]
fn a_closed_tabs_follow_choice_survives_its_undo(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = held(cx, &dir, vec![tool("t1", "ls", Some("a.rs"))]);
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t2", &pane("p9", None)),
    });
    h.click_on("tab-t1");
    show_log(&mut h, "f2");
    assert_eq!(saved_views(&dir), json!({ "f2": "log" }));
    // A stopped session leaves the close no dialog: its first click arms
    // and its second closes.
    h.send(DaemonMessage::SessionUpdated {
        session: session("s1").status("stopped").build(),
        request_id: None,
    });
    h.click_on("tab-close-t1");
    h.click_on("tab-close-t1");

    let id = h
        .root(|root, _| root.undo_entries().first().map(|entry| entry.id))
        .expect("the close offers an undo");
    h.send(DaemonMessage::TabRemoved {
        tab_id: "t1".to_owned(),
    });
    h.click_on("sidebar-view-tabs");
    assert_eq!(
        saved_views(&dir),
        json!({ "f2": "log" }),
        "an undo entry still holds the tab, so f2's choice stays"
    );

    h.click_on(&format!("undo-action-{id}"));
    h.send(DaemonMessage::TabUpdated {
        tab: tab("t1", &t1_grid(0.5)),
    });
    assert_eq!(
        f2_view(&mut h),
        TranscriptView::Log,
        "the follow pane comes back drawing its Log"
    );
}
