//! Activity rail and source-control panel specs: switching and folding the
//! panel, the persisted choice, status seeding and refresh, the badge, the
//! sections, the repo picker and the Settings gear.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use crate::support;

use std::time::Duration;

use gpui::{Modifiers, MouseButton, MouseExitEvent, Pixels, Point, TestAppContext, point, px};
use protocol::{ClientMessage, DaemonMessage};
use rustling_tulip_native::target::Target;
use rustling_tulip_native::{Activity, HeaderChip, HeaderChipKind, ScContext, ScPanel};
use serde_json::json;
use support::{Fixture, Harness, TestDir, pane, repo, session, tab};

const AUTO: &str = "Auto · follow active pane";
const NO_ACTIVE_PANE_TIP: &str = "No pane is focused right now — falling back to the first registered repo. Pick a session in the sidebar to follow it, or pin a repo from the picker above.";

/// A daemon status for `(repo_id, worktree)` with these staged and unstaged
/// paths.
fn status(
    repo_id: &str,
    worktree: Option<&str>,
    staged: &[&str],
    changes: &[&str],
) -> DaemonMessage {
    let files = |paths: &[&str]| {
        paths
            .iter()
            .map(|path| json!({ "path": path, "status": "M", "from_path": null }))
            .collect::<Vec<_>>()
    };
    serde_json::from_value(json!({
        "type": "repo_status",
        "repo_id": repo_id,
        "index_changes": files(staged),
        "worktree_changes": files(changes),
        "worktree_path": worktree,
    }))
    .expect("status fixture")
}

/// The status requests the client sent since the last read, as
/// `(repo_id, worktree_path)`.
fn status_requests(h: &mut Harness<'_>) -> Vec<(String, Option<String>)> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::RepoStatus {
                repo_id,
                worktree_path,
                ..
            } => Some((repo_id, worktree_path)),
            _ => None,
        })
        .collect()
}

fn main_tree(repo_id: &str) -> (String, Option<String>) {
    (repo_id.to_owned(), None)
}

fn panel(h: &mut Harness<'_>) -> ScPanel {
    h.root(|root, _| root.source_control_panel())
}

fn activity(h: &mut Harness<'_>) -> Activity {
    h.root(|root, _| root.activity())
}

fn collapsed(h: &mut Harness<'_>) -> bool {
    h.root(|root, _| root.sidebar_collapsed())
}

fn badge(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.activity_badge())
}

fn saved_ui(dir: &TestDir) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(dir.path().join("native-ui.json")).expect("native-ui.json"),
    )
    .expect("native-ui.json is JSON")
}

fn two_repos() -> Fixture {
    Fixture {
        repos: vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")],
        ..Fixture::default()
    }
}

fn plain_repo(id: &str, path: &str) -> protocol::RepoEntry {
    let mut repo = repo(id, path);
    repo.is_git = false;
    repo
}

/// The pane header's chips.
fn header_chips(h: &mut Harness<'_>, pane_id: &str) -> Vec<HeaderChip> {
    let pane_id = pane_id.to_owned();
    h.root(move |root, _| root.pane_header_parts(&pane_id))
        .expect("the pane shows a session")
        .chips
}

fn branch_chip(text: &str, tip: &str) -> HeaderChip {
    HeaderChip {
        kind: HeaderChipKind::Branch,
        text: text.to_owned(),
        tip: tip.to_owned(),
        icon: None,
    }
}

#[gpui::test]
fn a_plain_folder_repo_is_no_section_and_no_picker_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        repos: vec![repo("r1", "D:/src/r1"), plain_repo("r2", "D:/notes")],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");
    let sections = panel(&mut h).sections;
    assert_eq!(sections.len(), 1, "only the git repo gets a section");
    assert_eq!(sections[0].id, "r1::");
    assert_eq!(
        h.root(|root, _| root.sc_picker_rows().len()),
        2,
        "Auto and the git repo alone"
    );
}

