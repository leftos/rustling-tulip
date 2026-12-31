//! Terminal link specs: Ctrl+hover underlines the link under the mouse and
//! names its gestures; Ctrl+click opens a URL in the browser and a path in
//! VS Code at its line or its default app, through a recording opener;
//! Ctrl+Shift+click or Ctrl+right-click on a path opens the link menu, whose
//! entries open it in its app, in the viewer, or in its folder. A file link
//! in a chat answer opens the same menu on Shift or a Ctrl+right-click, else
//! its default app.

#![expect(
    clippy::expect_used,
    reason = "a spec fails with the message of the precondition it lost"
)]

use crate::support;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AppContext as _, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, TouchPhase, point, px,
};
use protocol::{
    ChatEntry, ChatScreen, ClientMessage, ComposerState, DaemonMessage, FEATURE_AGENT_COMMANDS,
    FEATURE_FILE_TAIL, FollowSource, SessionSnapshot, SplitDirection,
};
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::{
    ChatFileLink, Connection, NetEvent, OpenOutcome, PopoutKey, ToastKind,
};
use serde_json::{Value, json};
use support::{Fixture, Harness, Opened, TestDir, pane, saved_remote, session, split, tab};

const URL: &str = "https://example.com/docs";

/// `s` alone in pane `p1`, its scrollback answered, the pane focused and
/// everything sent so far drained.
fn attached<'a>(cx: &'a mut TestAppContext, dir: &TestDir, s: SessionSnapshot) -> Harness<'a> {
    let id = s.id.clone();
    let mut h = Harness::with(cx, dir, &Fixture::single(s));
    h.answer_scrollback(&id, b"");
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h
}

/// A shell session whose folder is `cwd`.
fn shell_in(cwd: &Path) -> SessionSnapshot {
    session("s1").shell(&cwd.to_string_lossy()).build()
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

fn ctrl() -> Modifiers {
    support::secondary_key()
}

fn ctrl_shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..support::secondary_key()
    }
}

/// The paths of the `OpenViewerTab`s sent since the last look.
fn viewer_opens(h: &mut Harness<'_>) -> Vec<PathBuf> {
    h.sent()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenViewerTab { path, .. } => Some(PathBuf::from(path)),
            _ => None,
        })
        .collect()
}

/// Whether an element tagged `selector` was painted.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.cx.run_until_parked_with_frame();
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    h.cx.debug_bounds(selector).is_some()
}

const BOTH_GESTURES: &str = "pane-link-tip-p1=Ctrl+click to open · Ctrl+Shift+click for options";
const OPEN_ONLY: &str = "pane-link-tip-p1=Ctrl+click to open";
/// The foot line of the Linear card over pane `p1`.
const CARD_FOOT: &str = "linear-card-foot-p1=Ctrl+click to open";

#[gpui::test]
fn plain_click_on_a_url_opens_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", format!("see {URL} here").as_bytes());
    let on = h.cell_center("p1", 6, 0);
    h.hover(on, Modifiers::none());
    assert_eq!(h.hovered_link("p1"), None, "no underline without Ctrl");
    h.click(on, Modifiers::none());
    assert_eq!(h.opened(), []);
}

#[gpui::test]
fn ctrl_click_on_a_url_opens_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", format!("see {URL} here").as_bytes());
    let on = h.cell_center("p1", 10, 0);
    h.click(on, ctrl());
    assert!(!h.in_model("link-menu"), "a URL opens no menu");
    assert_eq!(h.opened(), [Opened::Url(URL.to_owned())]);
    let off = h.cell_center("p1", 1, 0);
    h.click(off, ctrl());
    assert_eq!(
        h.opened().len(),
        1,
        "a Ctrl+click off the link opens nothing"
    );
}

#[gpui::test]
fn ctrl_click_on_a_scheme_less_web_address_opens_it_as_a_url(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"open claude.ai/public/artifacts/abc now");
    let on = h.cell_center("p1", 12, 0);
    h.click(on, ctrl());
    assert!(!h.in_model("link-menu"), "a web address opens no menu");
    assert_eq!(
        h.opened(),
        [Opened::Url(
            "https://claude.ai/public/artifacts/abc".to_owned()
        )]
    );
    let asked = h
        .sent()
        .into_iter()
        .filter(|msg| {
            matches!(
                msg,
                ClientMessage::StatPath { .. } | ClientMessage::ListSessionFolders { .. }
            )
        })
        .count();
    assert_eq!(asked, 0, "a web address fetches or stats no path");
}

#[gpui::test]
fn ctrl_click_on_a_plain_text_file_uri_opens_its_file(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "my mocks/parts.html");
    let slashed = file.to_string_lossy().replace('\\', "/");
    let uri = format!(
        "file:///{}",
        slashed.trim_start_matches('/').replace(' ', "%20")
    );
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("open {uri} now").as_bytes());
    let on = h.cell_center("p1", 10, 0);
    h.hover(on, ctrl());
    assert_eq!(h.hovered_link("p1"), Some(uri));
    h.click(on, ctrl());
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

/// The Linear context of a host whose workspace `acme` has the teams `keys`.
fn linear(keys: &[&str], key_configured: bool) -> DaemonMessage {
    DaemonMessage::LinearContext {
        team_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        workspace: Some("acme".to_owned()),
        key_configured,
    }
}

#[gpui::test]
fn an_identifier_of_a_listed_team_is_underlined_without_ctrl(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], true));
    h.pty("s1", b"see RT-12 now");
    let on = h.cell_center("p1", 5, 0);
    h.hover(on, Modifiers::none());
    assert_eq!(h.underlined_links("p1"), ["RT-12"]);
    assert_eq!(h.hovered_link("p1"), None, "no Ctrl hover without Ctrl");
}

#[gpui::test]
fn an_identifier_is_not_underlined_without_a_configured_key(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], false));
    h.pty("s1", b"see RT-12 now");
    assert_eq!(h.underlined_links("p1"), Vec::<String>::new());
    let on = h.cell_center("p1", 5, 0);
    h.click(on, ctrl());
    assert_eq!(h.opened(), [], "no link to open");
}

#[gpui::test]
fn ctrl_click_on_an_identifier_opens_its_linear_page(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], true));
    h.pty("s1", b"see RT-12 now");
    let on = h.cell_center("p1", 5, 0);
    h.click(on, Modifiers::none());
    assert_eq!(h.opened(), [], "a plain click opens nothing");
    h.hover(on, ctrl());
    assert!(
        drawn(&mut h, CARD_FOOT),
        "the card names the open at its foot"
    );
    assert!(!drawn(&mut h, OPEN_ONLY), "the card replaces the Ctrl tip");
    h.click(on, ctrl());
    assert!(!h.in_model("link-menu"), "an issue opens no menu");
    assert_eq!(
        h.opened(),
        [Opened::Url(
            "https://linear.app/acme/issue/RT-12".to_owned()
        )]
    );
}

#[gpui::test]
fn ctrl_click_on_an_identifier_opens_the_linear_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], true));
    h.register_linear_scheme();
    h.pty("s1", b"see RT-12 now");
    let on = h.cell_center("p1", 5, 0);
    h.click(on, ctrl());
    assert_eq!(
        h.opened(),
        [Opened::LinearApp(
            "linear://linear.app/acme/issue/RT-12".to_owned()
        )],
        "the app opens the issue address, and the web opens nothing"
    );
}

#[gpui::test]
fn a_failed_linear_app_open_opens_the_issue_on_the_web(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], true));
    h.register_linear_scheme();
    h.fail_linear_app();
    h.pty("s1", b"see RT-12 now");
    let on = h.cell_center("p1", 5, 0);
    h.click(on, ctrl());
    assert_eq!(
        h.opened(),
        [Opened::Url(
            "https://linear.app/acme/issue/RT-12".to_owned()
        )],
        "the app could not open it, so the browser does"
    );
}

#[gpui::test]
fn each_hosts_team_keys_apply_only_to_its_own_panes(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1").build();
    let mut h = support::remote_in_pane_with_features(cx, &dir, &json!({}), &["r1"], s1, &[]);
    h.sent();
    h.send(linear(&["RT"], true));
    h.host(&saved_remote()).send(linear(&["OPS"], true));
    h.pty("a1", b"RT-1 OPS-2");
    h.host(&saved_remote()).pty("s1", b"RT-1 OPS-2");
    assert_eq!(h.underlined_links("p1"), ["RT-1"], "This PC's teams");
    assert_eq!(
        h.underlined_links("p2"),
        ["OPS-2"],
        "the remote host's teams"
    );
}

/// `RT-12` on screen in pane `p1` of This PC, whose daemon has a key and
/// the team `RT`.
fn identifier_on_screen<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = attached(cx, dir, session("s1").build());
    h.send(linear(&["RT"], true));
    h.pty("s1", b"see RT-12 now");
    h
}

/// Whether the card over `pane` holds the line `line`.
fn card_says(h: &mut Harness<'_>, pane: &str, line: &str) -> bool {
    h.linear_card(pane)
        .is_some_and(|lines| lines.iter().any(|shown| shown == line))
}

/// The identifiers of every `GetLinearIssues` in `sent`.
fn asked(sent: Vec<ClientMessage>) -> Vec<Vec<String>> {
    sent.into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::GetLinearIssues { identifiers, .. } => Some(identifiers),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn resting_500_ms_on_an_identifier_shows_its_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifier_on_screen(cx, &dir);
    h.send(support::linear_issues(vec![support::linear_issue(
        "RT-12",
        "Hover card",
    )]));
    let on = h.cell_center("p1", 5, 0);
    h.hover(on, Modifiers::none());
    h.advance(Duration::from_millis(499));
    assert_eq!(h.linear_card("p1"), None, "499 ms is not a rest");
    assert!(!drawn(&mut h, CARD_FOOT));
    h.advance(Duration::from_millis(1));
    assert!(
        card_says(&mut h, "p1", "Hover card"),
        "{:?}",
        h.linear_card("p1")
    );
    assert!(card_says(&mut h, "p1", "Project: Linear links"));
    assert!(drawn(&mut h, CARD_FOOT), "the card is drawn");
}

#[gpui::test]
fn ctrl_shows_the_card_at_once_and_releasing_ctrl_hides_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifier_on_screen(cx, &dir);
    let on = h.cell_center("p1", 5, 0);
    h.hover(on, ctrl());
    assert!(h.linear_card("p1").is_some(), "Ctrl shows the card at once");
    h.set_modifiers(Modifiers::none());
    assert_eq!(h.linear_card("p1"), None, "releasing Ctrl hides it");
    assert!(!drawn(&mut h, CARD_FOOT));
}

#[gpui::test]
fn moving_off_the_identifier_and_the_card_hides_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifier_on_screen(cx, &dir);
    let on = h.cell_center("p1", 5, 0);
    h.hover(on, Modifiers::none());
    h.advance(Duration::from_millis(500));
    assert!(h.linear_card("p1").is_some());
    let off = h.cell_center("p1", 0, 0);
    h.hover(off, Modifiers::none());
    assert_eq!(h.linear_card("p1"), None, "the pointer left both");
    h.advance(Duration::from_millis(500));
    assert_eq!(h.linear_card("p1"), None, "and no timer is left to show it");
}

#[gpui::test]
fn moving_from_the_identifier_onto_the_card_keeps_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifier_on_screen(cx, &dir);
    let on = h.cell_center("p1", 5, 0);
    h.hover(on, Modifiers::none());
    h.advance(Duration::from_millis(500));
    let card = h.bounds("linear-card");
    assert!(card.origin.x >= px(0.0), "the card is drawn");
    h.hover(card.center(), Modifiers::none());
    assert!(
        h.linear_card("p1").is_some(),
        "the card stays under the pointer"
    );
    let far = h.cell_center("p1", 70, 20);
    h.hover(far, Modifiers::none());
    assert_eq!(h.linear_card("p1"), None, "leaving the card hides it");
}

#[gpui::test]
fn each_hover_entry_asks_once_and_only_a_host_with_linear_links(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1").build();
    let features = [protocol::FEATURE_LINEAR_LINKS];
    let mut h = support::remote_in_pane_with_features(cx, &dir, &json!({}), &["r1"], s1, &features);
    h.send(linear(&["RT"], true));
    h.pty("a1", b"see RT-12 now");
    h.host(&saved_remote()).send(linear(&["RT"], true));
    h.host(&saved_remote()).pty("s1", b"see RT-12 now");
    h.sent();
    h.host(&saved_remote()).sent();

    let local = h.cell_center("p1", 5, 0);
    h.hover(local, Modifiers::none());
    assert_eq!(
        asked(h.sent()),
        Vec::<Vec<String>>::new(),
        "This PC lists no linear_links"
    );

    let on = h.cell_center("p2", 5, 0);
    let next = h.cell_center("p2", 6, 0);
    let off = h.cell_center("p2", 0, 0);
    h.hover(on, Modifiers::none());
    h.hover(next, Modifiers::none());
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        [vec!["RT-12".to_owned()]],
        "one ask per entry"
    );
    h.hover(off, Modifiers::none());
    h.hover(on, Modifiers::none());
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        Vec::<Vec<String>>::new(),
        "not again while the first is in flight"
    );
    h.host(&saved_remote())
        .send(support::linear_issues(Vec::new()));
    h.hover(off, Modifiers::none());
    h.hover(on, Modifiers::none());
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        [vec!["RT-12".to_owned()]],
        "a reply ends the request, so the next entry asks again"
    );
    h.click(on, ctrl());
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        Vec::<Vec<String>>::new(),
        "a Ctrl+click asks nothing"
    );
}

