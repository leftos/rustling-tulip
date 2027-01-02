//! Specs of the links and the long lines of a gate log tab that reads a view:
//! a path or a web address in a line opens on a click, a relative path from
//! the run's folder or one above it, a builder's path as the repo's own, and
//! the text of every row scrolls sideways under its margin. Every line here
//! is made up.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use gpui::{
    Modifiers, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, point, px, size,
};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_FOLDER_FETCH, FEATURE_GATE_LOG_TAIL,
    FEATURE_GATE_LOG_VIEW, FEATURE_GATE_STATE, FEATURE_HOST_PATHS, FollowSource, GateLogLine,
    GateLogLineKind, GateLogStage, GateLogStageKind, GateState, TabContent, TabEntry,
};

use crate::support::{
    Fixture, Harness, Opened, REMOTE, TestDir, gate_state_full, gate_state_msg, saved_remote,
    saved_remote_over,
};

const FEATURES: [&str; 5] = [
    FEATURE_GATE_STATE,
    FEATURE_GATE_LOG_TAIL,
    FEATURE_GATE_LOG_VIEW,
    FEATURE_HOST_PATHS,
    FEATURE_FOLDER_FETCH,
];

/// The pid and the slot start of the run the tab reads.
type Run = (u32, DateTime<Utc>);

/// A gate state whose heavy-0 run was started in `cwd`, and that run.
fn running_in(dir: &TestDir, cwd: Option<&str>) -> (GateState, Run) {
    let mut state = gate_state_full("BOX", &dir.path().join("gate.log"));
    let claim = state.pools[0].slots[0].claim.as_mut();
    let claim = claim.expect("heavy-0 holds a claim");
    claim.cwd = cwd.map(str::to_owned);
    let run = claim.pid.zip(claim.started);
    let run = run.expect("the claim names its run");
    (state, run)
}

/// Gate log tab `g1` of `run` on `host`, This PC when none.
fn gate_tab((pid, started): Run, host: Option<&str>) -> DaemonMessage {
    DaemonMessage::TabUpdated {
        tab: TabEntry {
            id: "g1".to_owned(),
            name: "cargo nextest run".to_owned(),
            content: TabContent::Follow {
                source: FollowSource::GateLog { pid, started },
                host: host.map(str::to_owned),
            },
            created_at: Utc::now(),
            picked_layout: None,
        },
    }
}

/// The lines `texts` of `run`'s log from line `first` on, which end it; a
/// reset when they start it.
fn lines((pid, started): Run, first: u64, texts: &[&str]) -> DaemonMessage {
    let line = |text: &&str| GateLogLine {
        at_ms: 0,
        kind: GateLogLineKind::Command,
        text: (*text).to_owned(),
    };
    DaemonMessage::GateLogLines {
        pid,
        started,
        first,
        lines: texts.iter().map(line).collect(),
        total: first + texts.len() as u64,
        reset: first == 0,
        request_id: None,
    }
}

/// Tab `g1` of a run of This PC's started in `cwd`, whose log is `texts`,
/// shown in a wide window.
fn shown<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    cwd: Option<&Path>,
    texts: &[&str],
) -> (Harness<'a>, Run) {
    let mut h = Harness::with(cx, dir, &Fixture::default());
    h.cx.simulate_resize(size(px(1600.0), px(800.0)));
    let cwd = cwd.map(|cwd| cwd.to_string_lossy().into_owned());
    let (state, run) = running_in(dir, cwd.as_deref());
    h.reconnect_with_features(&FEATURES);
    h.send(gate_state_msg(Some(state)));
    h.load(&Fixture::default());
    h.send(gate_tab(run, None));
    h.click_on("tab-g1");
    h.send(lines(run, 0, texts));
    h.cx.run_until_parked_with_frame();
    (h, run)
}

fn write_file(root: &Path, rel: &str) -> PathBuf {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    std::fs::write(&path, "made up\n").expect("write the file");
    path
}