#[gpui::test]
fn the_rail_switches_to_source_control_and_persists(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = two_repos();
    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(activity(&mut h), Activity::Sessions, "the default");
    assert!(h.in_model("sidebar-panel"));

    h.click_on("activity-source-control");
    assert_eq!(activity(&mut h), Activity::SourceControl);
    assert!(!collapsed(&mut h));
    assert!(!h.in_model("sidebar-panel"), "the sessions panel gave way");
    assert!(h.in_model("sc-panel"));
    let rail = h.bounds("activity-rail");
    let sc = h.bounds("sc-panel");
    assert_eq!(rail.size.width, px(52.0));
    assert_eq!(
        sc.origin.x,
        rail.right(),
        "the panel sits right of the rail"
    );
    assert_eq!(sc.size.width, px(280.0), "the sessions panel's width");
    assert_eq!(saved_ui(&dir)["activity"], json!("source_control"));
    drop(h);

    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(activity(&mut h), Activity::SourceControl, "restored");
    assert!(h.in_model("sc-panel"));
    assert_eq!(h.bounds("sc-panel").size.width, px(280.0));
}

#[gpui::test]
fn clicking_the_active_item_collapses_and_again_expands(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());

    h.click_on("activity-sessions");
    assert!(collapsed(&mut h), "the active item folds the panel");
    assert_eq!(activity(&mut h), Activity::Sessions);
    assert!(!h.in_model("sidebar-panel"));
    h.click_on("activity-sessions");
    assert!(!collapsed(&mut h), "and unfolds it");

    h.click_on("activity-source-control");
    assert_eq!(activity(&mut h), Activity::SourceControl);
    assert!(!collapsed(&mut h), "the other item switches, open");
    h.click_on("activity-source-control");
    assert!(collapsed(&mut h));

    h.click_on("activity-sessions");
    assert_eq!(activity(&mut h), Activity::Sessions);
    assert!(
        !collapsed(&mut h),
        "the other item on a folded panel switches and unfolds it"
    );
    assert!(h.in_model("sidebar-panel"));
    assert_eq!(saved_ui(&dir)["sidebar_collapsed"], json!(false));
}

/// Whether resting the mouse at `at` past the show delay draws a tooltip
/// reading `text` against the mouse there. gpui keeps what it painted
/// before, so a spec asks about a text only before it was ever drawn.
fn tip_after_rest(h: &mut Harness<'_>, at: Point<Pixels>, text: &str) -> bool {
    h.hover(at, Modifiers::none());
    h.advance(Duration::from_millis(600));
    let tip = h.bounds(&format!("tooltip={text}"));
    let slack = px(2.0);
    tip.origin.x >= px(0.0)
        && at.x >= tip.left() - slack
        && at.x <= tip.right() + slack
        && at.y >= tip.top() - slack
        && at.y <= tip.bottom() + slack
}

#[gpui::test]
fn rail_click_hides_its_tooltip(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    let at = h.center("activity-source-control");
    assert!(
        tip_after_rest(&mut h, at, "Source control — click to show (Ctrl+B)"),
        "resting on the button shows its tooltip"
    );

    h.click(at, Modifiers::none());
    assert_eq!(activity(&mut h), Activity::SourceControl);
    let collapse = "Source control — click to collapse sidebar (Ctrl+B)";
    assert!(
        !tip_after_rest(&mut h, at + point(px(1.0), px(1.0)), collapse),
        "a press puts the tooltip away while the pointer stays on the button"
    );
    let away = h.center("activity-sessions");
    h.hover(away, Modifiers::none());
    assert!(
        tip_after_rest(&mut h, at, collapse),
        "leaving the button and coming back offers it again"
    );

    let needs_you = h.center("activity-needs-you");
    h.hover(needs_you, Modifiers::none());
    h.click(needs_you, Modifiers::none());
    h.advance(Duration::from_millis(600));
    let tip = h.bounds("tooltip=Needs You — click to show (Ctrl+B)");
    assert!(
        tip.origin.x < px(0.0),
        "a press before the show delay keeps the tooltip from showing"
    );
}