#[gpui::test]
fn hovering_an_uncached_title_chip_asks_for_its_issue_and_its_card_follows_the_reply(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let s1 = session("s1").label("RT-139 hover card").build();
    let features = [protocol::FEATURE_LINEAR_LINKS];
    let mut h = support::remote_in_pane_with_features(cx, &dir, &json!({}), &["r1"], s1, &features);
    h.host(&saved_remote()).send(linear(&["RT"], true));
    h.host(&saved_remote()).sent();
    let at = h.center("pane-chip-p2-issue");
    h.hover(at, Modifiers::none());
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        [vec!["RT-139".to_owned()]],
        "hovering the chip asks for its issue"
    );
    h.advance(Duration::from_millis(600));
    assert!(
        drawn(
            &mut h,
            "linear-card-notice-pane-chip-p2-issue=Fetching from Linear"
        ),
        "the card says it is loading"
    );
    h.host(&saved_remote())
        .send(support::linear_issues(vec![support::linear_issue(
            "RT-139",
            "Hover card",
        )]));
    assert!(
        drawn(&mut h, "linear-card-title-pane-chip-p2-issue=Hover card"),
        "the open card follows the reply"
    );
}

/// [`support::remote_in_pane_with_features`] with `linear_links`, `RT-12`
/// on screen in the remote pane `p2` and the card shown there by Ctrl.
fn remote_card<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let s1 = session("s1").build();
    let features = [protocol::FEATURE_LINEAR_LINKS];
    let mut h = support::remote_in_pane_with_features(cx, dir, &json!({}), &["r1"], s1, &features);
    h.host(&saved_remote()).send(linear(&["RT"], true));
    h.host(&saved_remote()).pty("s1", b"see RT-12 now");
    let on = h.cell_center("p2", 5, 0);
    h.hover(on, ctrl());
    h
}

#[gpui::test]
fn the_card_says_loading_until_the_reply_fills_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_card(cx, &dir);
    assert!(
        card_says(&mut h, "p2", "Fetching from Linear"),
        "{:?}",
        h.linear_card("p2")
    );
    h.host(&saved_remote())
        .send(support::linear_issues(vec![support::linear_issue(
            "RT-12",
            "Hover card",
        )]));
    assert!(
        card_says(&mut h, "p2", "Hover card"),
        "{:?}",
        h.linear_card("p2")
    );
    assert!(!card_says(&mut h, "p2", "Fetching from Linear"));
}

#[gpui::test]
fn an_empty_reply_says_linear_has_no_such_issue(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_card(cx, &dir);
    h.host(&saved_remote())
        .send(support::linear_issues(Vec::new()));
    assert!(
        card_says(&mut h, "p2", "Linear has no issue RT-12."),
        "{:?}",
        h.linear_card("p2")
    );
}

#[gpui::test]
fn a_stale_copy_says_linear_was_unreachable_and_how_old_it_is(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_card(cx, &dir);
    let mut stale = support::linear_issue("RT-12", "Hover card");
    stale.stale = true;
    stale.fetched_at = chrono::Utc::now() - chrono::TimeDelta::minutes(25);
    h.host(&saved_remote())
        .send(support::linear_issues(vec![stale]));
    assert!(card_says(&mut h, "p2", "Hover card"));
    assert!(
        card_says(&mut h, "p2", "Couldn't reach Linear · as of 25m ago"),
        "{:?}",
        h.linear_card("p2")
    );
}

#[gpui::test]
fn one_hosts_issues_never_show_on_another_hosts_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1").build();
    let features = [protocol::FEATURE_LINEAR_LINKS];
    let mut h = support::remote_in_pane_with_features(cx, &dir, &json!({}), &["r1"], s1, &features);
    h.send(linear(&["RT"], true));
    h.send(support::linear_issues(vec![support::linear_issue(
        "RT-12",
        "This PC's issue",
    )]));
    h.host(&saved_remote()).send(linear(&["RT"], true));
    h.host(&saved_remote()).pty("s1", b"see RT-12 now");
    let on = h.cell_center("p2", 5, 0);
    h.hover(on, ctrl());
    assert!(
        !card_says(&mut h, "p2", "This PC's issue"),
        "{:?}",
        h.linear_card("p2")
    );
    assert!(card_says(&mut h, "p2", "Fetching from Linear"));
}

#[gpui::test]
fn no_key_offers_open_in_linear_which_opens_the_issue(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], false));
    let url = "https://linear.app/acme/issue/RT-12/slug";
    h.pty("s1", format!("see {url} now").as_bytes());
    let on = h.cell_center("p1", 10, 0);
    h.hover(on, Modifiers::none());
    h.advance(Duration::from_millis(500));
    assert!(
        card_says(
            &mut h,
            "p1",
            "Add a Linear API key in Settings › Linear to see this issue's details."
        ),
        "{:?}",
        h.linear_card("p1")
    );
    let open = h.bounds("linear-card-open");
    assert!(open.origin.x >= px(0.0), "Open in Linear is drawn");
    h.hover(open.center(), Modifiers::none());
    h.click(open.center(), Modifiers::none());
    assert_eq!(h.opened(), [Opened::Url(url.to_owned())]);
}

/// The `LinearStatus` of a host with Linear `enabled` or off.
fn linear_status(enabled: bool) -> DaemonMessage {
    DaemonMessage::LinearStatus {
        enabled,
        key: protocol::LinearKeyState::Stored,
        workspace_name: Some("Acme".to_owned()),
        team_keys: vec!["RT".to_owned()],
        last_error: None,
        key_saved: true,
    }
}

#[gpui::test]
fn linear_off_closes_the_open_card_and_an_issue_url_shows_no_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.send(linear(&["RT"], true));
    let url = "https://linear.app/acme/issue/RT-12/slug";
    h.pty("s1", format!("see {url} now").as_bytes());
    let on = h.cell_center("p1", 10, 0);
    h.hover(on, ctrl());
    assert!(h.linear_card("p1").is_some(), "Ctrl shows the URL's card");

    h.send(linear_status(false));
    assert_eq!(h.linear_card("p1"), None, "Linear off closes the open card");
    let off = h.cell_center("p1", 0, 0);
    h.hover(off, Modifiers::none());
    h.hover(on, Modifiers::none());
    h.advance(Duration::from_millis(600));
    assert_eq!(h.linear_card("p1"), None, "a rest shows no card");
    h.hover(on, ctrl());
    assert_eq!(h.linear_card("p1"), None, "nor does Ctrl");
    h.click(on, ctrl());
    assert_eq!(
        h.opened(),
        [Opened::Url(url.to_owned())],
        "the URL is the ordinary web link"
    );

    h.send(linear_status(true));
    h.hover(off, Modifiers::none());
    h.hover(on, ctrl());
    assert!(h.linear_card("p1").is_some(), "on again, the card is back");
}

/// Turns the wheel over `at` by `by` px; a positive `by` scrolls back into
/// the history.
fn wheel(h: &mut Harness<'_>, at: Point<Pixels>, by: f32) {
    h.cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    h.cx.run_until_parked_with_frame();
}

/// `count` numbered lines of output.
fn lines(count: usize) -> String {
    let mut text = String::new();
    for line in 0..count {
        write!(text, "line {line}\r\n").expect("a string write");
    }
    text
}

/// [`support::remote_in_pane_with_features`] with `linear_links`, `RT-12`
/// atop the remote session's history and pane `p2` scrolled all the way
/// back, so `RT-12` is on its first row; nothing sent is left unread.
fn scrolled_back_identifier<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let s1 = session("s1").build();
    let features = [protocol::FEATURE_LINEAR_LINKS];
    let mut h = support::remote_in_pane_with_features(cx, dir, &json!({}), &["r1"], s1, &features);
    h.host(&saved_remote()).send(linear(&["RT"], true));
    let output = format!("see RT-12 now\r\n{}", lines(200));
    h.host(&saved_remote()).pty("s1", output.as_bytes());
    let top = h.cell_center("p2", 0, 0);
    wheel(&mut h, top, 100_000.0);
    assert_eq!(
        h.underlined_links("p2"),
        ["RT-12"],
        "the pane is scrolled back to RT-12"
    );
    h.sent();
    h.host(&saved_remote()).sent();
    h
}

/// One more line of output in the remote session `s1`, then `by` passes.
fn output_then(h: &mut Harness<'_>, by: Duration) {
    h.host(&saved_remote()).pty("s1", b"more\r\n");
    h.advance(by);
}

#[gpui::test]
fn a_card_shows_on_scrollback_while_output_arrives(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = scrolled_back_identifier(cx, &dir);
    let on = h.cell_center("p2", 5, 0);
    h.hover(on, Modifiers::none());
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        [vec!["RT-12".to_owned()]],
        "the entry asks once"
    );
    // The reply ends the request, so a second entry would ask again.
    h.host(&saved_remote())
        .send(support::linear_issues(vec![support::linear_issue(
            "RT-12",
            "Hover card",
        )]));
    for _ in 0..5 {
        output_then(&mut h, Duration::from_millis(100));
    }
    assert_eq!(
        h.underlined_links("p2"),
        ["RT-12"],
        "RT-12 stays where it was on screen"
    );
    assert!(
        card_says(&mut h, "p2", "Hover card"),
        "the rest shows the card: {:?}",
        h.linear_card("p2")
    );
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        Vec::<Vec<String>>::new(),
        "output that leaves RT-12 in place is no new entry"
    );
}

#[gpui::test]
fn a_shown_card_stays_on_scrollback_while_output_arrives(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = scrolled_back_identifier(cx, &dir);
    let on = h.cell_center("p2", 5, 0);
    h.hover(on, Modifiers::none());
    h.host(&saved_remote())
        .send(support::linear_issues(vec![support::linear_issue(
            "RT-12",
            "Hover card",
        )]));
    h.advance(Duration::from_millis(500));
    assert!(card_says(&mut h, "p2", "Hover card"), "the rest shows it");
    h.host(&saved_remote()).sent();
    for _ in 0..5 {
        output_then(&mut h, Duration::from_millis(100));
        assert!(
            card_says(&mut h, "p2", "Hover card"),
            "the card stays while RT-12 stays on screen: {:?}",
            h.linear_card("p2")
        );
    }
    assert_eq!(
        asked(h.host(&saved_remote()).sent()),
        Vec::<Vec<String>>::new(),
        "and nothing is asked again"
    );
}

#[gpui::test]
fn output_that_moves_the_identifier_still_hides_the_card(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifier_on_screen(cx, &dir);
    let on = h.cell_center("p1", 5, 0);
    h.hover(on, Modifiers::none());
    h.advance(Duration::from_millis(500));
    assert!(h.linear_card("p1").is_some(), "the rest shows the card");
    let output = format!("\r\n{}", lines(200));
    h.pty("s1", output.as_bytes());
    assert_eq!(
        h.underlined_links("p1"),
        Vec::<String>::new(),
        "the output scrolled RT-12 off the screen"
    );
    assert_eq!(h.linear_card("p1"), None, "its card goes with it");
    h.advance(Duration::from_millis(500));
    assert_eq!(h.linear_card("p1"), None, "and no rest brings it back");
}

/// `s1` in pane `p1` of tab `t1` and `s2` in pane `p2` of tab `t2`, This
/// PC's daemon with a key and the team `RT`, `RT-12` on `s1`'s screen and
/// `RT-34` on `s2`'s; `t1` shows.
fn identifiers_in_two_tabs<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let fixture = Fixture {
        sessions: vec![session("s1").build(), session("s2").build()],
        tabs: vec![
            tab("t1", &pane("p1", Some("s1"))),
            tab("t2", &pane("p2", Some("s2"))),
        ],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.send(linear(&["RT"], true));
    h.pty("s1", b"see RT-12 now");
    h.pty("s2", b"see RT-34 now");
    h
}

#[gpui::test]
fn a_hidden_tab_does_not_take_the_card_on_ctrl(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifiers_in_two_tabs(cx, &dir);
    let a = h.cell_center("p1", 5, 0);
    h.hover(a, Modifiers::none());
    h.keys("ctrl-tab");
    let b = h.cell_center("p2", 5, 0);
    h.hover(b, Modifiers::none());

    h.set_modifiers(ctrl());
    assert!(h.linear_card("p2").is_some(), "Ctrl shows RT-34's card");
    assert_eq!(h.linear_card("p1"), None, "the hidden pane shows none");
    h.set_modifiers(Modifiers::none());
    assert_eq!(h.linear_card("p2"), None, "releasing Ctrl hides it");

    h.advance(Duration::from_millis(500));
    assert!(h.linear_card("p2").is_some(), "the rest shows RT-34's card");
    h.set_modifiers(ctrl());
    assert!(
        h.linear_card("p2").is_some(),
        "Ctrl keeps the rested card: the hidden pane takes nothing"
    );
    assert_eq!(h.linear_card("p1"), None);
}