/// Points along row `number`, near enough to each other that one lies on any
/// link.
fn along(h: &mut Harness<'_>, number: u64) -> Vec<Point<Pixels>> {
    let row = h.bounds(&format!("gate-log-row-g1-{number}"));
    assert!(row.size.width > px(0.0), "row {number} is drawn");
    let steps = std::iter::successors(Some(row.left() + px(2.0)), |x| Some(*x + px(20.0)));
    steps
        .take_while(|x| *x < row.right())
        .map(|x| point(x, row.center().y))
        .collect()
}

/// Clicks along row `number` until a click opens something; what it opened.
fn click_row(h: &mut Harness<'_>, number: u64) -> Vec<Opened> {
    for at in along(h, number) {
        h.click(at, Modifiers::none());
        let opened = h.opened();
        if !opened.is_empty() {
            return opened;
        }
    }
    Vec::new()
}

fn at_line(path: PathBuf, line: u32) -> [Opened; 1] {
    let column = 1;
    [Opened::VsCode { path, line, column }]
}

#[gpui::test]
fn a_relative_path_opens_from_the_runs_folder(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "src/beds.rs");
    let garden = dir.path().join("garden");
    let file = write_file(&garden, "src/beds.rs");
    let text = "    thread 'roses' panicked at src/beds.rs:12";
    let (mut h, _) = shown(cx, &dir, Some(&garden), &[text]);
    assert_eq!(click_row(&mut h, 0), at_line(file, 12));
}

#[gpui::test]
fn a_path_found_only_above_the_runs_folder_opens_there(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "garden/src/beds.rs");
    let cwd = dir.path().join("garden").join("crates").join("roses");
    let (mut h, _) = shown(cx, &dir, Some(&cwd), &["  --> src/beds.rs:7"]);
    assert_eq!(click_row(&mut h, 0), at_line(file, 7));
}

#[gpui::test]
fn a_builders_path_opens_the_file_here(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/beds.rs");
    let text = r"  --> D:\gate-remote\work\garden-1a2b3c4d\src\beds.rs:12";
    let (mut h, _) = shown(cx, &dir, Some(dir.path()), &[text]);
    assert_eq!(click_row(&mut h, 0), at_line(file, 12));
}

#[gpui::test]
fn a_builders_path_never_opens_the_checkout_beside_the_worktree(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "garden/tests/beds.rs");
    let cwd = dir.path().join("garden.wt").join("fix-a").join("garden");
    std::fs::create_dir_all(&cwd).expect("make the worktree");
    let text = r"  --> D:\gate-remote\work\garden-1a2b3c4d\garden\tests\beds.rs:3";
    let (mut h, _) = shown(cx, &dir, Some(&cwd), &[text]);
    let toasted = |h: &mut Harness<'_>| h.root(|root, _| !root.toasts().is_empty());
    for at in along(&mut h, 0) {
        h.click(at, Modifiers::none());
        if toasted(&mut h) {
            break;
        }
    }
    assert_eq!(h.opened(), [], "the other checkout's file stays shut");
    assert!(toasted(&mut h), "the click says it found nothing");

    let own = write_file(&cwd, "tests/beds.rs");
    assert_eq!(click_row(&mut h, 0), at_line(own, 3));
}