#[gpui::test]
fn rail_press_with_a_move_keeps_its_tooltip_hidden(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    let at = h.center("activity-source-control");
    let jitter = at + point(px(1.0), px(1.0));
    h.hover(at, Modifiers::none());
    h.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    h.cx.simulate_mouse_move(jitter, Some(MouseButton::Left), Modifiers::none());
    h.cx.simulate_mouse_up(jitter, MouseButton::Left, Modifiers::none());
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        activity(&mut h),
        Activity::SourceControl,
        "the press clicked"
    );

    assert!(
        !tip_after_rest(
            &mut h,
            at + point(px(2.0), px(2.0)),
            "Source control — click to collapse sidebar (Ctrl+B)"
        ),
        "a move on the button while it is held does not count as leaving it"
    );
}

#[gpui::test]
fn rail_tip_returns_after_the_pointer_leaves_the_window(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    let at = h.center("activity-source-control");
    h.hover(at, Modifiers::none());
    h.click(at, Modifiers::none());
    assert_eq!(activity(&mut h), Activity::SourceControl);

    h.cx.simulate_event(MouseExitEvent {
        position: at,
        pressed_button: None,
        modifiers: Modifiers::none(),
    });
    h.cx.run_until_parked_with_frame();
    assert!(
        tip_after_rest(
            &mut h,
            at,
            "Source control — click to collapse sidebar (Ctrl+B)"
        ),
        "leaving the window lifts the press's hold on the tooltip"
    );
}

#[gpui::test]
fn ctrl_b_toggles_the_panel_and_keeps_the_rail(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.repos = vec![repo("r1", "D:/src/r1")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.click_on("activity-source-control");
    let sc = h.bounds("sc-panel");
    h.click(
        point(sc.center().x, sc.bottom() - px(10.0)),
        Modifiers::none(),
    );

    h.keys("ctrl-b");
    assert!(collapsed(&mut h), "folded");
    assert_eq!(
        activity(&mut h),
        Activity::SourceControl,
        "Ctrl+B leaves the choice alone"
    );
    assert!(!h.in_model("sc-panel"));
    let rail = h.bounds("activity-rail");
    assert_eq!((rail.origin.x, rail.size.width), (px(0.0), px(52.0)));
    let item = h.center("activity-source-control");
    assert!(rail.contains(&item), "the rail still holds its items");

    assert!(
        h.sent_input("s1").is_empty(),
        "Ctrl+B outside the terminal is no input"
    );

    h.keys("ctrl-b");
    assert_eq!(
        h.sent_input("s1"),
        [0x02],
        "folding handed the keyboard to the terminal, which takes Ctrl+B"
    );
    assert!(collapsed(&mut h));
    h.click_on("activity-source-control");
    assert!(!collapsed(&mut h), "shown again");
    assert_eq!(activity(&mut h), Activity::SourceControl);
}

#[gpui::test]
fn repos_are_seeded_with_a_main_tree_status_request(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = two_repos();
    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(
        status_requests(&mut h),
        [main_tree("r1"), main_tree("r2")],
        "one main-tree request per repo, with the panel not even shown"
    );

    h.send(DaemonMessage::Repos {
        repos: fixture.repos.clone(),
    });
    assert!(
        status_requests(&mut h).is_empty(),
        "a request out is not repeated"
    );

    h.send(status("r1", None, &[], &[]));
    h.send(DaemonMessage::Repos {
        repos: fixture.repos.clone(),
    });
    assert!(
        status_requests(&mut h).is_empty(),
        "a loaded status is not asked for again"
    );
}

#[gpui::test]
fn a_focused_worktree_session_requests_its_worktree_status(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").worktree("r1").build());
    fixture.repos = vec![repo("r1", "D:/src/r1")];
    let mut h = Harness::with(cx, &dir, &fixture);

    let mut requests = status_requests(&mut h);
    requests.sort();
    assert_eq!(
        requests,
        [
            main_tree("r1"),
            ("r1".to_owned(), Some("C:/wt/x".to_owned()))
        ],
        "the worktree for the section, the main tree for the badge"
    );
    h.pty_raw("s1", b"output");
    assert!(
        status_requests(&mut h).is_empty(),
        "terminal output asks for no status"
    );
    h.click_on("activity-source-control");
    let sections = panel(&mut h).sections;
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].id, "r1::C:/wt/x");
    assert_eq!(
        (sections[0].repo.as_str(), sections[0].branch.as_deref()),
        ("r1", Some("wt/x"))
    );
}