#[gpui::test]
fn switching_tabs_forgets_the_hover(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = identifiers_in_two_tabs(cx, &dir);
    let a = h.cell_center("p1", 5, 0);
    h.hover(a, Modifiers::none());
    h.keys("ctrl-tab");
    h.cell_center("p2", 0, 0);
    h.keys("ctrl-tab");
    h.cell_center("p1", 0, 0);

    h.set_modifiers(ctrl());
    assert_eq!(h.linear_card("p1"), None, "the hover was forgotten");
    h.advance(Duration::from_millis(500));
    assert_eq!(h.linear_card("p1"), None, "and so was its rest");
    h.hover(a, ctrl());
    assert!(
        h.linear_card("p1").is_some(),
        "a move onto RT-12 shows its card"
    );
}

#[gpui::test]
fn ctrl_click_on_a_path_with_line_opens_vscode_at_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/main.rs");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty(
        "s1",
        b"error at src/main.rs:12:5 here\r\nnote src/main.rs:7",
    );
    let with_column = h.cell_center("p1", 12, 0);
    h.click(with_column, ctrl());
    let line_only = h.cell_center("p1", 8, 1);
    h.click(line_only, ctrl());
    assert_eq!(
        h.opened(),
        [
            Opened::VsCode {
                path: file.clone(),
                line: 12,
                column: 5,
            },
            Opened::VsCode {
                path: file,
                line: 7,
                column: 1,
            },
        ]
    );
}

#[gpui::test]
fn ctrl_click_on_a_path_with_a_line_fragment_opens_vscode_at_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/main.rs");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"error at src/main.rs#L4C2 here");
    let at = h.cell_center("p1", 10, 0);
    h.click(at, ctrl());
    assert_eq!(
        h.opened(),
        [Opened::VsCode {
            path: file,
            line: 4,
            column: 2,
        }]
    );
}

#[gpui::test]
fn ctrl_click_on_a_markdown_label_opens_the_target_found_by_its_ending(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "docs/design/balance-checks.md");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.set_repo(dir.path(), &["docs/design/balance-checks.md"]);
    h.pty("s1", b"- [the checks](design/balance-checks.md): the list");
    let on_label = h.cell_center("p1", 6, 0);
    h.click(on_label, ctrl());
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn ctrl_click_on_a_text_path_opens_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "docs/notes.md");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"wrote docs/notes.md");
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl());
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
    assert!(!h.in_model("link-menu"), "no menu");
    assert_eq!(viewer_opens(&mut h), Vec::<PathBuf>::new(), "no viewer tab");
}

/// A shell in a folder holding nothing, whose session also has the two
/// worktrees `wt-a` and `wt-b`, each holding `src/lib.rs`, with the link to
/// it on screen; returns the harness and the two files, as the opener
/// resolved them.
fn two_worktrees<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, PathBuf, PathBuf) {
    let cwd = dir.path().join("cwd");
    let worktree = dir.path().join("wt-a");
    let other = dir.path().join("wt-b");
    let first = write_file(&worktree, "src/lib.rs");
    let second = write_file(&other, "src/lib.rs");
    let cwd_text = cwd.to_string_lossy().into_owned();
    let a_text = worktree.to_string_lossy().into_owned();
    let b_text = other.to_string_lossy().into_owned();
    let s = session("s1")
        .shell(&cwd_text)
        .members(&[("r1", "wt-a", &a_text), ("r2", "wt-b", &b_text)])
        .build();
    let mut h = attached(cx, dir, s);
    h.pty("s1", b"wrote src/lib.rs");
    (h, first, second)
}

#[gpui::test]
fn ctrl_click_on_a_path_in_two_worktrees_shows_a_pick_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, first, second) = two_worktrees(cx, &dir);
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl());
    assert!(
        h.in_model("link-menu"),
        "the click picks instead of opening"
    );
    assert_eq!(h.opened(), [], "nothing opens before the pick");
    assert_eq!(viewer_opens(&mut h), Vec::<PathBuf>::new(), "no viewer tab");
    for id in ["link-menu-pick-0", "link-menu-pick-1"] {
        assert!(h.in_model(id), "{id} is in the menu");
    }
    assert_eq!(
        row_text(&mut h, "link-menu-pick-0"),
        Some(first.display().to_string())
    );
    assert_eq!(
        row_text(&mut h, "link-menu-pick-1"),
        Some(second.display().to_string())
    );
    let tops: Vec<_> = ["link-menu-pick-0", "link-menu-pick-1"]
        .iter()
        .map(|id| h.bounds(id).origin.y)
        .collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "the rows are in folder order: {tops:?}"
    );
    h.click_on("link-menu-pick-1");
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(second)],
        "the picked file opens"
    );
    assert!(!h.in_model("link-menu"), "the pick closes the menu");
}

#[gpui::test]
fn ctrl_click_on_a_path_in_the_current_folder_opens_it_without_a_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let cwd = dir.path().join("cwd");
    let worktree = dir.path().join("wt-a");
    let file = write_file(&cwd, "docs/notes.md");
    write_file(&worktree, "docs/notes.md");
    let cwd_text = cwd.to_string_lossy().into_owned();
    let a_text = worktree.to_string_lossy().into_owned();
    let s = session("s1")
        .shell(&cwd_text)
        .members(&[("r1", "wt-a", &a_text)])
        .build();
    let mut h = attached(cx, &dir, s);
    h.pty("s1", b"wrote docs/notes.md");
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl());
    assert!(
        !h.in_model("link-menu"),
        "the current folder's file opens alone"
    );
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn escape_on_the_pick_menu_opens_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, _) = two_worktrees(cx, &dir);
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl());
    assert!(h.in_model("link-menu"), "the pick menu is open");
    h.keys("escape");
    assert!(!h.in_model("link-menu"), "Esc closes the menu");
    assert_eq!(h.opened(), [], "and opens nothing");
    assert_eq!(viewer_opens(&mut h), Vec::<PathBuf>::new(), "no viewer tab");
}

/// A tab `t1` with `p1` on `s1`, a shell in `dir`'s folder, and `p2` on
/// `s2`, a shell in a folder holding nothing whose session also has the two
/// worktrees `wt-a` and `wt-b`, each holding `src/lib.rs`; `p1` holds the
/// keyboard. Returns the harness and the two files, as the opener resolved
/// them.
fn two_panes_two_worktrees<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
) -> (Harness<'a>, PathBuf, PathBuf) {
    let here = dir.path().to_string_lossy().into_owned();
    let cwd = dir.path().join("cwd");
    let worktree = dir.path().join("wt-a");
    let other = dir.path().join("wt-b");
    let first = write_file(&worktree, "src/lib.rs");
    let second = write_file(&other, "src/lib.rs");
    let cwd_text = cwd.to_string_lossy().into_owned();
    let a_text = worktree.to_string_lossy().into_owned();
    let b_text = other.to_string_lossy().into_owned();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    let fixture = Fixture {
        sessions: vec![
            session("s1").shell(&here).build(),
            session("s2")
                .shell(&cwd_text)
                .members(&[("r1", "wt-a", &a_text), ("r2", "wt-b", &b_text)])
                .build(),
        ],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    (h, first, second)
}

#[gpui::test]
fn the_pick_menu_hands_focus_back_to_the_clicked_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, _) = two_panes_two_worktrees(cx, &dir);
    assert_eq!(
        focused_pane(&mut h).as_deref(),
        Some("p1"),
        "p1 starts with the keyboard"
    );
    h.pty("s2", b"wrote src/lib.rs");
    let on = h.cell_center("p2", 9, 0);
    h.click(on, ctrl());
    assert!(
        h.in_model("link-menu"),
        "the click picks instead of opening"
    );
    h.keys("escape");
    assert!(!h.in_model("link-menu"), "Esc closes the menu");
    assert_eq!(
        focused_pane(&mut h).as_deref(),
        Some("p2"),
        "the keyboard is back in the pane the click was in"
    );
}

#[gpui::test]
fn a_popouts_pick_menu_opens_in_the_popout(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, _) = two_panes_two_worktrees(cx, &dir);
    let key = PopoutKey::Pane {
        tab_id: "t1".to_owned(),
        pane_id: "p2".to_owned(),
    };
    assert_eq!(
        h.root_update(move |root, window, cx| root.open_popout(key, window, cx)),
        OpenOutcome::Opened
    );
    h.pty("s2", b"wrote src/lib.rs");
    h.cx.run_until_parked_with_frame();
    let root = h.root.clone();
    let mut popout = h.popout_window();
    let at = popout
        .update(|_, cx| root.read(cx).pane_cell_center("p2", 9, 0, cx))
        .expect("p2 is laid out in the pop-out");
    popout.simulate_click(at, ctrl());
    popout.run_until_parked_with_frame();
    assert!(
        popout.debug_bounds("link-menu").is_some(),
        "the pop-out, where the click was, draws the pick menu"
    );
    for id in ["link-menu-pick-0", "link-menu-pick-1"] {
        assert!(
            popout.debug_bounds(id).is_some(),
            "{id} is drawn in the pop-out"
        );
    }
    assert!(
        !drawn(&mut h, "link-menu"),
        "the main window draws no menu of its own"
    );
}

/// A shell in a fresh folder holding `docs/notes.md`, with a Ctrl+Shift+click
/// on the link to it made; returns the harness, the file and the click point.
fn notes_menu<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
) -> (Harness<'a>, PathBuf, gpui::Point<gpui::Pixels>) {
    let file = write_file(dir.path(), "docs/notes.md");
    let mut h = attached(cx, dir, shell_in(dir.path()));
    h.pty("s1", b"wrote docs/notes.md");
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl_shift());
    (h, file, on)
}

/// The text of the open link menu's row `id`.
fn row_label(h: &mut Harness<'_>, id: &'static str) -> Option<gpui::SharedString> {
    h.root(move |root, _| root.link_menu_row_label(id))
}

/// The text of the open link menu's row `id`, as a plain string.
fn row_text(h: &mut Harness<'_>, id: &'static str) -> Option<String> {
    row_label(h, id).map(|label| label.to_string())
}

/// Reports This PC's connection as a daemon that follows files.
fn file_tail_daemon(h: &mut Harness<'_>) {
    let mut conn = Connection::for_target(Target::Local);
    conn.on_connecting();
    conn.on_socket_open(4242);
    let features = vec![
        FEATURE_AGENT_COMMANDS.to_owned(),
        FEATURE_FILE_TAIL.to_owned(),
    ];
    conn.on_welcome(support::PROTOCOL, features, None);
    h.event(NetEvent::State(conn));
}

/// [`notes_menu`] over a daemon that follows files.
/// Returns the harness and the path a follow of the link names.
fn follow_menu<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, String) {
    write_file(dir.path(), "docs/notes.md");
    follow_menu_in(cx, dir, dir.path())
}

/// A shell in `cwd` over a daemon that follows files, with a
/// Ctrl+Shift+click on its link to `docs/notes.md` made; returns the
/// harness and the path a follow of it names: the session folder joined
/// with the link's path, not canonicalized.
fn follow_menu_in<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    cwd: &Path,
) -> (Harness<'a>, String) {
    let mut h = attached(cx, dir, shell_in(cwd));
    file_tail_daemon(&mut h);
    h.sent();
    h.pty("s1", b"wrote docs/notes.md");
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl_shift());
    let path = cwd.join("docs/notes.md").to_string_lossy().into_owned();
    (h, path)
}

/// Makes `link` a folder link to `target`: a symlink, else a junction,
/// which needs no privilege; `false` when the OS makes neither.
#[cfg(windows)]
fn link_folder(target: &Path, link: &Path) -> bool {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return true;
    }
    std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Makes `link` a folder link to `target`; `false` when the OS refuses.
#[cfg(not(windows))]
fn link_folder(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

/// The `(source, host)` of every `OpenFollowTab` among `sent`.
fn follow_opens(sent: &[ClientMessage]) -> Vec<(FollowSource, Option<String>)> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::OpenFollowTab { source, host, .. } => {
                Some((source.clone(), host.clone()))
            }
            _ => None,
        })
        .collect()
}

/// A file source of `path` in session `s1`.
fn s1_file(path: &str) -> FollowSource {
    FollowSource::File {
        session_id: "s1".to_owned(),
        path: path.to_owned(),
    }
}

const FOUR_ROWS: [&str; 4] = [
    "link-menu-default",
    "link-menu-viewer",
    "link-menu-follow",
    "link-menu-folder",
];