/// The host paths `sent` asks about.
fn stats(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::StatHostPath { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn a_path_of_another_computers_run_is_fetched(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_remote_over(cx, &dir, &Fixture::default(), &[]);
    h.cx.simulate_resize(size(px(1600.0), px(800.0)));
    let (state, run) = running_in(&dir, Some("/home/me/garden"));
    let mut host = h.host(&saved_remote());
    host.connect_with_features(&FEATURES);
    host.send(gate_state_msg(Some(state)));
    h.send(gate_tab(run, Some(REMOTE)));
    h.click_on("tab-g1");
    h.host(&saved_remote())
        .send(lines(run, 0, &["  --> src/beds.rs:12"]));
    h.host(&saved_remote()).sent();
    h.sent();

    assert_eq!(click_row(&mut h, 0), [], "nothing opens on This PC");
    let asked = stats(&h.host(&saved_remote()).sent());
    assert_eq!(
        asked.first().map(String::as_str),
        Some("/home/me/garden/src/beds.rs")
    );
    assert_eq!(stats(&h.sent()), [""; 0], "This PC is not asked");
}

#[gpui::test]
fn a_web_address_opens_in_the_browser(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let text = "help: see https://example.com/beds for more";
    let (mut h, _) = shown(cx, &dir, None, &[text]);
    let url = "https://example.com/beds".to_owned();
    assert_eq!(click_row(&mut h, 0), [Opened::Url(url)]);
}

#[gpui::test]
fn ctrl_right_click_on_a_path_raises_the_link_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/beds.rs");
    let (mut h, _) = shown(cx, &dir, Some(dir.path()), &["  --> src/beds.rs:12"]);
    let ctrl = h.cx.update(|_, cx| Modifiers::secondary_key(cx));
    let raised = along(&mut h, 0).into_iter().any(|at| {
        h.right_click_with(at, ctrl);
        h.in_model("link-menu")
    });
    assert!(raised);
    assert_eq!(h.opened(), [], "nothing opens yet");
    h.keys("enter");
    assert_eq!(h.opened(), at_line(file, 12), "its first row opens it");
}

#[gpui::test]
fn a_run_with_no_known_folder_links_no_relative_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/beds.rs");
    let absolute = format!("  --> {}:12", file.display());
    let texts = ["  --> src/beds.rs:12", absolute.as_str()];
    let (mut h, _) = shown(cx, &dir, None, &texts);
    let marks = |h: &mut Harness<'_>, row| h.root(|root, _| root.gate_log_marks("g1", row));
    assert_eq!(marks(&mut h, 0), [""; 0]);
    assert_eq!(click_row(&mut h, 0), []);
    assert_eq!(click_row(&mut h, 1), at_line(file, 12));
}

#[gpui::test]
fn a_status_word_and_a_link_on_one_line_are_both_drawn(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let text = "error: src/beds.rs:12 is not watered";
    let (mut h, _) = shown(cx, &dir, Some(dir.path()), &[text]);
    let marks = h.root(|root, _| root.gate_log_marks("g1", 0));
    assert_eq!(marks, ["error:", "src/beds.rs:12"]);
}

/// Turns the wheel over the log by `by`, with Shift held when `shift`.
fn wheel(h: &mut Harness<'_>, by: Point<Pixels>, shift: bool) {
    let position = h.bounds("gate-log-rows-g1").center();
    h.cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(by),
        modifiers: Modifiers {
            shift,
            ..Modifiers::none()
        },
        touch_phase: TouchPhase::Moved,
        ..ScrollEvent::default()
    });
    h.cx.run_until_parked_with_frame();
}

/// Scrolls the lines as far right as they go.
fn wheel_to_the_end(h: &mut Harness<'_>) {
    wheel(h, point(px(0.0), px(-1_000_000.0)), true);
}

/// Where row `number`'s text starts, in pixels from the window's left edge.
fn text_left(h: &mut Harness<'_>, number: u64) -> f32 {
    let text = h.bounds(&format!("gate-log-text-g1-{number}"));
    assert!(text.size.width > px(0.0), "row {number}'s text is drawn");
    text.left() / px(1.0)
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() <= 2.0
}

fn long(chars: usize) -> String {
    "water the beds "
        .chars()
        .cycle()
        .take(chars - 1)
        .chain(['.'])
        .collect()
}

/// Where row 0's text is cut with a `…`, in pixels from the window's left
/// edge.
fn cut_at(h: &mut Harness<'_>) -> f32 {
    h.bounds("gate-log-text-g1-0").right() / px(1.0)
}