#[gpui::test]
fn a_shell_following_its_cwd_shows_the_repo_it_entered(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(
        session("s1")
            .members(&[("r1", "main", "D:/src/r1")])
            .shell("D:/src/r2/sub")
            .build(),
    );
    fixture.repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");

    let followed = panel(&mut h).sections;
    assert_eq!(
        followed.len(),
        1,
        "the repo the shell entered alone, not its member"
    );
    assert_eq!(followed[0].id, "r2::");
    assert_eq!(followed[0].repo, "r2");
    assert_eq!(
        header_chips(&mut h, "p1"),
        [branch_chip("r2", "D:/src/r2")],
        "the header names the repo the shell is in, with no branch it does not own"
    );

    h.send(DaemonMessage::SessionUpdated {
        session: session("s1")
            .members(&[("r1", "main", "D:/src/r1")])
            .shell("D:/scratch")
            .build(),
        request_id: None,
    });
    let back = panel(&mut h).sections;
    assert_eq!(back.len(), 1);
    assert_eq!(
        back[0].id, "r1::",
        "a cwd outside every repo leaves its own member"
    );
    assert_eq!(back[0].branch.as_deref(), Some("main"));
    assert_eq!(
        header_chips(&mut h, "p1"),
        [branch_chip("r1:main", "r1:main\nD:/src/r1")],
        "and the header its member back"
    );
}

/// The tailnet host the remote specs connect beside This PC.
const REMOTE: &str = "box.rt1815.ts.net";

fn remote() -> Target {
    Target::tailnet(REMOTE, None)
}

#[gpui::test]
fn member_less_shell_following_a_repo_shows_it_without_the_picker(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").shell("D:/scratch").build());
    fixture.repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");
    h.click_on("sc-picker");
    h.click_on("sc-picker-r1");
    let pinned = panel(&mut h);
    assert_eq!(pinned.sections[0].id, "r1::");
    assert_eq!(
        pinned.context.as_ref().map(|context| context.text.as_str()),
        Some("r1 · pinned"),
        "a shell outside every repo browses the pin"
    );

    h.send(DaemonMessage::SessionUpdated {
        session: session("s1").shell("D:/src/r2/sub").build(),
        request_id: None,
    });
    let followed = panel(&mut h);
    assert_eq!(
        followed.sections[0].id, "r2::",
        "the repo the shell entered, not the pin"
    );
    assert_eq!(
        followed
            .context
            .as_ref()
            .map(|context| context.text.as_str()),
        Some("sub · 1 repo"),
        "the context line reads as a one-repo session's, not a pin's"
    );
    assert_eq!(
        followed.context.as_ref().and_then(|c| c.tooltip),
        None,
        "no falling-back tooltip when nothing falls back"
    );
    assert_eq!(
        followed.picker, None,
        "picking a repo would change nothing on screen"
    );
}

#[gpui::test]
fn shell_entering_a_non_git_folder_keeps_its_member_section(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(
        session("s1")
            .members(&[("app", "main", "D:/src/app")])
            .shell("D:/src/app")
            .build(),
    );
    fixture.repos = vec![
        repo("r2", "D:/src/r2"),
        repo("app", "D:/src/app"),
        plain_repo("notes", "D:/notes"),
    ];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");
    assert_eq!(panel(&mut h).sections[0].id, "app::");

    h.send(DaemonMessage::SessionUpdated {
        session: session("s1")
            .members(&[("app", "main", "D:/src/app")])
            .shell("D:/notes/x")
            .build(),
        request_id: None,
    });
    let sections = panel(&mut h).sections;
    assert_eq!(
        sections.len(),
        1,
        "a plain folder has no git surface to follow"
    );
    assert_eq!(sections[0].id, "app::", "its own member stays");
    assert_eq!(sections[0].repo, "app");
    assert_eq!(
        panel(&mut h).picker,
        None,
        "a member's session still hides the picker"
    );
}