#[gpui::test]
fn ctrl_shift_click_on_a_path_shows_four_entries(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = follow_menu(cx, &dir);
    for id in FOUR_ROWS {
        assert!(h.in_model(id), "{id} is in the menu");
    }
    let tops: Vec<_> = FOUR_ROWS.iter().map(|id| h.bounds(id).origin.y).collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "the rows run default, viewer, follow, folder: {tops:?}"
    );
    assert_eq!(
        row_label(&mut h, "link-menu-default"),
        Some("Open in default app".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-viewer"),
        Some("Open in viewer".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-follow"),
        Some("Follow in tab".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-folder"),
        Some("Open containing folder".into())
    );
}

#[gpui::test]
fn a_link_on_a_host_without_file_tail_shows_three_entries(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, _) = notes_menu(cx, &dir);
    for id in ["link-menu-default", "link-menu-viewer", "link-menu-folder"] {
        assert!(h.in_model(id), "{id} is in the menu");
    }
    assert!(!h.in_model("link-menu-follow"), "no follow row");
    assert_eq!(row_label(&mut h, "link-menu-follow"), None);
    assert_eq!(
        row_label(&mut h, "link-menu-default"),
        Some("Open in default app".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-viewer"),
        Some("Open in viewer".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-folder"),
        Some("Open containing folder".into())
    );
}

/// The ids and texts of the open link menu's rows, among all it can offer.
fn menu_rows(h: &mut Harness<'_>) -> Vec<(&'static str, String)> {
    let ids = FOUR_ROWS.into_iter().chain(["link-menu-sync-open"]);
    ids.filter_map(|id| row_text(h, id).map(|text| (id, text)))
        .collect()
}

#[gpui::test]
fn ctrl_right_click_on_a_path_opens_the_same_menu_as_ctrl_shift_click(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, on) = notes_menu(cx, &dir);
    let expected = menu_rows(&mut h);
    assert_eq!(expected.len(), 3, "the click's menu: {expected:?}");
    h.keys("escape");
    assert!(!h.in_model("link-menu"), "Esc closes it");
    h.pty("s1", b"\x1b[?1000h\x1b[?1006h");
    h.set_clipboard("x");
    h.sent();

    h.right_click_with(on, ctrl());

    assert!(h.in_model("link-menu"), "the menu opens");
    assert_eq!(menu_rows(&mut h), expected);
    assert_eq!(
        h.sent_input("s1"),
        b"",
        "nothing is pasted, and the program hears neither press nor release"
    );
    assert_eq!(h.opened(), [], "nothing opens yet");
}

#[gpui::test]
fn ctrl_right_click_on_a_url_opens_it_and_no_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", format!("see {URL} here").as_bytes());
    h.set_clipboard("x");
    let on = h.cell_center("p1", 10, 0);

    h.right_click_with(on, ctrl());

    assert!(!h.in_model("link-menu"), "a URL opens no menu");
    assert_eq!(h.opened(), [Opened::Url(URL.to_owned())]);
    assert_eq!(h.sent_input("s1"), b"", "nothing is pasted");
}

#[gpui::test]
fn ctrl_right_click_off_a_link_and_a_plain_right_click_on_one_paste(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", format!("see {URL} here").as_bytes());
    h.set_clipboard("x");

    let off = h.cell_center("p1", 1, 0);
    h.right_click_with(off, ctrl());
    assert_eq!(h.sent_input("s1"), b"x", "Ctrl+right-click off a link");

    let on = h.cell_center("p1", 10, 0);
    h.right_click(on);
    assert_eq!(h.sent_input("s1"), b"x", "a plain right-click on a link");
    assert!(!h.in_model("link-menu"));
    assert_eq!(h.opened(), []);
}

#[gpui::test]
fn the_menu_on_this_pc_has_no_sync_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, _) = notes_menu(cx, &dir);
    assert!(h.in_model("link-menu-folder"), "the menu is open");
    assert!(!h.in_model("link-menu-sync-open"));
}

#[gpui::test]
fn the_menu_on_a_host_without_folder_fetch_has_no_sync_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1").shell("C:/wt/x").build();
    let mut h = support::remote_in_pane_with_features(cx, &dir, &json!({}), &["r1"], s1, &[]);
    h.host(&saved_remote()).pty("s1", b"see docs/notes.txt");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl_shift());
    assert!(h.in_model("link-menu-folder"), "the menu is open");
    assert!(!h.in_model("link-menu-sync-open"));
}

#[gpui::test]
fn ctrl_shift_click_on_a_path_with_a_line_names_vscode(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "src/main.rs");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"error at src/main.rs:12:5 here");
    let on = h.cell_center("p1", 12, 0);
    h.click(on, ctrl_shift());
    assert_eq!(
        row_label(&mut h, "link-menu-default"),
        Some("Open in VS Code".into())
    );
}

#[gpui::test]
fn the_viewer_entry_opens_the_viewer(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file, _) = notes_menu(cx, &dir);
    h.click_on("link-menu-viewer");
    assert_eq!(viewer_opens(&mut h), [file]);
    assert_eq!(h.opened(), [], "no default app");
}

#[gpui::test]
fn the_folder_entry_reveals_the_file(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file, _) = notes_menu(cx, &dir);
    h.click_on("link-menu-folder");
    assert_eq!(h.opened(), [Opened::Reveal(file)]);
}

#[gpui::test]
fn down_then_enter_picks_the_viewer(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file, _) = notes_menu(cx, &dir);
    h.keys("down");
    h.keys("enter");
    assert_eq!(viewer_opens(&mut h), [file]);
    assert_eq!(h.opened(), [], "no default app");
}

#[gpui::test]
fn down_down_enter_picks_follow(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, path) = follow_menu(cx, &dir);
    h.keys("down");
    h.keys("down");
    h.keys("enter");
    assert_eq!(follow_opens(&h.sent()), [(s1_file(&path), None)]);
    assert!(!h.in_model("link-menu"), "the pick closes the menu");
    assert_eq!(h.opened(), [], "no default app");
}

#[gpui::test]
fn the_follow_entry_opens_a_follow_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, path) = follow_menu(cx, &dir);
    h.click_on("link-menu-follow");
    let sent = h.sent();
    assert_eq!(
        follow_opens(&sent),
        [(s1_file(&path), None)],
        "the reading found, to This PC: {sent:?}"
    );
    assert_eq!(h.opened(), [], "no default app");
    assert_eq!(viewer_opens(&mut h), Vec::<PathBuf>::new(), "no viewer tab");
}

#[gpui::test]
fn the_follow_entry_names_a_linked_folder_by_its_link(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let real = dir.path().join("real");
    write_file(&real, "docs/notes.md");
    let linked = dir.path().join("linked");
    if !link_folder(&real, &linked) {
        // The OS made neither a symlink nor a junction: nothing to check.
        return;
    }
    let (mut h, path) = follow_menu_in(cx, &dir, &linked);
    h.click_on("link-menu-follow");
    let sent = h.sent();
    assert_eq!(
        follow_opens(&sent),
        [(s1_file(&path), None)],
        "the path through the link's name, not its target: {sent:?}"
    );
}

#[gpui::test]
fn a_follow_of_a_remote_pane_names_its_host_and_fetches_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1").shell("C:/wt/x").build();
    let mut h = support::remote_in_pane_with_features(
        cx,
        &dir,
        &json!({}),
        &["r1"],
        s1,
        &[FEATURE_FILE_TAIL],
    );
    h.sent();
    h.host(&saved_remote()).sent();
    h.host(&saved_remote()).pty("s1", b"see docs/notes.txt");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl_shift());
    assert!(
        h.in_model("link-menu-follow"),
        "the remote host follows files"
    );
    h.click_on("link-menu-follow");
    let host = HostKey::of(&saved_remote()).wire().map(str::to_owned);
    let sent = h.sent();
    assert_eq!(
        follow_opens(&sent),
        [(s1_file("docs/notes.txt"), host)],
        "the link's path as it stands, to This PC: {sent:?}"
    );
    let remote_sent = h.host(&saved_remote()).sent();
    let fetched = sent.iter().chain(&remote_sent).any(|msg| {
        matches!(
            msg,
            ClientMessage::FetchFile { .. }
                | ClientMessage::StatPath { .. }
                | ClientMessage::ListSessionFolders { .. }
        )
    });
    assert!(!fetched, "nothing is fetched or probed: {remote_sent:?}");
}

#[gpui::test]
fn escape_and_an_outside_click_close_the_link_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _, on) = notes_menu(cx, &dir);
    assert!(h.in_model("link-menu"));
    h.keys("escape");
    assert!(!h.in_model("link-menu"), "Esc closes the menu");
    assert_eq!(h.opened(), [], "and opens nothing");

    h.click(on, ctrl_shift());
    assert!(h.in_model("link-menu"));
    let grid = h.bounds("pane-grid-p1");
    let far = point(
        grid.origin.x + grid.size.width - px(10.0),
        grid.origin.y + grid.size.height - px(10.0),
    );
    assert!(
        !h.bounds("link-menu").contains(&far),
        "the click is over the pane, not the menu"
    );
    h.click(far, Modifiers::none());
    assert!(!h.in_model("link-menu"), "and a click outside it");
    assert_eq!(h.opened(), [], "which picked no entry");
    assert_eq!(viewer_opens(&mut h), Vec::<PathBuf>::new());
}

#[gpui::test]
fn the_menu_viewer_row_on_a_text_path_opens_the_viewer(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "docs/notes.md");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"wrote docs/notes.md");
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl_shift());
    h.click_on("link-menu-viewer");
    assert_eq!(h.opened(), [], "no default app");
    assert_eq!(viewer_opens(&mut h), [file]);
}

#[gpui::test]
fn the_menu_viewer_row_on_a_bare_name_after_a_full_path_views_its_sibling(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "a/b/c.html");
    let sibling = write_file(dir.path(), "a/b/d.html");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    let full = dir
        .path()
        .join("a/b/c.html")
        .to_string_lossy()
        .replace('\\', "/");
    let line = format!("{full} d.html");
    h.pty("s1", line.as_bytes());
    let on = h.cell_center("p1", full.chars().count() + 2, 0);
    h.click(on, ctrl_shift());
    h.click_on("link-menu-viewer");
    assert_eq!(h.opened(), [], "no default app");
    assert_eq!(viewer_opens(&mut h), [sibling], "{line}");
}

#[gpui::test]
fn the_menu_viewer_row_on_a_binary_opens_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "out/blob.dat");
    std::fs::write(&file, b"PK\0\x03binary").expect("make the file binary");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"wrote out/blob.dat");
    let on = h.cell_center("p1", 9, 0);
    h.click(on, ctrl_shift());
    h.click_on("link-menu-viewer");
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
    assert_eq!(
        viewer_opens(&mut h),
        Vec::<PathBuf>::new(),
        "the viewer can't show it"
    );
}

#[gpui::test]
fn the_link_tooltip_names_both_gestures(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "docs/notes.md");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("wrote docs/notes.md\r\nsee {URL}").as_bytes());
    let path = h.cell_center("p1", 9, 0);
    h.hover(path, Modifiers::none());
    assert!(!drawn(&mut h, BOTH_GESTURES), "no tip without Ctrl");
    h.hover(path, ctrl());
    assert!(drawn(&mut h, BOTH_GESTURES), "a path names both gestures");

    let url = h.cell_center("p1", 10, 1);
    h.hover(url, ctrl());
    assert!(drawn(&mut h, OPEN_ONLY), "a URL only opens");
    assert!(!drawn(&mut h, BOTH_GESTURES), "a URL has no options");

    h.set_modifiers(Modifiers::none());
    assert!(!drawn(&mut h, OPEN_ONLY), "releasing Ctrl hides the tip");
}

#[gpui::test]
fn a_local_path_link_still_opens_locally(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "docs/notes.md");
    let cwd = dir.path().to_string_lossy().into_owned();
    let mut h = attached(
        cx,
        &dir,
        session("s1")
            .shell(&cwd)
            .members(&[("r1", "main", &cwd)])
            .build(),
    );
    h.pty("s1", b"wrote docs/notes.md");
    let on = h.cell_center("p1", 9, 0);
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
    assert!(
        !h.sent()
            .iter()
            .any(|msg| matches!(msg, ClientMessage::FetchFile { .. })),
        "the local daemon's files open in place, never fetched"
    );
}

#[gpui::test]
fn soft_wrapped_path_opens_whole(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    let grid = h.bounds("pane-grid-p1");
    let cell = h.cell_center("p1", 1, 0).x - h.cell_center("p1", 0, 0).x;
    let cols = (grid.size.width / cell).floor();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small positive column count"
    )]
    let cols = cols as usize;
    let name = format!("{}.txt", "w".repeat(cols + 8));
    let rel = format!("docs/{name}");
    let file = write_file(dir.path(), &rel);
    h.pty("s1", rel.as_bytes());
    let text = h.grid_text("p1");
    assert!(
        text.get(1).is_some_and(|row| !row.is_empty()),
        "the path wraps onto a second row: {text:?}"
    );
    let on_second_row = h.cell_center("p1", 3, 1);
    h.pick_link(on_second_row);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn a_path_wrapped_inside_a_capped_reply_box_opens_whole(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    let grid = h.bounds("pane-grid-p1");
    let cell = h.cell_center("p1", 1, 0).x - h.cell_center("p1", 0, 0).x;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small positive column count"
    )]
    let cols = (grid.size.width / cell).floor() as usize;
    // ui-themes' reply box: `│` (U+2502) in the first and last columns, 2 pad
    // columns, the text held to a cap 20 columns short of the right border.
    let cap = cols - 20;
    let rel = format!("docs/{}.txt", "w".repeat(cap));
    let file = write_file(dir.path(), &rel);
    let (upper, lower) = rel.split_at(cap);
    h.pty(
        "s1",
        format!("\u{2502}  {upper}\x1b[{cols}G\u{2502}\r\n\u{2502}  {lower}\x1b[{cols}G\u{2502}")
            .as_bytes(),
    );
    let on_lower = h.cell_center("p1", 4, 1);
    h.hover(on_lower, ctrl());
    assert_eq!(h.hovered_link("p1"), Some(rel));
    h.pick_link(on_lower);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

/// The grid row and column where `needle` first shows in pane `p1`.
fn find_on_grid(h: &mut Harness<'_>, needle: &str) -> (usize, usize) {
    h.grid_text("p1")
        .iter()
        .enumerate()
        .find_map(|(r, text)| text.find(needle).map(|c| (r, text[..c].chars().count())))
        .expect("the text is on screen")
}