#[gpui::test]
fn shift_wheel_moves_the_text_of_every_row_and_not_the_margin(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = shown(cx, &dir, None, &[&long(300), "a short line"]);
    let start = text_left(&mut h, 0);
    let cut = cut_at(&mut h);
    let margin = h.bounds("gate-log-time-g1-0");
    assert!(margin.size.width > px(0.0), "the margin is drawn");
    assert!(near(text_left(&mut h, 1), start));

    wheel(&mut h, point(px(0.0), px(-100.0)), true);
    assert!(near(text_left(&mut h, 0), start - 100.0));
    assert!(near(text_left(&mut h, 1), start - 100.0));
    assert_eq!(h.bounds("gate-log-time-g1-0"), margin);
    assert!(near(cut_at(&mut h), cut), "it is still cut at the edge");

    wheel(&mut h, point(px(-50.0), px(0.0)), false);
    assert!(near(text_left(&mut h, 0), start - 150.0), "a sideways part");
}

#[gpui::test]
fn the_text_stops_at_the_longest_lines_end(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, run) = shown(cx, &dir, None, &[&long(300)]);
    wheel_to_the_end(&mut h);
    let end = text_left(&mut h, 0);
    wheel_to_the_end(&mut h);
    assert!(near(text_left(&mut h, 0), end), "and it goes no further");

    h.send(lines(run, 1, &[&long(400)]));
    wheel_to_the_end(&mut h);
    let longer = text_left(&mut h, 0);
    let advance = (end - longer) / 100.0;
    assert!(advance > 1.0, "a longer line goes further: {advance}");
    let right = h.bounds("gate-log-rows-g1").right() / px(1.0);
    let gap = right - (longer + 400.0 * advance);
    assert!((0.0..=20.0).contains(&gap), "the end is at the edge: {gap}");

    h.cx.simulate_resize(size(px(1800.0), px(800.0)));
    let wide = h.bounds("gate-log-rows-g1").right() / px(1.0);
    assert!(wide > right);
    let moved = text_left(&mut h, 0) - longer;
    assert!(near(moved, wide - right), "a wider tab clamps: {moved}");
}

#[gpui::test]
fn a_click_on_a_stage_puts_the_text_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, (pid, started)) = shown(cx, &dir, None, &[&long(300), "a short line"]);
    h.send(DaemonMessage::GateLogOutline {
        pid,
        started,
        begun_at: Some(started),
        stages: vec![GateLogStage {
            kind: GateLogStageKind::Command,
            label: None,
            line: 1,
            took_ms: 2000,
            open_since_ms: None,
        }],
        failures: Vec::new(),
        more_failures: false,
        programs: Vec::new(),
    });
    let start = text_left(&mut h, 0);
    wheel_to_the_end(&mut h);
    assert!(text_left(&mut h, 0) < start - 100.0);
    h.click_on("gate-log-stage-g1-0");
    assert!(near(text_left(&mut h, 0), start));
}

#[gpui::test]
fn a_link_is_hit_where_it_is_drawn_once_scrolled(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/beds.rs");
    let text = format!("{} at src/beds.rs:12", long(300));
    let (mut h, _) = shown(cx, &dir, Some(dir.path()), &[&text]);
    assert_eq!(click_row(&mut h, 0), [], "the path is past the edge");
    wheel_to_the_end(&mut h);
    assert_eq!(click_row(&mut h, 0), at_line(file, 12));
}

#[gpui::test]
fn a_tab_whose_lines_fit_does_not_move(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let texts = vec!["a short line"; 200];
    let (mut h, _) = shown(cx, &dir, None, &texts);
    let start = text_left(&mut h, 199);
    wheel_to_the_end(&mut h);
    wheel(&mut h, point(px(0.0), px(1000.0)), true);
    assert!(near(text_left(&mut h, 199), start));
    let following = h.root(|root, _| root.follow_tab_following("g1"));
    assert_eq!(following, Some(true), "nor do its rows");
}