#[gpui::test]
fn remote_member_less_shell_follows_its_hosts_repo(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = Fixture {
        repos: vec![repo("r1", "D:/src/r1")],
        sessions: vec![session("a1").in_repo("r1").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("a1"))),
            tab("t2", &pane("p2", Some("b1"))),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, &dir, &fixture);
    let mut host = h.host(&remote());
    host.connect();
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r9", "D:/remote/r9")],
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![session("b1").shell("D:/remote/r9/src").build()],
    });
    h.click_on("activity-source-control");
    assert_eq!(
        panel(&mut h).sections[0].id,
        "r1::",
        "This PC's session shows This PC's tree"
    );

    h.click_on("tab-t2");
    let sections = panel(&mut h).sections;
    assert_eq!(
        sections[0].id, "r9::",
        "the remote shell follows its own host's repo"
    );
    assert_eq!(
        panel(&mut h)
            .context
            .as_ref()
            .map(|context| context.text.as_str()),
        Some("src · 1 repo"),
        "the remote session is the subject, on its host"
    );
    assert_eq!(
        panel(&mut h).picker,
        None,
        "two git repos across the hosts, and still nothing to pick"
    );
}

#[gpui::test]
fn the_badge_sums_distinct_paths_of_the_focused_session_and_shows_99_plus(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1")
        .members(&[("r1", "main", "D:/src/r1"), ("r2", "feat", "C:/wt/r2")])
        .build();
    let mut fixture = Fixture::single(s1);
    fixture.repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    let mut h = Harness::with(cx, &dir, &fixture);
    assert_eq!(badge(&mut h), None, "nothing loaded");
    assert!(!h.in_model("activity-badge"));

    h.send(status("r1", None, &["a.rs", "b.rs"], &["b.rs", "c.rs"]));
    h.send(status("r2", Some("C:/wt/r2"), &[], &["x.rs"]));
    h.send(status("r2", None, &["n1", "n2", "n3", "n4", "n5"], &[]));
    assert_eq!(
        badge(&mut h).as_deref(),
        Some("4"),
        "b.rs counts once, and r2's main tree is not a member"
    );
    assert!(h.in_model("activity-badge"));
    assert!(h.bounds("activity-badge").size.height > px(0.0));

    let many: Vec<String> = (0..120).map(|i| format!("f{i}.rs")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    h.send(status("r1", None, &[], &many));
    assert_eq!(badge(&mut h).as_deref(), Some("99+"));
    assert_eq!(h.root(|root, _| root.sc_badge()), 121);

    h.send(status("r1", None, &[], &[]));
    h.send(status("r2", Some("C:/wt/r2"), &[], &[]));
    assert_eq!(badge(&mut h), None, "hidden at 0");
    assert!(!h.in_model("activity-badge"));
}

#[gpui::test]
fn the_badge_counts_a_worktree_and_the_main_tree_separately(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").worktree("r1").build());
    fixture.repos = vec![repo("r1", "D:/src/r1")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");

    h.send(status("r1", Some("C:/wt/x"), &[], &["w.rs"]));
    h.send(status("r1", None, &["a.rs"], &["b.rs", "c.rs"]));
    assert_eq!(
        badge(&mut h).as_deref(),
        Some("1"),
        "the focused worktree's count, untouched by the main tree's status"
    );
    assert_eq!(panel(&mut h).sections[0].count, Some(1));

    h.send(DaemonMessage::SessionRemoved {
        session_id: "s1".to_owned(),
    });
    assert_eq!(
        badge(&mut h).as_deref(),
        Some("3"),
        "with no members, the main tree's own count"
    );
    let sections = panel(&mut h).sections;
    assert_eq!(sections[0].id, "r1::");
    assert_eq!(sections[0].count, Some(3));
}

#[gpui::test]
fn sections_show_loading_then_clean_then_count(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.click_on("activity-source-control");
    let row = |h: &mut Harness<'_>| {
        let sections = panel(h).sections;
        assert_eq!(sections.len(), 1, "one section");
        let row = sections.into_iter().next().expect("the section");
        assert_eq!(
            (row.id.as_str(), row.repo.as_str(), row.branch.as_deref()),
            ("r1::", "r1", None)
        );
        (row.count, row.collapsed, row.body, row.buckets.len())
    };

    assert_eq!(row(&mut h), (None, false, Some("loading…".to_owned()), 0));
    assert!(h.in_model("sc-section-r1::"));
    assert!(h.in_model("sc-section-body-r1::"));
    assert!(h.bounds("sc-section-body-r1::").size.height > px(0.0));
    assert!(
        !h.in_model("sc-section-r2::"),
        "only the first repo, unpinned"
    );

    h.send(status("r1", None, &[], &[]));
    assert_eq!(
        row(&mut h),
        (None, true, None, 0),
        "a clean tree folds by default"
    );
    h.click_on("sc-section-r1::");
    assert_eq!(
        row(&mut h),
        (None, false, Some("working tree clean".to_owned()), 0)
    );

    h.send(status("r1", None, &["a.rs"], &["a.rs", "b.rs"]));
    assert_eq!(
        row(&mut h),
        (Some(2), false, None, 2),
        "distinct paths, shown beside the name, and both buckets below"
    );
    assert_eq!(
        panel(&mut h).context,
        Some(ScContext {
            text: "r1 · no active pane".to_owned(),
            tooltip: Some(NO_ACTIVE_PANE_TIP),
        })
    );
}

#[gpui::test]
fn picker_pins_a_repo_and_auto_returns(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");
    assert_eq!(panel(&mut h).picker, Some(format!("{AUTO} ▾")));

    h.click_on("sc-picker");
    assert!(h.root(|root, _| root.sc_picker_open()));
    let rows: Vec<(String, String, bool)> = h.root(|root, _| {
        root.sc_picker_rows()
            .into_iter()
            .map(|row| (row.selector, row.label, row.checked))
            .collect()
    });
    assert_eq!(
        rows,
        [
            ("sc-picker-auto".to_owned(), AUTO.to_owned(), true),
            ("sc-picker-r1".to_owned(), "r1".to_owned(), false),
            ("sc-picker-r2".to_owned(), "r2".to_owned(), false),
        ]
    );
    let menu = h.bounds("sc-picker-menu");
    let button = h.bounds("sc-picker");
    assert!(
        menu.top() >= button.bottom(),
        "the menu hangs under the button"
    );

    h.click_on("sc-picker-r2");
    assert!(!h.root(|root, _| root.sc_picker_open()));
    assert_eq!(
        h.root(|root, _| root.sc_pinned_repo().map(str::to_owned)),
        Some("r2".to_owned())
    );
    let pinned = panel(&mut h);
    assert_eq!(pinned.picker.as_deref(), Some("r2 ▾"));
    assert_eq!(pinned.sections[0].id, "r2::");
    assert_eq!(
        pinned.context,
        Some(ScContext {
            text: "r2 · pinned".to_owned(),
            tooltip: None,
        })
    );
    assert_eq!(saved_ui(&dir)["source_control"]["pinned_repo"], json!("r2"));

    h.click_on("sc-picker");
    h.keys("escape");
    assert!(!h.root(|root, _| root.sc_picker_open()), "Esc closes it");
    h.click_on("sc-picker");
    let outside = h.bounds("sc-section-body-r2::").center();
    h.click(outside, Modifiers::none());
    assert!(
        !h.root(|root, _| root.sc_picker_open()),
        "an outside click closes it"
    );
    assert_eq!(
        h.root(|root, _| root.sc_pinned_repo().map(str::to_owned)),
        Some("r2".to_owned()),
        "and picks nothing"
    );

    h.click_on("sc-picker");
    h.click_on("sc-picker-auto");
    assert_eq!(
        h.root(|root, _| root.sc_pinned_repo().map(str::to_owned)),
        None
    );
    assert_eq!(panel(&mut h).picker, Some(format!("{AUTO} ▾")));
    assert!(saved_ui(&dir)["source_control"]["pinned_repo"].is_null());

    h.send(DaemonMessage::SessionUpdated {
        session: session("s1")
            .members(&[("r1", "main", "D:/src/r1")])
            .build(),
        request_id: None,
    });
    assert_eq!(
        panel(&mut h).picker,
        None,
        "a session with members hides it"
    );
    assert!(!h.in_model("sc-picker"));
    h.send(DaemonMessage::SessionUpdated {
        session: session("s1").build(),
        request_id: None,
    });
    h.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "D:/src/r1")],
    });
    assert_eq!(panel(&mut h).picker, None, "one repo has nothing to pick");
}