#[gpui::test]
fn a_path_with_spaces_underlines_and_opens_whole(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(
        dir.path(),
        "Program Files/Microsoft Visual Studio/notes.txt",
    );
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("at {shown} now").as_bytes());
    let (row, col) = h
        .grid_text("p1")
        .iter()
        .enumerate()
        .find_map(|(r, text)| text.find("Visual").map(|c| (r, text[..c].chars().count())))
        .expect("the path's Visual folder is on screen");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    h.cx.run_until_parked_with_frame(); // the existence check
    assert_eq!(
        h.hovered_link("p1"),
        Some(shown),
        "the whole spaced path is underlined"
    );
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn a_file_name_with_spaces_underlines_and_opens_whole(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(
        dir.path(),
        "Videos/SFO LCL Fam Video Draft 1 (levelled).mp4",
    );
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty(
        "s1",
        format!("I've made a levelled copy: {shown}. The speech no longer gets quieter.")
            .as_bytes(),
    );
    let (row, col) = find_on_grid(&mut h, "Draft");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    h.cx.run_until_parked_with_frame(); // the existence check
    assert_eq!(
        h.hovered_link("p1"),
        Some(shown),
        "the whole file name is underlined"
    );
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

/// Drag-selects exactly `needle` where it first shows in pane `p1`.
fn select_on_grid(h: &mut Harness<'_>, needle: &str) {
    let (row, col) = find_on_grid(h, needle);
    let last = col + needle.chars().count() - 1;
    let from = h.cell_center("p1", col, row);
    let to = h.cell_center("p1", last, row);
    h.drag(
        point(from.x - px(2.0), from.y),
        point(to.x + px(2.0), to.y),
        [Modifiers::none(); 2],
    );
}

#[gpui::test]
fn ctrl_click_inside_a_selection_opens_the_selected_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "Videos/My Draft 1 (levelled).mp4");
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("copy: {shown}. done").as_bytes());
    select_on_grid(&mut h, &shown);
    assert_eq!(
        h.clipboard().as_deref(),
        Some(shown.as_str()),
        "the path is selected"
    );

    let (row, col) = find_on_grid(&mut h, "Draft");
    let on = h.cell_center("p1", col, row);
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn ctrl_click_outside_a_selection_opens_the_link_under_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "Videos/My Draft 1 (levelled).mp4");
    let second = write_file(dir.path(), "src/bar.rs");
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("copy: {shown}. done src/bar.rs").as_bytes());
    select_on_grid(&mut h, &shown);

    let (row, col) = find_on_grid(&mut h, "bar.rs");
    let on = h.cell_center("p1", col, row);
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(second)]);
}

#[gpui::test]
fn a_hover_on_the_prose_still_widens_the_file_name_later(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(
        dir.path(),
        "Videos/SFO LCL Fam Video Draft 1 (levelled).mp4",
    );
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty(
        "s1",
        format!("I've made a levelled copy: {shown}. The speech no longer gets quieter.")
            .as_bytes(),
    );
    let (row, col) = find_on_grid(&mut h, "speech");
    let on_prose = h.cell_center("p1", col, row);
    h.hover(on_prose, ctrl());
    h.cx.run_until_parked_with_frame(); // the existence check
    assert_eq!(h.hovered_link("p1"), None, "the prose is not underlined");

    let (row, col) = find_on_grid(&mut h, "Draft");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        h.hovered_link("p1"),
        Some(shown),
        "the file name found by the first check is underlined whole"
    );
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn ctrl_click_on_a_selection_inside_a_link_opens_the_link(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/a.rs");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"see src/a.rs:12 now");
    select_on_grid(&mut h, "a.rs");
    assert_eq!(h.clipboard().as_deref(), Some("a.rs"), "a.rs is selected");

    let (row, col) = find_on_grid(&mut h, "a.rs");
    let on = h.cell_center("p1", col + 1, row);
    h.pick_link(on);
    assert_eq!(
        h.opened(),
        [Opened::VsCode {
            path: file,
            line: 12,
            column: 1,
        }]
    );
}

#[gpui::test]
fn ctrl_hover_inside_a_selection_underlines_the_selected_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    let shown = "Videos/My Draft 1 (levelled).mp4";
    h.pty("s1", format!("copy: {shown}. done").as_bytes());
    select_on_grid(&mut h, shown);

    let (row, col) = find_on_grid(&mut h, "Draft");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some(shown),
        "the selection reads as the path a Ctrl+click opens"
    );
    assert!(
        drawn(&mut h, BOTH_GESTURES),
        "the selection names both gestures"
    );
}

#[gpui::test]
fn releasing_ctrl_over_a_selection_removes_its_underline(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    let shown = "Videos/My Draft 1 (levelled).mp4";
    h.pty("s1", format!("copy: {shown}. done").as_bytes());
    select_on_grid(&mut h, shown);

    let (row, col) = find_on_grid(&mut h, "Draft");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some(shown),
        "the selection is underlined"
    );
    h.set_modifiers(Modifiers::none());
    assert_eq!(
        h.hovered_link("p1"),
        None,
        "releasing Ctrl takes the underline away"
    );
    assert!(!drawn(&mut h, BOTH_GESTURES), "and the tip with it");
}

#[gpui::test]
fn ctrl_hover_on_a_selection_inside_a_link_underlines_the_link(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "src/a.rs");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"see src/a.rs:12 now");
    select_on_grid(&mut h, "a.rs");

    let (row, col) = find_on_grid(&mut h, "a.rs");
    let on = h.cell_center("p1", col + 1, row);
    h.hover(on, ctrl());
    h.cx.run_until_parked_with_frame(); // the existence check
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("src/a.rs:12"),
        "the detected link wins over a selection inside it"
    );
}

#[gpui::test]
fn ctrl_hover_over_a_url_selection_underlines_only_the_url(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    let url = "https://example.com/a";
    h.pty("s1", format!("see {url} now").as_bytes());
    select_on_grid(&mut h, url);

    let (row, col) = find_on_grid(&mut h, url);
    let on = h.cell_center("p1", col + 10, row);
    h.hover(on, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some(url),
        "a URL selection is never read as a path"
    );
}

#[gpui::test]
fn prose_after_a_path_stays_split_when_no_spaced_file_exists(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let first = write_file(dir.path(), "foo.txt");
    let second = write_file(dir.path(), "src/bar.rs");
    let shown = first.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("see {shown} and then src/bar.rs").as_bytes());

    let (row, col) = find_on_grid(&mut h, " and then");
    let on_prose = h.cell_center("p1", col + 2, row);
    h.hover(on_prose, ctrl());
    h.cx.run_until_parked_with_frame(); // the existence check
    assert_eq!(h.hovered_link("p1"), None, "the prose is not underlined");

    let (row, col) = find_on_grid(&mut h, "foo.txt");
    let on_first = h.cell_center("p1", col, row);
    h.hover(on_first, ctrl());
    h.cx.run_until_parked_with_frame();
    assert_eq!(h.hovered_link("p1"), Some(shown), "the path alone");
    h.pick_link(on_first);

    let (row, col) = find_on_grid(&mut h, "bar.rs");
    let on_second = h.cell_center("p1", col, row);
    h.hover(on_second, ctrl());
    assert_eq!(h.hovered_link("p1").as_deref(), Some("src/bar.rs"));
    h.pick_link(on_second);
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(first), Opened::DefaultApp(second)]
    );
}

#[gpui::test]
fn quoted_path_with_spaces_widens_when_it_exists(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "my-docs/a b.txt");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty(
        "s1",
        b"open \"my-docs/a b.txt\" now\r\nopen \"none/a b.txt\" now",
    );

    let (row, col) = find_on_grid(&mut h, "none");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("none/a"),
        "a quoted run is not taken until its file is found"
    );

    let (row, col) = find_on_grid(&mut h, "b.txt");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("my-docs/a b.txt"),
        "the whole quoted path is underlined"
    );
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn hover_on_a_later_path_checks_its_own_readings(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "Program Files/App/a.txt");
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!(r"copied C:\temp\a.txt to {shown}").as_bytes());

    let (row, col) = find_on_grid(&mut h, "Files");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(
        h.hovered_link("p1"),
        Some(shown),
        "the later path's own spaced reading is checked"
    );
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn widen_survives_new_output_elsewhere_on_screen(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "Program Files/App/notes.txt");
    let shown = file.to_string_lossy().into_owned();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", format!("at {shown} now").as_bytes());
    let (row, col) = find_on_grid(&mut h, "Files");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(h.hovered_link("p1"), Some(shown.clone()));

    h.pty("s1", b"\r\n\r\nmore output");
    h.cx.run_until_parked_with_frame();
    assert_eq!(
        h.hovered_link("p1"),
        Some(shown),
        "the widen holds once other rows change"
    );
    h.pick_link(on);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn widen_holds_on_the_second_row_of_a_wrapped_path(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    let grid = h.bounds("pane-grid-p1");
    let cell = h.cell_center("p1", 1, 0).x - h.cell_center("p1", 0, 0).x;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small positive column count"
    )]
    let cols = (grid.size.width / cell).floor() as usize;
    let file = write_file(
        dir.path(),
        &format!("Program Files/{}/notes.txt", "w".repeat(cols)),
    );
    let shown = file.to_string_lossy().into_owned();
    h.pty("s1", format!("at {shown} now").as_bytes());
    let (row, col) = find_on_grid(&mut h, "Files");
    let on = h.cell_center("p1", col, row);
    h.hover(on, ctrl());
    assert_eq!(h.hovered_link("p1"), Some(shown));

    // The next row is the wrapped run of the long folder name; the click
    // reads that row's links afresh.
    let below = h.cell_center("p1", 0, row + 1);
    h.pick_link(below);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn ctrl_hover_underlines_only_the_hovered_link(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", b"https://a.example/one and https://b.example/two");
    let second = h.cell_center("p1", 30, 0);
    h.hover(second, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("https://b.example/two")
    );
    let first = h.cell_center("p1", 5, 0);
    h.hover(first, ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some("https://a.example/one")
    );
    let between = h.cell_center("p1", 23, 0);
    h.hover(between, ctrl());
    assert_eq!(h.hovered_link("p1"), None, "no link under the mouse");
}

#[gpui::test]
fn ctrl_click_on_a_link_wins_over_mouse_reporting(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", format!("\x1b[?1000hsee {URL}").as_bytes());
    let on = h.cell_center("p1", 10, 0);
    h.click(on, Modifiers::none());
    assert!(
        !h.sent_input("s1").is_empty(),
        "a plain click is reported to the child"
    );
    h.click(on, ctrl());
    assert_eq!(h.sent_input("s1"), b"", "no report for the link's click");
    assert_eq!(h.opened(), [Opened::Url(URL.to_owned())]);
}

#[gpui::test]
fn unresolvable_path_shows_a_toast(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"open docs/missing.md");
    let on = h.cell_center("p1", 8, 0);
    h.pick_link(on);
    assert_eq!(h.opened(), []);
    let toasts = h.root(|root, _| {
        root.toasts()
            .iter()
            .map(|toast| (toast.title.clone(), toast.detail.clone()))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        toasts,
        [(
            "Couldn't open".to_owned(),
            Some("No file found for docs/missing.md".to_owned())
        )]
    );
}

/// A shell in a fresh folder holding `tools/run.bat`, with a Ctrl+click on
/// the link to it made; returns the harness and the file.
fn bat_link_clicked<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> (Harness<'a>, PathBuf) {
    let file = write_file(dir.path(), "tools/run.bat");
    let mut h = attached(cx, dir, shell_in(dir.path()));
    h.pty("s1", b"run tools/run.bat");
    let on = h.cell_center("p1", 8, 0);
    h.pick_link(on);
    (h, file)
}

/// Clicks the run confirm's button `selector`.
fn press(h: &mut Harness<'_>, selector: &str) {
    let at = h.bounds(selector).center();
    h.click(at, Modifiers::none());
}

#[gpui::test]
fn ctrl_click_on_a_bat_asks_before_running(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file) = bat_link_clicked(cx, &dir);
    assert_eq!(h.opened(), [], "nothing runs before the answer");
    assert_eq!(
        h.run_confirm(),
        Some(("Run run.bat?".to_owned(), file.display().to_string()))
    );
    assert_eq!(
        h.root(|root, _| root.run_confirm_focus()).as_deref(),
        Some("run-confirm-cancel"),
        "Cancel has the focus first"
    );
}

#[gpui::test]
fn the_folder_entry_on_a_bat_does_not_ask(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "tools/run.bat");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", b"run tools/run.bat");
    let on = h.cell_center("p1", 8, 0);
    h.click(on, ctrl_shift());
    h.click_on("link-menu-folder");
    assert_eq!(h.opened(), [Opened::Reveal(file)]);
    assert_eq!(
        h.run_confirm(),
        None,
        "revealing runs nothing, so nothing asks"
    );
}

#[gpui::test]
fn run_in_the_confirm_opens_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file) = bat_link_clicked(cx, &dir);
    press(&mut h, "run-confirm-run");
    assert_eq!(h.opened(), [Opened::DefaultApp(file.clone())]);
    assert_eq!(h.run_confirm(), None);

    let on = h.cell_center("p1", 8, 0);
    h.pick_link(on);
    h.keys("tab tab enter");
    assert_eq!(
        h.opened(),
        [Opened::DefaultApp(file.clone()), Opened::DefaultApp(file)],
        "Tab twice reaches Run, and Enter presses it"
    );
}

#[gpui::test]
fn show_in_explorer_reveals_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, file) = bat_link_clicked(cx, &dir);
    h.keys("tab space");
    assert_eq!(h.opened(), [Opened::Reveal(file.clone())]);
    assert_eq!(h.run_confirm(), None);

    let on = h.cell_center("p1", 8, 0);
    h.pick_link(on);
    press(&mut h, "run-confirm-reveal");
    assert_eq!(
        h.opened(),
        [Opened::Reveal(file.clone()), Opened::Reveal(file)]
    );
}

#[gpui::test]
fn cancel_opens_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = bat_link_clicked(cx, &dir);
    h.keys("escape");
    assert_eq!(h.run_confirm(), None, "Esc closes the confirm");

    let on = h.cell_center("p1", 8, 0);
    h.pick_link(on);
    assert!(h.run_confirm().is_some());
    press(&mut h, "run-confirm-cancel");
    assert_eq!(h.run_confirm(), None);
    assert_eq!(h.opened(), []);
}

#[gpui::test]
fn run_confirm_escape_returns_focus_to_the_pane(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, _) = bat_link_clicked(cx, &dir);
    h.keys("escape");
    assert_eq!(h.run_confirm(), None, "Esc closes the confirm");
    h.keys("a");
    assert_eq!(h.sent_input("s1"), b"a", "the pane has the keyboard");
}

#[gpui::test]
fn boxed_link_border_is_not_clickable(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), &format!("docs/{}.md", "a".repeat(16)));
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty(
        "s1",
        "│ docs/aaaaaaaaaaaa │\r\n│ aaaa.md           │".as_bytes(),
    );
    for (col, row, what) in [
        (20, 0, "the right border"),
        (19, 0, "the right padding"),
        (0, 1, "the left border below"),
        (1, 1, "the left padding below"),
        (12, 1, "the padding past the tail"),
    ] {
        let at = h.cell_center("p1", col, row);
        h.hover(at, ctrl());
        assert_eq!(h.hovered_link("p1"), None, "{what} is not underlined");
        h.click(at, ctrl());
        assert_eq!(h.opened(), [], "{what} opens nothing");
    }
    let toasts = h.root(|root, _| root.toasts().len());
    assert_eq!(toasts, 0, "no open was tried");

    let on_tail = h.cell_center("p1", 3, 1);
    h.hover(on_tail, ctrl());
    assert_eq!(
        h.hovered_link("p1"),
        Some(format!("docs/{}.md", "a".repeat(16)))
    );
    h.pick_link(on_tail);
    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
}

#[gpui::test]
fn releasing_ctrl_removes_the_underline(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    h.pty("s1", format!("see {URL}").as_bytes());
    let on = h.cell_center("p1", 10, 0);
    h.hover(on, ctrl());
    assert_eq!(h.hovered_link("p1").as_deref(), Some(URL));
    h.set_modifiers(Modifiers::none());
    assert_eq!(h.hovered_link("p1"), None);
    h.set_modifiers(ctrl());
    assert_eq!(
        h.hovered_link("p1").as_deref(),
        Some(URL),
        "pressing Ctrl again over a still mouse brings it back"
    );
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

/// Every toast's kind, oldest first.
fn toast_kinds(h: &mut Harness<'_>) -> Vec<ToastKind> {
    h.root(|root, _| root.toasts().iter().map(|toast| toast.kind).collect())
}

#[gpui::test]
fn a_second_exec_link_while_the_confirm_is_open_is_dropped(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let (mut h, first) = bat_link_clicked(cx, &dir);
    let asked = Some(("Run run.bat?".to_owned(), first.display().to_string()));
    assert_eq!(h.run_confirm(), asked);
    // The backdrop takes every click, so a second request only comes from
    // a background check that finishes while the confirm is up.
    let second = write_file(dir.path(), "tools/two.cmd");
    h.root_update(|root, window, cx| root.ask_to_run(second, window, cx));
    assert_eq!(h.run_confirm(), asked, "the open confirm stays as it was");
    assert_eq!(h.opened(), [], "nothing runs");
    assert_eq!(
        toasts(&mut h),
        [(
            "Couldn't open".to_owned(),
            Some("Another dialog is open.".to_owned())
        )]
    );
    h.keys("escape");
    assert_eq!(h.run_confirm(), None, "no second confirm waits beneath");
    assert_eq!(h.opened(), []);
}

/// `native-ui.json` in the spec's ui dir as it stands, or an empty object.
fn ui_file(dir: &TestDir) -> Value {
    std::fs::read_to_string(dir.path().join("native-ui.json")).map_or_else(
        |_| json!({}),
        |text| serde_json::from_str(&text).expect("native-ui.json is JSON"),
    )
}

/// Edits `native-ui.json` by hand: lists `hosts` under `unc_hosts`, or
/// drops the key for `None`.
fn hand_edit_unc_hosts(dir: &TestDir, hosts: Option<&[&str]>) {
    let mut file = ui_file(dir);
    let object = file.as_object_mut().expect("native-ui.json is an object");
    match hosts {
        Some(hosts) => object.insert("unc_hosts".to_owned(), json!(hosts)),
        None => object.remove("unc_hosts"),
    };
    std::fs::write(
        dir.path().join("native-ui.json"),
        serde_json::to_vec_pretty(&file).expect("serialize native-ui.json"),
    )
    .expect("write native-ui.json");
}

#[gpui::test]
fn an_edit_to_unc_hosts_applies_on_the_next_click(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    h.pty("s1", br"see \\nas\share\notes.md");
    let on = h.cell_center("p1", 8, 0);
    let refused = (
        "Not opening a network path on nas".to_owned(),
        Some("Add it to unc_hosts in native-ui.json to allow it.".to_owned()),
    );

    h.pick_link(on);
    assert_eq!(h.opened(), []);
    assert_eq!(toasts(&mut h), std::slice::from_ref(&refused));

    hand_edit_unc_hosts(&dir, Some(&["NAS"]));
    h.pick_link(on);
    let opened = Opened::DefaultApp(PathBuf::from(r"\\nas\share\notes.md"));
    assert_eq!(
        h.opened(),
        std::slice::from_ref(&opened),
        "listed now, so it opens"
    );

    hand_edit_unc_hosts(&dir, None);
    h.pick_link(on);
    assert_eq!(h.opened(), [opened], "unlisted again, so it does not");
    assert_eq!(
        toasts(&mut h),
        std::slice::from_ref(&refused),
        "the second refusal of the same host updates the toast that is up"
    );
    assert_eq!(toast_kinds(&mut h), [ToastKind::Warning]);
}

/// A tab `t1` with `p1` on `s1` and `p2` on `s2`, both shells in `dir`'s
/// folder, their scrollback answered and `p1` holding the keyboard.
fn two_shell_panes<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let cwd = dir.path().to_string_lossy().into_owned();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("s1")),
        pane("p2", Some("s2")),
    );
    let fixture = Fixture {
        sessions: vec![
            session("s1").shell(&cwd).build(),
            session("s2").shell(&cwd).build(),
        ],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.answer_scrollback("s1", b"");
    h.answer_scrollback("s2", b"");
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p1", 0, 0);
    h.click(at, Modifiers::none());
    h.sent();
    h
}

/// The pane its tab has focused.
fn focused_pane(h: &mut Harness<'_>) -> Option<String> {
    h.root(|root, _| root.focused_pane())
}

#[gpui::test]
fn ctrl_shift_click_in_another_pane_moves_the_keyboard_there(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "docs/notes.md");
    let mut h = two_shell_panes(cx, &dir);
    assert_eq!(
        focused_pane(&mut h).as_deref(),
        Some("p1"),
        "p1 starts with the keyboard"
    );
    h.pty("s2", b"wrote docs/notes.md");
    let on = h.cell_center("p2", 9, 0);
    h.click(on, ctrl_shift());
    assert!(
        h.in_model("link-menu"),
        "the Ctrl+Shift+click opens the menu"
    );
    h.keys("escape");
    assert!(!h.in_model("link-menu"), "Esc closes the menu");
    assert_eq!(
        focused_pane(&mut h).as_deref(),
        Some("p2"),
        "the keyboard stays on the pane the click was in"
    );
}

/// [`two_shell_panes`] with `p2` popped out into a window of its own.
fn pane_popped<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut h = two_shell_panes(cx, dir);
    let key = PopoutKey::Pane {
        tab_id: "t1".to_owned(),
        pane_id: "p2".to_owned(),
    };
    assert_eq!(
        h.root_update(move |root, window, cx| root.open_popout(key, window, cx)),
        OpenOutcome::Opened
    );
    h
}

#[gpui::test]
fn link_menu_keys_act_only_in_its_window(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "docs/notes.md");
    let mut h = pane_popped(cx, &dir);
    h.pty("s1", b"wrote docs/notes.md");
    h.pty("s2", b"wrote docs/notes.md");
    h.cx.run_until_parked_with_frame();

    // The main window opens a menu of its own, which holds its keyboard.
    let in_main = h.cell_center("p1", 9, 0);
    h.click(in_main, ctrl_shift());
    assert!(h.in_model("link-menu"), "the main window's menu is open");

    // The pop-out then opens its menu, which the overlay owner moves to.
    let root = h.root.clone();
    let mut popout = h.popout_window();
    let at = popout
        .update(|_, cx| root.read(cx).pane_cell_center("p2", 9, 0, cx))
        .expect("p2 is laid out in the pop-out");
    popout.simulate_click(at, ctrl_shift());

    // Up and Enter in the main window, which draws no menu any more, drive none.
    h.keys("down enter");
    assert!(
        h.root(|root, _| root.link_menu_open()),
        "the pop-out's menu is open and stays open"
    );
    assert_eq!(h.opened(), [], "no entry was picked");
    assert_eq!(viewer_opens(&mut h), Vec::<PathBuf>::new(), "no viewer tab");
}

#[gpui::test]
fn ctrl_shift_click_in_the_main_window_opens_the_menu_there_beside_a_popout(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    write_file(dir.path(), "docs/notes.md");
    let mut h = pane_popped(cx, &dir);
    h.pty("s1", b"wrote docs/notes.md");
    // The pop-out draws last, as it does after its own terminal's output.
    h.pty("s2", b"wrote docs/notes.md");
    h.cx.run_until_parked_with_frame();

    let in_main = h.cell_center("p1", 9, 0);
    h.click(in_main, ctrl_shift());
    assert!(
        h.in_model("link-menu"),
        "the Ctrl+Shift+click opens the menu"
    );
    assert!(
        drawn(&mut h, "link-menu"),
        "the main window, where the click was, draws it"
    );
    let mut popout = h.popout_window();
    popout.run_until_parked_with_frame();
    assert!(
        popout.debug_bounds("link-menu").is_none(),
        "the pop-out draws no copy of it"
    );
}

#[gpui::test]
fn an_open_from_a_popout_finishes_in_the_main_window_after_the_popout_closes(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "tools/run.bat");
    let mut h = pane_popped(cx, &dir);
    h.pty("s2", b"run tools/run.bat");
    h.cx.run_until_parked_with_frame();

    let root = h.root.clone();
    let mut popout = h.popout_window();
    let at = popout
        .update(|_, cx| root.read(cx).pane_cell_center("p2", 8, 0, cx))
        .expect("p2 is laid out in the pop-out");

    // The pop-out closes in the same breath as the click it takes, while the
    // open's background work is still out: this task was queued first, and
    // the follow-up's task waits behind it in the same queue.
    let main = h.cx.update(|window, _| window.window_handle());
    let popout_handle =
        h.cx.windows()
            .into_iter()
            .find(|window| *window != main)
            .expect("a pop-out window is open");
    h.cx.spawn(|mut app: gpui::AsyncApp| async move {
        app.update_window(popout_handle, |_, window, _| window.remove_window())
            .ok();
    })
    .detach();

    popout.simulate_mouse_down(at, MouseButton::Left, ctrl());

    assert_eq!(h.window_count(), 1, "the pop-out is gone");
    assert_eq!(
        h.run_confirm(),
        Some(("Run run.bat?".to_owned(), file.display().to_string())),
        "the click's run confirm opens in the main window"
    );
}

#[gpui::test]
fn a_ui_save_keeps_hand_added_unc_hosts(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = attached(cx, &dir, session("s1").build());
    let panel = h.bounds("sidebar-panel");
    h.click(
        point(panel.center().x, panel.bottom() - px(10.0)),
        Modifiers::none(),
    );
    h.keys("ctrl-b");
    assert!(h.root(|root, _| root.sidebar_collapsed()), "hidden");
    let saved = ui_file(&dir);
    assert_eq!(saved["sidebar_collapsed"], json!(true), "{saved}");
    assert!(
        saved.get("unc_hosts").is_none(),
        "the client writes no unc_hosts of its own: {saved}"
    );

    hand_edit_unc_hosts(&dir, Some(&["nas", "files"]));
    h.click_on("activity-sessions");
    let saved = ui_file(&dir);
    assert_eq!(saved["sidebar_collapsed"], json!(false), "{saved}");
    assert_eq!(saved["unc_hosts"], json!(["nas", "files"]), "{saved}");
}