#[gpui::test]
fn a_picker_whose_button_goes_away_closes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").build());
    fixture.sessions.push(session("s2").build());
    fixture.repos = vec![repo("r1", "D:/src/r1"), repo("r2", "D:/src/r2")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.click_on("activity-source-control");
    h.click_on("sc-picker");
    assert!(h.in_model("sc-picker-menu"));

    h.send(DaemonMessage::SessionUpdated {
        session: session("s1")
            .members(&[("r1", "main", "D:/src/r1")])
            .build(),
        request_id: None,
    });
    assert!(
        !h.root(|root, _| root.sc_picker_open()),
        "the button went, so the menu and its blocking layer go too"
    );
    assert!(!h.in_model("sc-picker-menu"));
    h.keys("a");
    assert_eq!(h.sent_input("s1"), b"a", "the pane has the keyboard again");

    h.click_on("activity-sessions");
    assert_eq!(
        activity(&mut h),
        Activity::Sessions,
        "the rail takes clicks"
    );
    h.sent();
    h.click_on("leaf-s2");
    let sent = h.sent();
    assert!(!sent.is_empty(), "a session row takes clicks");
}

#[gpui::test]
fn the_picker_blocks_and_is_closed_by_other_ui(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.click_on("activity-source-control");
    h.click_on("sc-picker");
    assert!(h.in_model("sc-picker-menu"));

    let sessions_item = h.bounds("activity-sessions").center();
    h.click(sessions_item, Modifiers::none());
    assert_eq!(
        activity(&mut h),
        Activity::SourceControl,
        "the layer keeps the click from the rail, so the Shell… button stays out of reach"
    );
    assert!(!h.root(|root, _| root.shell_dialog_open()));
    assert!(
        !h.root(|root, _| root.sc_picker_open()),
        "the click closed it"
    );

    h.click_on("sc-picker");
    h.keys("ctrl-shift-n");
    assert!(
        !h.root(|root, _| root.spawn_dialog_open()),
        "Ctrl+Shift+N opens nothing over the picker"
    );
    assert!(h.root(|root, _| root.sc_picker_open()));

    h.keys("ctrl-,");
    assert!(
        h.root(|root, _| root.settings_open()),
        "Ctrl+, opens Settings"
    );
    assert!(
        !h.root(|root, _| root.sc_picker_open()),
        "and closes the picker"
    );
    assert!(!h.in_model("sc-picker-menu"));
}