/// The request id of the `LoadChat` for `s1` among `sent`.
fn chat_load_request(sent: &[ClientMessage]) -> Option<String> {
    sent.iter().find_map(|msg| match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } if session_id == "s1" => request_id.clone(),
        _ => None,
    })
}

/// Agent session `s1` in `cwd`, alone in pane `p1` switched to its chat,
/// over a daemon that follows files when `file_tail` is set, with answer
/// `a1` reading `text` loaded.
fn chat_in<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    cwd: &Path,
    file_tail: bool,
    text: &str,
) -> Harness<'a> {
    let s1 = session("s1").cwd(&cwd.to_string_lossy()).build();
    let mut h = Harness::with(cx, dir, &Fixture::single(s1));
    h.answer_scrollback("s1", b"");
    if file_tail {
        file_tail_daemon(&mut h);
    }
    h.sent();
    h.click_on("pane-view-chat-p1");
    let request_id = chat_load_request(&h.sent()).expect("the toggle asks for the chat");
    h.send(DaemonMessage::Chat {
        session_id: "s1".to_owned(),
        entries: vec![ChatEntry::Answer {
            id: "a1".to_owned(),
            text: text.to_owned(),
            live: false,
        }],
        hidden: 0,
        screen: ChatScreen {
            composer: ComposerState::Ready,
            prompt: None,
        },
        request_id: Some(request_id),
        catching_up: false,
    });
    h
}

const CHAT_LOG: &str = "See [the log](logs/app.log) and [docs](https://example.com).";

/// Clicks a file link to `path` (with `anchor`) in `s1`'s chat, as a
/// Shift+click when `menu` is set.
fn chat_link_click(h: &mut Harness<'_>, path: &str, anchor: Option<&str>, menu: bool) {
    let (path, anchor) = (path.to_owned(), anchor.map(str::to_owned));
    h.root_update(move |root, window, cx| {
        let link = ChatFileLink {
            path: Path::new(&path),
            anchor: anchor.as_deref(),
            menu,
        };
        root.chat_file_link("s1", link, window, cx);
    });
}

#[gpui::test]
fn a_chat_file_link_is_drawn_as_a_link(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = chat_in(cx, &dir, dir.path(), false, CHAT_LOG);
    let links = h.root(|root, _| root.chat_answer_file_links("s1", "a1"));
    assert_eq!(links, [("logs/app.log".to_owned(), None)]);
}

/// Clicks across the first lines of what `selector` tags, from its top
/// left, until a click opens something; what it opened, empty when none
/// did.
fn click_until_opened(h: &mut Harness<'_>, selector: &str) -> Vec<Opened> {
    let bounds = h.bounds(selector);
    let bottom = bounds.bottom().min(bounds.top() + px(60.0));
    let mut y = bounds.top() + px(2.0);
    while y < bottom {
        let mut x = bounds.left() + px(2.0);
        while x < bounds.left() + px(120.0) {
            h.click(point(x, y), Modifiers::none());
            let opened = h.opened();
            if !opened.is_empty() {
                return opened;
            }
            x += px(6.0);
        }
        y += px(6.0);
    }
    Vec::new()
}

#[gpui::test]
fn a_click_on_a_code_span_path_in_a_chat_answer_opens_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(
        dir.path(),
        "city-142-ui-mocks/.tmp/mocks/screens/index.html",
    );
    let path = file.to_string_lossy().into_owned();
    let text = format!("`{path}` holds the four screens");
    let mut h = chat_in(cx, &dir, dir.path(), false, &text);
    let links = h.root(|root, _| root.chat_answer_file_links("s1", "a1"));
    assert_eq!(links, [(path, None)], "the code span's path is a file link");
    assert_eq!(
        click_until_opened(&mut h, "chat-row-p1-a1"),
        [Opened::DefaultApp(file)],
        "a click on the path opens it in its default app"
    );
}

#[gpui::test]
fn a_chat_link_with_a_line_anchor_opens_vscode_at_the_line(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "src/main.rs");
    let mut h = chat_in(cx, &dir, dir.path(), false, "See [main](src/main.rs#L7).");
    let links = h.root(|root, _| root.chat_answer_file_links("s1", "a1"));
    assert_eq!(links.len(), 1, "one file link: {links:?}");
    let (path, anchor) = links.first().cloned().expect("the file link");
    chat_link_click(&mut h, &path, anchor.as_deref(), false);
    assert!(!h.root(|root, _| root.link_menu_open()), "no menu");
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
fn a_shift_click_on_a_chat_file_link_opens_the_link_menu(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "logs/app.log");
    let mut h = chat_in(cx, &dir, dir.path(), true, CHAT_LOG);
    chat_link_click(&mut h, "logs/app.log", None, true);
    assert!(h.root(|root, _| root.link_menu_open()), "the menu opens");
    for id in FOUR_ROWS {
        assert!(h.in_model(id), "{id} is in the menu");
    }
    assert_eq!(
        row_label(&mut h, "link-menu-default"),
        Some("Open in default app".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-viewer"),
        Some("Open in viewer".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-follow"),
        Some("Follow in tab".into())
    );
    assert_eq!(
        row_label(&mut h, "link-menu-folder"),
        Some("Open containing folder".into())
    );
    h.click_on("link-menu-follow");
    let path = dir
        .path()
        .join("logs/app.log")
        .to_string_lossy()
        .into_owned();
    let sent = h.sent();
    assert_eq!(
        follow_opens(&sent),
        [(s1_file(&path), None)],
        "the session folder joined with the link's path: {sent:?}"
    );
    assert_eq!(h.opened(), [], "no default app");
}

/// Ctrl+right-clicks across the first lines of what `selector` tags until the
/// link menu opens, each point first given a plain right-click, which must
/// open nothing; whether the menu opened.
fn right_click_until_menu(h: &mut Harness<'_>, selector: &str) -> bool {
    let bounds = h.bounds(selector);
    let bottom = bounds.bottom().min(bounds.top() + px(60.0));
    let mut y = bounds.top() + px(2.0);
    while y < bottom {
        let mut x = bounds.left() + px(2.0);
        while x < bounds.left() + px(120.0) {
            h.right_click(point(x, y));
            assert!(!h.in_model("link-menu"), "a plain right-click at {x}, {y}");
            h.right_click_with(point(x, y), ctrl());
            if h.in_model("link-menu") {
                return true;
            }
            x += px(6.0);
        }
        y += px(6.0);
    }
    false
}

#[gpui::test]
fn ctrl_right_click_on_a_chat_file_link_opens_the_link_menu_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "logs/app.log");
    let text = "[the log](logs/app.log) says so";
    let mut h = chat_in(cx, &dir, dir.path(), false, text);

    assert!(
        right_click_until_menu(&mut h, "chat-row-p1-a1"),
        "Ctrl+right-click on the link opens the menu"
    );
    assert_eq!(h.opened(), [], "nothing opens yet");

    h.keys("down");
    h.keys("enter");
    assert_eq!(viewer_opens(&mut h), [file], "the menu holds the keyboard");
    assert!(!h.in_model("link-menu"), "no second menu");
}

#[gpui::test]
fn a_chat_file_link_menu_on_a_host_without_file_tail_has_no_follow_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    write_file(dir.path(), "logs/app.log");
    let mut h = chat_in(cx, &dir, dir.path(), false, CHAT_LOG);
    chat_link_click(&mut h, "logs/app.log", None, true);
    assert!(h.root(|root, _| root.link_menu_open()), "the menu opens");
    for id in ["link-menu-default", "link-menu-viewer", "link-menu-folder"] {
        assert!(h.in_model(id), "{id} is in the menu");
    }
    assert!(!h.in_model("link-menu-follow"), "no follow row");
    assert_eq!(row_label(&mut h, "link-menu-follow"), None);
}

#[gpui::test]
fn a_plain_click_on_a_chat_file_link_opens_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "logs/app.log");
    let mut h = chat_in(cx, &dir, dir.path(), true, CHAT_LOG);
    chat_link_click(&mut h, "logs/app.log", None, false);
    assert!(!h.root(|root, _| root.link_menu_open()), "no menu");
    assert_eq!(h.opened(), [Opened::DefaultApp(file.clone())]);
    chat_link_click(&mut h, "logs/app.log", Some("L7"), false);
    assert!(!h.root(|root, _| root.link_menu_open()), "no menu");
    assert_eq!(
        h.opened(),
        [
            Opened::DefaultApp(file.clone()),
            Opened::VsCode {
                path: file,
                line: 7,
                column: 1,
            },
        ]
    );
}

#[gpui::test]
fn the_desktop_chat_does_not_link_an_issue_identifier(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = chat_in(cx, &dir, dir.path(), false, "See RT-12 for it.");
    h.send(linear(&["RT"], true));
    h.cx.run_until_parked_with_frame();

    assert_eq!(
        click_until_opened(&mut h, "chat-row-p1-a1"),
        Vec::<Opened>::new(),
        "a click on the identifier opens nothing"
    );
    let asked = h
        .sent()
        .into_iter()
        .filter(|msg| matches!(msg, ClientMessage::GetLinearIssues { .. }))
        .count();
    assert_eq!(asked, 0, "the desktop chat asks nothing");
}

// ── Following a remote log ─────────────────────────────────────────────────

/// The tip over a link a Ctrl+click follows, in pane `p2`.
const FOLLOW_TIP: &str = "pane-link-tip-p2=Ctrl+click to follow · Ctrl+Shift+click for options";
/// The tip over any other path, in pane `p2`.
const OPEN_TIP: &str = "pane-link-tip-p2=Ctrl+click to open · Ctrl+Shift+click for options";

/// The features of a remote host that lists a session's folders and
/// follows files.
const FOLLOWING: [&str; 3] = [
    FEATURE_FILE_TAIL,
    protocol::FEATURE_FOLDER_FETCH,
    protocol::FEATURE_SESSION_FOLDERS,
];

/// The log most specs click, on the remote host, as they compare paths.
const BUILD_LOG: &str = "C:/wt/x/logs/build.log";
/// [`BUILD_LOG`] as its follow names it.
const FOLLOWED_LOG: &str = r"C:\wt\x\logs\build.log";

/// Shell `s1` of the saved remote host, which lists `features`, in pane
/// `p2` with `text` on its first row.
fn remote_row<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    features: &[&str],
    text: &str,
) -> Harness<'a> {
    let s1 = session("s1").shell("C:/wt/x").worktree("r1").build();
    remote_row_of(cx, dir, (s1, features), text)
}

/// [`remote_row`] showing the shell `s1` in place of its own.
fn remote_row_of<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    (s1, features): (SessionSnapshot, &[&str]),
    text: &str,
) -> Harness<'a> {
    let repos = ["r1", "r2"];
    let mut h = support::remote_in_pane_with_features(cx, dir, &json!({}), &repos, s1, features);
    save_fetches_under(&mut h, dir);
    h.host(&saved_remote()).pty("s1", text.as_bytes());
    h.sent();
    h.host(&saved_remote()).sent();
    h
}

/// Saves fetched files under `dir`, so a fetch is not refused for want of
/// a folder.
fn save_fetches_under(h: &mut Harness<'_>, dir: &TestDir) {
    let root = dir.path().join("remote-files");
    h.root_update(move |view, _, _| view.set_remote_files_root(root));
}

/// What the saved remote host was asked while a link was looked up.
#[derive(Debug, Default, PartialEq, Eq)]
struct Asked {
    /// The absolute paths asked about, with `/`, in order.
    looked_up: Vec<String>,
    /// How many files were fetched.
    fetches: usize,
}

/// `path` under the worktree `worktree`, with `/`.
fn under(worktree: Option<&str>, path: &str) -> String {
    let root = worktree.map_or_else(String::new, |root| format!("{root}/"));
    format!("{root}{path}").replace('\\', "/")
}

/// What `path` names on a host holding only the files `files`.
fn kind_among(files: &[&str], path: &str) -> protocol::PathKind {
    if files.contains(&path) {
        protocol::PathKind::File
    } else {
        protocol::PathKind::Missing
    }
}

/// The answer of a host holding only the files `files` to `msg`, noted in
/// `asked`; `None` for a message that is no lookup. A session's folders are
/// the worktree `C:/wt/x` alone.
fn lookup_answer(msg: &ClientMessage, files: &[&str], asked: &mut Asked) -> Option<DaemonMessage> {
    let mut stat = |id: &str, path: String| {
        let kind = kind_among(files, &path);
        asked.looked_up.push(path);
        DaemonMessage::PathStat {
            id: id.to_owned(),
            kind,
            size: 0,
            modified: None,
        }
    };
    match msg {
        ClientMessage::ListSessionFolders { id, .. } => Some(DaemonMessage::SessionFolders {
            id: id.clone(),
            folders: vec![protocol::SessionFolder {
                repo_id: "r1".to_owned(),
                repo_name: "r1".to_owned(),
                path: "C:/wt/x".to_owned(),
            }],
            error: None,
        }),
        ClientMessage::StatPath {
            id,
            worktree_path,
            path,
            ..
        } => Some(stat(id, under(worktree_path.as_deref(), path))),
        ClientMessage::StatHostPath { id, path } => Some(stat(id, under(None, path))),
        ClientMessage::FetchFile { .. } | ClientMessage::FetchHostFile { .. } => {
            asked.fetches += 1;
            None
        }
        _ => None,
    }
}