#[gpui::test]
fn a_pin_to_a_removed_repo_is_dropped(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.click_on("activity-source-control");
    h.click_on("sc-picker");
    h.click_on("sc-picker-r2");
    assert_eq!(saved_ui(&dir)["source_control"]["pinned_repo"], json!("r2"));

    h.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "D:/src/r1")],
    });
    assert!(
        saved_ui(&dir)["source_control"]["pinned_repo"].is_null(),
        "the pin went with its repo"
    );
    assert_eq!(
        h.root(|root, _| root.sc_pinned_repo().map(str::to_owned)),
        None
    );
}

#[gpui::test]
fn refresh_resends_status_without_clearing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &two_repos());
    h.click_on("activity-source-control");
    h.send(status("r1", None, &[], &["a.rs", "b.rs"]));
    h.send(status("r2", None, &[], &["c.rs"]));
    h.sent();

    h.click_on("sc-refresh");
    assert_eq!(
        status_requests(&mut h),
        [main_tree("r1")],
        "every section asks again, and only the sections"
    );
    assert_eq!(
        panel(&mut h).sections[0].count,
        Some(2),
        "the stored status stays until the answer"
    );
    assert_eq!(panel(&mut h).sections[0].buckets[0].count, 2);

    h.send(status("r1", None, &[], &["a.rs"]));
    assert_eq!(panel(&mut h).sections[0].count, Some(1));
}