/// Answers the saved remote host's lookups, as a host holding only the
/// files `files` (absolute, with `/`), until it is asked no more.
fn answer_lookups(h: &mut Harness<'_>, files: &[&str]) -> Asked {
    let mut asked = Asked::default();
    loop {
        let sent = h.host(&saved_remote()).sent();
        let answers: Vec<_> = sent
            .iter()
            .filter_map(|msg| lookup_answer(msg, files, &mut asked))
            .collect();
        if answers.is_empty() {
            return asked;
        }
        for answer in answers {
            h.host(&saved_remote()).send(answer);
        }
    }
}

/// The follow tabs asked of This PC once the saved remote host, holding
/// only the files `files`, answered every lookup, and whether a file was
/// fetched.
fn follows_and_fetches(
    h: &mut Harness<'_>,
    files: &[&str],
) -> (Vec<(FollowSource, Option<String>)>, bool) {
    let asked = answer_lookups(h, files);
    (follow_opens(&h.sent()), asked.fetches > 0)
}

/// A follow of `path` in `s1` of the saved remote host.
fn remote_follow(path: &str) -> (FollowSource, Option<String>) {
    let host = HostKey::of(&saved_remote()).wire().map(str::to_owned);
    (s1_file(path), host)
}

/// Ctrl+clicks `see <path>` in a pane of a remote host listing `features`
/// that holds `file`; what [`follows_and_fetches`] then reads.
fn ctrl_click_remote(
    cx: &mut TestAppContext,
    features: &[&str],
    (path, file): (&str, &str),
) -> (Vec<(FollowSource, Option<String>)>, bool) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, features, &format!("see {path}"));
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());
    assert_eq!(h.opened(), [], "nothing opens on This PC");
    follows_and_fetches(&mut h, &[file])
}

#[gpui::test]
fn ctrl_click_on_a_remote_log_follows_it_in_a_tab(cx: &mut TestAppContext) {
    let read = ctrl_click_remote(cx, &FOLLOWING, ("logs/build.log", BUILD_LOG));
    assert_eq!(read, (vec![remote_follow(FOLLOWED_LOG)], false));
}

#[gpui::test]
fn ctrl_click_on_a_remote_out_file_in_capitals_follows_it(cx: &mut TestAppContext) {
    let read = ctrl_click_remote(cx, &FOLLOWING, ("logs/build.OUT", "C:/wt/x/logs/build.OUT"));
    let followed = remote_follow(r"C:\wt\x\logs\build.OUT");
    assert_eq!(read, (vec![followed], false));
}

#[gpui::test]
fn ctrl_click_on_a_remote_output_file_follows_it(cx: &mut TestAppContext) {
    let features = [&FOLLOWING[..], &[protocol::FEATURE_HOST_PATHS]].concat();
    let read = ctrl_click_remote(cx, &features, ("/tmp/task.output", "/tmp/task.output"));
    assert_eq!(read, (vec![remote_follow("/tmp/task.output")], false));
}

#[gpui::test]
fn ctrl_click_on_a_remote_log_at_a_line_fetches_it(cx: &mut TestAppContext) {
    let read = ctrl_click_remote(cx, &FOLLOWING, ("logs/build.log:12", BUILD_LOG));
    assert_eq!(read, (Vec::new(), true));
}

#[gpui::test]
fn ctrl_click_on_a_remote_text_file_fetches_it(cx: &mut TestAppContext) {
    let read = ctrl_click_remote(cx, &FOLLOWING, ("docs/notes.txt", "C:/wt/x/docs/notes.txt"));
    assert_eq!(read, (Vec::new(), true));
}

#[gpui::test]
fn ctrl_click_on_a_remote_packed_log_fetches_it(cx: &mut TestAppContext) {
    let read = ctrl_click_remote(
        cx,
        &FOLLOWING,
        ("logs/build.log.gz", "C:/wt/x/logs/build.log.gz"),
    );
    assert_eq!(read, (Vec::new(), true));
}

#[gpui::test]
fn ctrl_click_on_a_log_of_a_host_without_file_tail_fetches_it(cx: &mut TestAppContext) {
    let read = ctrl_click_remote(cx, &FOLLOWING[1..], ("logs/build.log", BUILD_LOG));
    assert_eq!(read, (Vec::new(), true));
}

#[gpui::test]
fn ctrl_click_on_a_log_of_this_pc_opens_the_default_app(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let file = write_file(dir.path(), "logs/build.log");
    let mut h = attached(cx, &dir, shell_in(dir.path()));
    file_tail_daemon(&mut h);
    h.sent();
    h.pty("s1", b"see logs/build.log");
    let on = h.cell_center("p1", 6, 0);
    h.hover(on, ctrl());
    assert!(drawn(&mut h, BOTH_GESTURES), "the tip says it opens");

    h.click(on, ctrl());

    assert_eq!(h.opened(), [Opened::DefaultApp(file)]);
    assert_eq!(follow_opens(&h.sent()), [], "no follow tab");
}

#[gpui::test]
fn the_menus_default_app_row_on_a_remote_log_fetches_it(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl_shift());
    h.click_on("link-menu-default");
    assert_eq!(
        follows_and_fetches(&mut h, &[BUILD_LOG]),
        (Vec::new(), true)
    );
}

#[gpui::test]
fn a_second_ctrl_click_on_a_remote_log_asks_for_the_same_follow(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    for click in ["first", "second"] {
        h.click(on, ctrl());
        assert_eq!(
            follows_and_fetches(&mut h, &[BUILD_LOG]),
            (vec![remote_follow(FOLLOWED_LOG)], false),
            "the {click} click"
        );
    }
}

#[gpui::test]
fn the_tip_over_a_remote_log_says_follow_while_its_host_follows_files(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING[1..], "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.hover(on, ctrl());
    assert!(drawn(&mut h, OPEN_TIP), "a host without file_tail fetches");

    let mut features = support::daemon_features();
    features.extend(FOLLOWING.map(str::to_owned));
    let mut conn = Connection::for_target(saved_remote());
    conn.on_connecting();
    conn.on_socket_open(8787);
    conn.on_welcome(support::PROTOCOL, features, None);
    h.host(&saved_remote()).event(NetEvent::State(conn));
    assert!(drawn(&mut h, FOLLOW_TIP), "its Welcome now lists file_tail");
    assert!(!drawn(&mut h, OPEN_TIP));

    let lost = Connection::for_target(saved_remote());
    h.host(&saved_remote()).event(NetEvent::State(lost));
    assert!(!drawn(&mut h, FOLLOW_TIP), "a lost host follows nothing");
}

#[gpui::test]
fn the_tip_over_a_remote_text_file_says_open(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see docs/notes.txt");
    let on = h.cell_center("p2", 6, 0);
    h.hover(on, ctrl());
    assert!(drawn(&mut h, OPEN_TIP));
}

#[gpui::test]
fn a_click_on_a_remote_log_in_a_chat_follows_it_and_one_at_a_line_fetches(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1").cwd("C:/wt/x").worktree("r1").build();
    let mut h =
        support::remote_in_pane_with_features(cx, &dir, &json!({}), &["r1"], s1, &FOLLOWING);
    save_fetches_under(&mut h, &dir);
    h.root_update(|root, window, cx| root.toggle_pane_view("p2", window, cx));
    assert!(
        chat_load_request(&h.host(&saved_remote()).sent()).is_some(),
        "the chat is the remote host's"
    );
    h.sent();

    chat_link_click(&mut h, "logs/app.log", None, false);
    let files = ["C:/wt/x/logs/app.log"];
    assert_eq!(
        follows_and_fetches(&mut h, &files),
        (vec![remote_follow(r"C:\wt\x\logs\app.log")], false)
    );

    chat_link_click(&mut h, "logs/app.log", Some("L7"), false);
    assert_eq!(follows_and_fetches(&mut h, &files), (Vec::new(), true));
}

#[gpui::test]
fn after_a_cd_a_click_on_a_log_follows_it_in_the_new_folder(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see ./build.log");
    let moved = session("s1").shell("C:/wt/x/logs").worktree("r1").build();
    h.host(&saved_remote()).send(DaemonMessage::Sessions {
        sessions: vec![moved],
    });
    h.host(&saved_remote()).sent();
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());

    let asked = answer_lookups(&mut h, &[BUILD_LOG, "C:/wt/x/build.log"]);

    assert_eq!(asked.looked_up, [BUILD_LOG], "the shell's folder first");
    assert_eq!(asked.fetches, 0);
    assert_eq!(follow_opens(&h.sent()), [remote_follow(FOLLOWED_LOG)]);
}

#[gpui::test]
fn a_log_only_in_the_second_members_worktree_is_followed_there(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let s1 = session("s1")
        .shell("C:/wt/a")
        .members(&[("r1", "feat", "C:/wt/a"), ("r2", "feat", "C:/wt/b")])
        .build();
    let mut h = remote_row_of(cx, &dir, (s1, &FOLLOWING), "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());

    let asked = answer_lookups(&mut h, &["C:/wt/b/logs/build.log"]);

    assert_eq!(
        asked.looked_up,
        ["C:/wt/a/logs/build.log", "C:/wt/b/logs/build.log"]
    );
    assert_eq!(asked.fetches, 0);
    assert_eq!(
        follow_opens(&h.sent()),
        [remote_follow(r"C:\wt\b\logs\build.log")]
    );
}

#[gpui::test]
fn a_log_found_by_one_batch_lookup_is_followed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let features = [&FOLLOWING[..], &[protocol::FEATURE_STAT_BATCH]].concat();
    let s1 = session("s1").shell("C:/wt/x/sub").worktree("r1").build();
    let mut h = remote_row_of(cx, &dir, (s1, &features), "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());
    let sent = h.host(&saved_remote()).sent();
    let (id, readings) = sent
        .into_iter()
        .find_map(|msg| match msg {
            ClientMessage::StatPaths { id, targets } => Some((id, targets.len())),
            _ => None,
        })
        .expect("the readings are asked about in one batch");
    assert_eq!(readings, 2, "under the shell's folder, then the worktree");
    let entry = |kind| protocol::PathStatEntry {
        kind,
        size: 0,
        modified: None,
    };
    h.host(&saved_remote()).send(DaemonMessage::PathStats {
        id,
        stats: vec![
            entry(protocol::PathKind::Missing),
            entry(protocol::PathKind::File),
        ],
    });

    assert_eq!(follow_opens(&h.sent()), [remote_follow(FOLLOWED_LOG)]);
}

#[gpui::test]
fn a_clicked_log_the_host_does_not_find_is_fetched(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());

    let asked = answer_lookups(&mut h, &[]);

    assert_eq!(asked.looked_up, [BUILD_LOG]);
    assert_eq!(asked.fetches, 1, "the fetch says what is wrong");
    assert_eq!(follow_opens(&h.sent()), []);
}

#[gpui::test]
fn a_clicked_log_whose_folders_the_host_cannot_list_says_the_fetchs_error(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, r"see D:\other\build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());
    let sent = h.host(&saved_remote()).sent();
    let id = sent
        .iter()
        .find_map(|msg| match msg {
            ClientMessage::ListSessionFolders { id, .. } => Some(id.clone()),
            _ => None,
        })
        .expect("the host is asked for the session's folders");
    h.host(&saved_remote()).send(DaemonMessage::SessionFolders {
        id,
        folders: Vec::new(),
        error: Some("git failed".to_owned()),
    });

    assert_eq!(follow_opens(&h.sent()), []);
    assert!(toasted(&mut h, "Couldn't fetch build.log"));
}

/// Whether a toast titled `title` shows.
fn toasted(h: &mut Harness<'_>, title: &str) -> bool {
    h.root(|root, _| root.toasts().iter().any(|toast| toast.title == title))
}

#[gpui::test]
fn two_quick_clicks_on_a_log_look_it_up_once_and_open_one_tab(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());
    h.click(on, ctrl());

    let asked = answer_lookups(&mut h, &[BUILD_LOG]);

    assert_eq!(asked.looked_up, [BUILD_LOG], "one lookup");
    assert_eq!(follow_opens(&h.sent()), [remote_follow(FOLLOWED_LOG)]);
}

#[gpui::test]
fn a_clicked_log_found_after_its_pane_closed_opens_nothing(cx: &mut TestAppContext) {
    for files in [&[BUILD_LOG][..], &[]] {
        let dir = TestDir::new();
        let mut h = remote_row(cx, &dir, &FOLLOWING, "see logs/build.log");
        let on = h.cell_center("p2", 6, 0);
        h.click(on, ctrl());
        h.send(DaemonMessage::Tabs {
            tabs: vec![tab("t1", &pane("p1", Some("a1")))],
        });

        let asked = answer_lookups(&mut h, files);

        assert_eq!(asked.fetches, 0, "{files:?}");
        assert_eq!(follow_opens(&h.sent()), [], "{files:?}");
    }
}

#[gpui::test]
fn a_host_lost_while_a_clicked_log_is_looked_up_says_so(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = remote_row(cx, &dir, &FOLLOWING, "see logs/build.log");
    let on = h.cell_center("p2", 6, 0);
    h.click(on, ctrl());
    let lost = Connection::for_target(saved_remote());
    h.host(&saved_remote()).event(NetEvent::State(lost));

    assert_eq!(follow_opens(&h.sent()), []);
    assert!(toasted(&mut h, "Couldn't fetch build.log"));
}