#[gpui::test]
fn no_repos_shows_the_register_hint(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.click_on("activity-source-control");

    assert_eq!(
        panel(&mut h),
        ScPanel {
            refresh: false,
            picker: None,
            context: None,
            sections: Vec::new(),
            empty_hint: Some("Register a repo from the Sessions sidebar to inspect changes here."),
        }
    );
    assert!(!h.in_model("sc-refresh"));
    assert!(h.in_model("sc-panel"));
    assert_eq!(
        status_requests(&mut h),
        [] as [(
            std::string::String,
            std::option::Option<std::string::String>
        ); 0]
    );
    assert_eq!(badge(&mut h), None);
}

#[gpui::test]
fn a_session_in_a_plain_folder_shows_the_register_hint(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut fixture = Fixture::single(session("s1").in_repo("r2").build());
    fixture.repos = vec![repo("r1", "D:/src/r1"), plain_repo("r2", "D:/notes")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");

    let panel = panel(&mut h);
    assert!(panel.sections.is_empty(), "a plain folder has no section");
    assert_eq!(panel.context, None, "no repo counted over nothing");
    assert_eq!(
        panel.empty_hint,
        Some("Register a repo from the Sessions sidebar to inspect changes here."),
        "the panel says why it is empty"
    );
}

#[gpui::test]
fn a_mixed_workspace_counts_only_its_git_member(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1")
        .members(&[("r1", "main", "D:/src/r1"), ("r2", "main", "D:/notes")])
        .build();
    let mut fixture = Fixture::single(s1);
    fixture.repos = vec![repo("r1", "D:/src/r1"), plain_repo("r2", "D:/notes")];
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");

    let panel = panel(&mut h);
    assert_eq!(panel.sections.len(), 1, "the git member alone");
    assert_eq!(
        panel.context.expect("the focused session's line").text,
        "s1 · 1 repo",
        "one repo, not two"
    );
}

#[gpui::test]
fn welcome_reseeds(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let fixture = two_repos();
    let mut h = Harness::with(cx, &dir, &fixture);
    h.click_on("activity-source-control");
    h.send(status("r1", None, &[], &["a.rs"]));
    h.sent();

    h.send_welcome(1);
    assert_eq!(
        status_requests(&mut h),
        [main_tree("r1"), main_tree("r2")],
        "a new connection asks for everything again"
    );
    assert_eq!(panel(&mut h).sections[0].body.as_deref(), Some("loading…"));

    h.load(&fixture);
    assert!(
        status_requests(&mut h).is_empty(),
        "the repeat registry snapshot finds the requests out"
    );
}

#[gpui::test]
fn the_settings_gear_sits_on_the_rail_and_opens_settings_with_the_panel_collapsed(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = Harness::with(cx, &dir, &Fixture::single(session("s1").build()));
    h.click_on("activity-sessions");
    assert!(collapsed(&mut h));

    let rail = h.bounds("activity-rail");
    let gear = h.bounds("settings-open");
    assert!(rail.contains(&gear.center()), "the gear is on the rail");
    assert!(
        rail.bottom() - gear.bottom() < px(10.0),
        "pinned to the rail's bottom"
    );

    h.click_on("settings-open");
    assert!(h.root(|root, _| root.settings_open()));
}
