//! The phone's read of the release feed: once at launch, and again on a
//! return to the foreground once six hours of wall time have passed since the
//! last successful read, whether or not the device slept meanwhile; a failed
//! read is tried again at the next return.

use crate::support;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use daemon_client::device_tokens::DeviceTokenStore as _;
use gpui::{BackGesturePhase, TestAppContext, WindowVisibility, point, px};
use protocol::{
    ClientMessage, DaemonMessage, FEATURE_CLIENT_UPDATE, FEATURE_CLIENT_UPDATE_REMOTE,
    FEATURE_REMOTE_UPDATE,
};
use rustling_tulip_native::phone::PhoneRoot;
use rustling_tulip_native::phone::push::FakePushPlatform;
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::update::Breaks;
use rustling_tulip_native::{
    Connection, HostUpdateDialogView, NetCommand, NetEvent, TOAST_LIFETIME, ToastKind, ToastSpec,
};
use serde_json::json;
use support::{Harness, REMOTE, TestDir, repo, saved_remote, seed_ui, session};

/// How long a successful read holds before the next one is due.
const READ_EVERY: Duration = Duration::from_hours(6);

/// Sends the phone to the background and brings it back.
fn return_to_the_foreground(h: &mut Harness<'_>) {
    h.cx.simulate_visibility_change(WindowVisibility::Hidden);
    h.cx.run_until_parked_with_frame();
    h.cx.simulate_visibility_change(WindowVisibility::Visible);
    h.cx.run_until_parked_with_frame();
}

/// Times the phone's release feed on a wall clock the spec moves, starting
/// at the system's time now, so the launch read lies at or before it.
fn wall_clock(h: &mut Harness<'_>) -> Rc<Cell<i64>> {
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).expect("the time fits in i64"))
        .expect("the system clock is past the epoch");
    let wall = Rc::new(Cell::new(start));
    let read = Rc::clone(&wall);
    h.cx.update(|window, cx| {
        let phone = window
            .root::<PhoneRoot>()
            .flatten()
            .expect("the window's root is the phone's");
        phone.update(cx, |phone, _| phone.set_wall_clock(move || read.get()));
    });
    wall
}

/// Moves `wall` on by `by`.
fn advance_wall(wall: &Cell<i64>, by: Duration) {
    let by = i64::try_from(by.as_millis()).expect("the step fits in i64");
    wall.set(
        wall.get()
            .checked_add(by)
            .expect("the wall clock stays in range"),
    );
}

#[gpui::test]
fn the_phone_reads_the_feed_once_at_launch(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let h = Harness::phone(cx, &dir);

    assert_eq!(h.updater().newest_reads(), 1);
}

#[gpui::test]
fn a_return_to_the_foreground_inside_six_hours_reads_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);
    h.updater().offer_newest("1.0.0");

    advance_wall(&wall, READ_EVERY.saturating_sub(Duration::from_secs(1)));
    return_to_the_foreground(&mut h);

    assert_eq!(
        h.updater().newest_reads(),
        1,
        "the launch read holds for six hours"
    );
}

#[gpui::test]
fn a_return_after_six_hours_reads_again(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);

    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    h.advance(READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(&mut h);

    assert_eq!(h.updater().newest_reads(), 2);
}

#[gpui::test]
fn a_return_after_six_hours_of_wall_time_reads_again_though_the_monotonic_clock_did_not_move(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);

    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(&mut h);

    assert_eq!(
        h.updater().newest_reads(),
        2,
        "a device asleep for six hours is due a read"
    );
}

#[gpui::test]
fn a_failed_read_is_tried_again_at_the_next_return(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = Harness::phone(cx, &dir);
    let wall = wall_clock(&mut h);
    h.updater().fail_newest("offline");

    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(&mut h);
    assert_eq!(h.updater().newest_reads(), 2, "the read is due again");

    return_to_the_foreground(&mut h);
    assert_eq!(
        h.updater().newest_reads(),
        3,
        "a failed read leaves the next one due"
    );
}

/// The newest release the feed lists in the update specs.
const NEWEST: &str = "99.0.0";
/// A release older than [`NEWEST`].
const OLD_RELEASE: &str = "0.0.1";
/// The second tailnet host the two-host specs save.
const DEN: &str = "den.tail1234.ts.net";

fn den() -> Target {
    Target::tailnet(DEN, Some(8787))
}

/// The key `target`'s Home header is tagged with.
fn wire(target: &Target) -> String {
    HostKey::of(target)
        .wire()
        .expect("a tailnet host has a wire key")
        .to_owned()
}

/// Whether the last frame drew what `selector` tags.
fn drawn(h: &mut Harness<'_>, selector: &str) -> bool {
    h.bounds(selector).size.width > px(0.0)
}

/// The release feed's next read lists `version`: six hours of wall time
/// pass and the phone comes back to the foreground.
fn feed_lists(h: &mut Harness<'_>, version: &str) {
    let wall = wall_clock(h);
    h.updater().offer_newest(version);
    advance_wall(&wall, READ_EVERY + Duration::from_secs(1));
    return_to_the_foreground(h);
}

/// A phone with [`REMOTE`] saved, holding a token.
fn saved_phone<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h
}

/// A phone with [`REMOTE`] and [`DEN`] saved, each holding a token.
fn two_host_phone<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [
            { "name": REMOTE, "port": 8787 },
            { "name": DEN, "port": 8787 },
        ] }),
    );
    let h = Harness::phone(cx, dir);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    h.tokens().set(DEN, "t2").expect("seed a token");
    h
}

/// Opens `target`, its daemon on release `version` (none reported for
/// `None`) and listing `extra`, running session `id` in repo r1.
fn open_on(h: &mut Harness<'_>, target: &Target, version: Option<&str>, extra: &[&str], id: &str) {
    let mut host = h.host(target);
    match version {
        Some(version) => host.connect_with_version_and_features(version, extra),
        None => host.connect_with_features(extra),
    }
    host.send(DaemonMessage::Repos {
        repos: vec![repo("r1", "C:/r1")],
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![session(id).in_repo("r1").build()],
    });
}

/// Opens Settings, then its Hosts page, where the saved hosts' rows draw.
fn open_hosts(h: &mut Harness<'_>) {
    h.click_on("phone-settings-open");
    h.click_on("phone-settings-row-hosts");
}

/// The selector of the Behind badge on `name`'s Hosts row.
fn behind_badge(name: &str) -> String {
    format!("phone-host-behind-{name}")
}

#[gpui::test]
fn a_host_behind_the_newest_release_shows_a_behind_badge_on_its_row(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    feed_lists(&mut h, NEWEST);
    open_on(&mut h, &saved_remote(), Some(OLD_RELEASE), &[], "a");

    open_hosts(&mut h);

    assert!(
        drawn(&mut h, &behind_badge(REMOTE)),
        "a host older than the newest release is behind"
    );
}

#[gpui::test]
fn a_host_on_the_newest_release_shows_no_badge(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    feed_lists(&mut h, NEWEST);
    open_on(&mut h, &saved_remote(), Some(NEWEST), &[], "a");

    open_hosts(&mut h);

    assert!(drawn(&mut h, &format!("phone-host-row-{REMOTE}")));
    assert!(!drawn(&mut h, &behind_badge(REMOTE)));
}

#[gpui::test]
fn a_host_that_reports_no_version_shows_no_badge(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    feed_lists(&mut h, NEWEST);
    open_on(&mut h, &saved_remote(), None, &[], "a");

    open_hosts(&mut h);

    assert!(drawn(&mut h, &format!("phone-host-row-{REMOTE}")));
    assert!(!drawn(&mut h, &behind_badge(REMOTE)));
}

#[gpui::test]
fn the_home_header_shows_the_same_badge(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_host_phone(cx, &dir);
    feed_lists(&mut h, NEWEST);
    open_on(&mut h, &saved_remote(), Some(OLD_RELEASE), &[], "a");
    open_on(&mut h, &den(), Some(NEWEST), &[], "b");

    let remote = wire(&saved_remote());
    let den_wire = wire(&den());
    assert!(drawn(&mut h, &format!("phone-home-host-{remote}")));
    assert!(
        drawn(&mut h, &format!("phone-home-host-behind-{remote}")),
        "the behind host's header carries the badge"
    );
    assert!(drawn(&mut h, &format!("phone-home-host-{den_wire}")));
    assert!(
        !drawn(&mut h, &format!("phone-home-host-behind-{den_wire}")),
        "a host on the newest release carries none"
    );
}

#[gpui::test]
fn no_badge_until_the_feed_answers(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    h.updater().hold_newest();
    feed_lists(&mut h, NEWEST);
    open_on(&mut h, &saved_remote(), Some(OLD_RELEASE), &[], "a");
    open_hosts(&mut h);
    let card = format!("phone-host-row-{REMOTE}");
    assert!(drawn(&mut h, &card));
    assert!(
        !drawn(&mut h, &behind_badge(REMOTE)),
        "no badge while the read is out"
    );
    let unbadged = h.bounds(&card).size.height;

    h.updater().release_newest();
    h.cx.run_until_parked_with_frame();

    assert!(drawn(&mut h, &behind_badge(REMOTE)), "the answer shows it");
    assert_eq!(
        h.bounds(&card).size.height,
        unbadged,
        "the badge sits in the head line: the card keeps its height"
    );
}

/// A phone holding [`REMOTE`] open on [`OLD_RELEASE`], its daemon listing
/// `remote_update`, behind the feed's [`NEWEST`] and running a working and
/// an idle session, on Settings' Hosts page.
fn updatable_phone<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    updatable_phone_with(cx, dir, Arc::new(FakePushPlatform::default()))
}

/// [`updatable_phone`] with its push through `platform`.
fn updatable_phone_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    platform: Arc<FakePushPlatform>,
) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::phone_with(cx, dir, platform);
    h.tokens().set(REMOTE, "t1").expect("seed a token");
    feed_lists(&mut h, NEWEST);
    let mut host = h.host(&saved_remote());
    host.connect_with_version_and_features(OLD_RELEASE, &[FEATURE_REMOTE_UPDATE]);
    host.send(DaemonMessage::Sessions {
        sessions: vec![
            session("b1").status("working").build(),
            session("b2").build(),
        ],
    });
    open_hosts(&mut h);
    h
}

/// The selector of the Update host button on `REMOTE`'s Hosts row.
fn update_button() -> String {
    format!("phone-host-update-{REMOTE}")
}

/// The `RemoteUpdate` requests among `sent`, by id.
fn remote_updates(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::RemoteUpdate { request_id } => Some(request_id.clone()),
            _ => None,
        })
        .collect()
}

/// The `RemoteUpdate` requests the phone sent `REMOTE` since the last call.
fn asked(h: &mut Harness<'_>) -> Vec<String> {
    remote_updates(&h.host(&saved_remote()).sent())
}

/// The open Update host page, as text.
fn update_page(h: &mut Harness<'_>) -> Option<HostUpdateDialogView> {
    h.root(|root, _| root.host_update_dialog())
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

/// `target`'s connection dropped after it was open.
fn drop_connection(h: &mut Harness<'_>, target: &Target) {
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    let _ = conn.on_closed("dropped".to_owned());
    h.host(target).event(NetEvent::State(conn));
    h.cx.run_until_parked_with_frame();
}

/// A back gesture in `phase` from the Update host page's leading edge.
fn page_back_gesture(h: &mut Harness<'_>, phase: BackGesturePhase) {
    let page = h.bounds("phone-host-update");
    let at = point(page.origin.x + px(4.0), page.origin.y + px(200.0));
    h.back_gesture(phase, at);
}

#[gpui::test]
fn update_host_opens_a_page_listing_the_hosts_sessions_then_sends_remote_update(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    assert!(
        drawn(&mut h, &update_button()),
        "a host behind the newest release that takes remote updates offers Update host"
    );

    h.click_on(&update_button());

    assert!(drawn(&mut h, "phone-host-update"), "the page opens");
    assert!(!drawn(&mut h, "phone-settings"), "over Settings");
    assert!(drawn(&mut h, "phone-host-update-back"));
    assert!(drawn(&mut h, "phone-host-update-session-0"));
    assert!(drawn(&mut h, "phone-host-update-session-1"));
    let page = update_page(&mut h).expect("the page is open");
    assert_eq!(
        page.title,
        format!("Update {REMOTE} to the newest release?")
    );
    assert_eq!(
        page.body,
        format!(
            "{REMOTE} will download and check the newest official release itself, then restart \
             its daemon. Its sessions keep running."
        )
    );
    assert_eq!(
        page.sessions
            .iter()
            .map(|line| (line.title.as_str(), line.status, line.working))
            .collect::<Vec<_>>(),
        [("b1", "working", true), ("b2", "idle", false)]
    );
    assert_eq!(page.warnings, Vec::<String>::new());
    assert_eq!(page.confirm, format!("Update {REMOTE}"));
    assert!(
        h.bounds("phone-host-update-confirm").size.height >= px(44.0),
        "a touch target"
    );
    assert!(asked(&mut h).is_empty(), "nothing is sent before Update");

    h.click_on("phone-host-update-confirm");

    assert!(update_page(&mut h).is_none(), "the page closes");
    assert!(!drawn(&mut h, "phone-host-update"));
    assert_eq!(
        asked(&mut h).len(),
        1,
        "exactly one request goes to the host"
    );
    assert!(
        toasts(&mut h).contains(&(format!("Asking {REMOTE} to update…"), None)),
        "{:?}",
        toasts(&mut h)
    );
    assert!(
        drawn(&mut h, &format!("phone-host-row-{REMOTE}")),
        "Settings' Hosts page shows again"
    );
    assert!(
        !drawn(&mut h, &update_button()),
        "a host with an update pending is not offered another"
    );
}

#[gpui::test]
fn the_update_page_warns_what_the_release_breaks(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    h.updater().offer_breaks(
        NEWEST,
        Breaks {
            sessions: true,
            protocol: true,
        },
    );

    h.click_on(&update_button());

    let page = update_page(&mut h).expect("the page is open");
    assert_eq!(
        page.warnings,
        [
            format!("v{NEWEST} ends every session on {REMOTE}."),
            format!(
                "v{NEWEST} can't talk to this app's version, so this app needs its own update \
                 after {REMOTE}'s."
            ),
        ]
    );
    h.click_on("phone-host-update-confirm");
    let id = asked(&mut h)
        .into_iter()
        .next()
        .expect("one RemoteUpdate went to the host");
    h.host(&saved_remote())
        .send(DaemonMessage::RemoteUpdateStarted {
            request_id: id,
            version: NEWEST.to_owned(),
        });
    drop_connection(&mut h, &saved_remote());
    h.host(&saved_remote())
        .connect_with_version_and_features(NEWEST, &[FEATURE_REMOTE_UPDATE]);

    let shown = toasts(&mut h);
    assert!(
        shown.contains(&(format!("{REMOTE} updated to {NEWEST}"), None)),
        "{shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|(title, _)| title.starts_with("Updating this app in")),
        "the phone never schedules its own update: {shown:?}"
    );
    assert_eq!(h.updater().checks(), 0, "nor checks for one");
}

#[gpui::test]
fn the_update_button_waits_for_the_release_check(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    h.updater().hold_breaks();

    h.click_on(&update_button());

    let page = update_page(&mut h).expect("the page is open");
    assert_eq!(page.warnings, ["Checking what this update changes…"]);
    assert!(!page.confirm_enabled);
    h.click_on("phone-host-update-confirm");
    assert!(
        update_page(&mut h).is_some(),
        "a disabled Update does nothing"
    );
    assert_eq!(asked(&mut h), Vec::<String>::new());

    h.updater().release_breaks();
    h.cx.run_until_parked_with_frame();

    let page = update_page(&mut h).expect("the page is open");
    assert!(page.confirm_enabled);
    h.click_on("phone-host-update-confirm");
    assert_eq!(asked(&mut h).len(), 1);
}

#[gpui::test]
fn a_failed_release_check_says_so_and_lets_the_update_go_ahead(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    h.updater().fail_breaks("the feed is down");

    h.click_on(&update_button());

    let page = update_page(&mut h).expect("the page is open");
    assert_eq!(page.warnings, ["Couldn't check what this update changes."]);
    assert!(page.confirm_enabled);
    h.click_on("phone-host-update-confirm");
    assert_eq!(asked(&mut h).len(), 1);
}

#[gpui::test]
fn cancel_and_back_send_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let row = format!("phone-host-row-{REMOTE}");

    h.click_on(&update_button());
    h.click_on("phone-host-update-cancel");
    assert!(update_page(&mut h).is_none(), "Cancel closes the page");
    assert!(drawn(&mut h, &row), "back on Settings' Hosts page");

    h.click_on(&update_button());
    h.click_on("phone-host-update-back");
    assert!(update_page(&mut h).is_none(), "Back closes the page");
    assert!(drawn(&mut h, &row));

    h.click_on(&update_button());
    page_back_gesture(&mut h, BackGesturePhase::Started);
    assert!(
        update_page(&mut h).is_some(),
        "a gesture under way leaves it"
    );
    page_back_gesture(&mut h, BackGesturePhase::Committed);
    assert!(update_page(&mut h).is_none(), "the back gesture closes it");
    assert!(drawn(&mut h, &row), "Settings stays open under it");

    assert_eq!(asked(&mut h), Vec::<String>::new());
    assert!(
        !toasts(&mut h)
            .iter()
            .any(|(title, _)| title.starts_with("Asking")),
        "no request, no notice"
    );
}

#[gpui::test]
fn the_page_closes_when_the_host_drops(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    h.click_on(&update_button());
    assert!(drawn(&mut h, "phone-host-update"));

    drop_connection(&mut h, &saved_remote());

    assert!(update_page(&mut h).is_none());
    assert!(!drawn(&mut h, "phone-host-update"));
}

#[gpui::test]
fn the_row_offers_no_update_for_a_host_without_remote_update_or_not_behind(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = two_host_phone(cx, &dir);
    feed_lists(&mut h, NEWEST);
    open_on(&mut h, &saved_remote(), Some(OLD_RELEASE), &[], "a");
    open_on(&mut h, &den(), Some(NEWEST), &[FEATURE_REMOTE_UPDATE], "b");

    open_hosts(&mut h);

    assert!(drawn(&mut h, &format!("phone-host-row-{REMOTE}")));
    assert!(
        !drawn(&mut h, &update_button()),
        "a behind host that cannot update on request"
    );
    assert!(
        !drawn(&mut h, &format!("phone-host-update-{DEN}")),
        "a host on the newest release"
    );
}

/// What a host says when it will not update.
const REFUSAL: &str = "This host is already on the newest release.";

/// Every in-window update notice's title and detail, oldest first.
fn notices(h: &mut Harness<'_>) -> Vec<(String, Option<String>)> {
    h.root(|root, _| {
        root.phone_update_notices()
            .into_iter()
            .map(|notice| (notice.title, notice.detail))
            .collect()
    })
}

/// The id of the one in-window update notice.
fn notice_id(h: &mut Harness<'_>) -> u64 {
    let ids: Vec<u64> = h.root(|root, _| {
        root.phone_update_notices()
            .iter()
            .map(|notice| notice.id)
            .collect()
    });
    assert_eq!(ids.len(), 1, "one notice shows");
    ids[0]
}

/// Asks `REMOTE` to update from its row's page: the request's id.
fn ask_update(h: &mut Harness<'_>) -> String {
    h.click_on(&update_button());
    h.click_on("phone-host-update-confirm");
    asked(h)
        .into_iter()
        .next()
        .expect("one RemoteUpdate went to the host")
}

/// `REMOTE` starts request `id`'s update to `version`, then drops.
fn started_and_dropped(h: &mut Harness<'_>, id: String, version: &str) {
    h.host(&saved_remote())
        .send(DaemonMessage::RemoteUpdateStarted {
            request_id: id,
            version: version.to_owned(),
        });
    drop_connection(h, &saved_remote());
}

#[gpui::test]
fn the_asking_notice_shows_in_the_window_and_updates_in_place(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);

    let id = ask_update(&mut h);

    assert_eq!(
        notices(&mut h),
        [(format!("Asking {REMOTE} to update…"), None)]
    );
    let notice = notice_id(&mut h);
    assert!(drawn(&mut h, &format!("phone-update-notice-{notice}")));
    h.click_on("phone-settings-back");
    h.click_on("phone-settings-back");
    assert!(
        drawn(&mut h, &format!("phone-update-notice-{notice}")),
        "the notice shows on every page"
    );

    h.host(&saved_remote())
        .send(DaemonMessage::RemoteUpdateStarted {
            request_id: id,
            version: NEWEST.to_owned(),
        });

    assert_eq!(
        notice_id(&mut h),
        notice,
        "the same notice, updated in place"
    );
    assert!(drawn(&mut h, &format!("phone-update-notice-{notice}")));
}

#[gpui::test]
fn a_started_update_shows_its_version(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let id = ask_update(&mut h);

    h.host(&saved_remote())
        .send(DaemonMessage::RemoteUpdateStarted {
            request_id: id,
            version: NEWEST.to_owned(),
        });

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} is updating to {NEWEST}…"), None)]
    );
}

#[gpui::test]
fn a_host_back_on_the_new_version_shows_updated(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let id = ask_update(&mut h);
    started_and_dropped(&mut h, id, NEWEST);

    h.host(&saved_remote())
        .connect_with_version_and_features(NEWEST, &[FEATURE_REMOTE_UPDATE]);

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} updated to {NEWEST}"), None)]
    );
    let notice = notice_id(&mut h);
    assert!(drawn(&mut h, &format!("phone-update-notice-{notice}")));
}

#[gpui::test]
fn a_host_back_on_the_old_version_shows_its_result_message(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let id = ask_update(&mut h);
    started_and_dropped(&mut h, id, NEWEST);

    h.host(&saved_remote())
        .connect_with_version_and_features(OLD_RELEASE, &[FEATURE_REMOTE_UPDATE]);
    assert_eq!(
        notices(&mut h),
        [(
            format!("{REMOTE} didn't update; it is still on {OLD_RELEASE}"),
            None
        )]
    );
    h.host(&saved_remote())
        .send(DaemonMessage::HostUpdateResult {
            from: Some(OLD_RELEASE.to_owned()),
            to: NEWEST.to_owned(),
            ok: false,
            message: "The download failed.".to_owned(),
        });

    assert_eq!(
        notices(&mut h),
        [(
            format!("{REMOTE} didn't update; it is still on {OLD_RELEASE}"),
            Some("The download failed.".to_owned())
        )]
    );
}

#[gpui::test]
fn an_asking_notice_goes_once_the_host_is_back(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let _id = ask_update(&mut h);
    drop_connection(&mut h, &saved_remote());

    h.host(&saved_remote())
        .connect_with_version_and_features(OLD_RELEASE, &[FEATURE_REMOTE_UPDATE]);

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} is back, still on {OLD_RELEASE}"), None)],
        "the Asking notice becomes the back-still-on one"
    );
    assert!(
        drawn(&mut h, &update_button()),
        "a host back unanswered is offered Update host again"
    );
}

#[gpui::test]
fn a_busy_retry_waits_for_the_first_update(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let first = ask_update(&mut h);
    drop_connection(&mut h, &saved_remote());
    h.host(&saved_remote())
        .connect_with_version_and_features(OLD_RELEASE, &[FEATURE_REMOTE_UPDATE]);
    assert!(drawn(&mut h, &update_button()), "the host is offered again");

    let second = ask_update(&mut h);
    assert_ne!(second, first);
    h.host(&saved_remote()).send(DaemonMessage::Error {
        message: "This host is already updating.".to_owned(),
        request_id: Some(second),
        code: Some(protocol::error_codes::BUSY.to_owned()),
    });

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} is already updating"), None)]
    );
    assert!(drawn(&mut h, &update_button()), "the host is still offered");
    h.advance(TOAST_LIFETIME + Duration::from_secs(1));
    assert!(notices(&mut h).is_empty(), "the busy notice goes by itself");

    drop_connection(&mut h, &saved_remote());
    h.host(&saved_remote())
        .connect_with_version_and_features(NEWEST, &[FEATURE_REMOTE_UPDATE]);

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} updated to {NEWEST}"), None)]
    );
}

#[gpui::test]
fn a_failed_update_notice_stays_until_closed(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let id = ask_update(&mut h);
    h.host(&saved_remote()).send(DaemonMessage::Error {
        message: REFUSAL.to_owned(),
        request_id: Some(id),
        code: Some("update_refused".to_owned()),
    });
    let notice = notice_id(&mut h);
    h.advance(TOAST_LIFETIME + Duration::from_secs(1));

    assert!(
        drawn(&mut h, &format!("phone-update-notice-{notice}")),
        "a failed update's notice waits to be closed"
    );
    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} didn't update"), Some(REFUSAL.to_owned()))]
    );

    h.click_on(&format!("phone-update-notice-close-{notice}"));
    assert!(notices(&mut h).is_empty(), "its × closes it");
    assert!(!drawn(&mut h, &format!("phone-update-notice-{notice}")));
}

#[gpui::test]
fn a_refused_remote_update_shows_the_hosts_message_once(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let id = ask_update(&mut h);

    h.host(&saved_remote()).send(DaemonMessage::Error {
        message: REFUSAL.to_owned(),
        request_id: Some(id),
        code: Some("update_refused".to_owned()),
    });

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} didn't update"), Some(REFUSAL.to_owned()))]
    );
    let notice = notice_id(&mut h);
    h.click_on(&format!("phone-update-notice-close-{notice}"));
    assert!(notices(&mut h).is_empty(), "its × closes it");
    assert!(!drawn(&mut h, &format!("phone-update-notice-{notice}")));
}

#[gpui::test]
fn a_host_that_never_comes_back_says_so_after_the_bound(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    let id = ask_update(&mut h);
    started_and_dropped(&mut h, id, NEWEST);
    let gone = format!("{REMOTE} hasn't come back; it may still be updating.");

    h.advance(Duration::from_secs(110));
    assert!(!notices(&mut h).iter().any(|(title, _)| *title == gone));

    h.advance(Duration::from_secs(11));
    assert_eq!(notices(&mut h), [(gone, None)]);
}

#[gpui::test]
fn other_toasts_do_not_draw_on_the_phone(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    open_on(&mut h, &saved_remote(), Some(OLD_RELEASE), &[], "a");

    let id = h.root_update(|root, _, cx| {
        root.push_toast_spec(
            ToastSpec {
                kind: ToastKind::Error,
                title: "Couldn't share the file.".to_owned(),
                detail: None,
                key: Some("share-failed".to_owned()),
                sticky: true,
                actions: Vec::new(),
            },
            cx,
        )
    });

    assert_eq!(notices(&mut h), Vec::new());
    assert!(!drawn(&mut h, &format!("phone-update-notice-{id}")));
}

/// Both flags a tailnet host lists when a paired device may ask it to
/// update its clients.
const CLIENTS_FROM_HERE: [&str; 2] = [FEATURE_CLIENT_UPDATE, FEATURE_CLIENT_UPDATE_REMOTE];

/// The selector of the Update connected clients button on `name`'s row.
fn clients_button(name: &str) -> String {
    format!("phone-host-update-clients-{name}")
}

/// The `UpdateConnectedClients` requests among `sent`, by id.
fn client_updates(sent: &[ClientMessage]) -> Vec<String> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::UpdateConnectedClients { request_id } => {
                Some(request_id.clone().unwrap_or_default())
            }
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn update_connected_clients_is_offered_on_a_tailnet_host_listing_the_flag(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    open_on(
        &mut h,
        &saved_remote(),
        Some(NEWEST),
        &CLIENTS_FROM_HERE,
        "a",
    );

    open_hosts(&mut h);

    assert!(drawn(&mut h, &clients_button(REMOTE)));
    assert!(h.bounds(&clients_button(REMOTE)).size.height >= px(44.0));
}

#[gpui::test]
fn update_connected_clients_is_not_offered_on_a_tailnet_host_without_the_flag(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    open_on(
        &mut h,
        &saved_remote(),
        Some(NEWEST),
        &[FEATURE_CLIENT_UPDATE],
        "a",
    );

    open_hosts(&mut h);

    assert!(drawn(&mut h, &format!("phone-host-row-{REMOTE}")));
    assert!(
        !drawn(&mut h, &clients_button(REMOTE)),
        "a tailnet host that takes the ask only from its own PC"
    );
}

#[gpui::test]
fn update_connected_clients_is_offered_on_an_ssh_host_listing_client_update(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    seed_ui(
        &dir,
        &json!({ "saved_hosts": [{ "kind": "ssh", "name": "me@devbox" }] }),
    );
    let mut h = Harness::phone(cx, &dir);
    let ssh_box = Target::parse_ssh("me@devbox", None).expect("an SSH host string");
    open_on(
        &mut h,
        &ssh_box,
        Some(NEWEST),
        &[FEATURE_CLIENT_UPDATE],
        "a",
    );

    open_hosts(&mut h);

    assert!(drawn(&mut h, &clients_button("me@devbox")));
}

#[gpui::test]
fn pressing_it_sends_update_connected_clients_to_that_host_only(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_host_phone(cx, &dir);
    open_on(
        &mut h,
        &saved_remote(),
        Some(NEWEST),
        &CLIENTS_FROM_HERE,
        "a",
    );
    open_on(&mut h, &den(), Some(NEWEST), &CLIENTS_FROM_HERE, "b");
    open_hosts(&mut h);
    h.host(&saved_remote()).sent();
    h.host(&den()).sent();

    h.click_on(&clients_button(REMOTE));

    let ids = client_updates(&h.host(&saved_remote()).sent());
    assert_eq!(ids.len(), 1, "one request, to the row's host");
    assert!(!ids[0].is_empty(), "a fresh request id");
    assert!(
        client_updates(&h.host(&den()).sent()).is_empty(),
        "the other host is asked nothing"
    );
}

#[gpui::test]
fn the_counts_notice_names_phones_that_update_on_their_own(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = saved_phone(cx, &dir);
    open_on(
        &mut h,
        &saved_remote(),
        Some(NEWEST),
        &CLIENTS_FROM_HERE,
        "a",
    );
    open_hosts(&mut h);
    h.click_on(&clients_button(REMOTE));
    let id = client_updates(&h.host(&saved_remote()).sent())
        .into_iter()
        .next()
        .expect("one UpdateConnectedClients went to the host");

    h.host(&saved_remote())
        .send(DaemonMessage::ConnectedClientsNotified {
            request_id: Some(id),
            native: 1,
            phones: 1,
            too_old: 0,
        });

    assert_eq!(
        notices(&mut h),
        [(
            "Told 1 client to update; 1 phone updates on its own".to_owned(),
            None
        )]
    );
    let notice = notice_id(&mut h);
    assert!(drawn(&mut h, &format!("phone-update-notice-{notice}")));
}

/// The session the phone shows, as its host's wire key and its id.
fn shown_session(h: &mut Harness<'_>) -> Option<(String, String)> {
    h.cx.update(|window, cx| {
        window.root::<PhoneRoot>().flatten().and_then(|phone| {
            phone
                .read(cx)
                .shown_session()
                .and_then(|(host, id)| Some((host.wire()?.to_owned(), id.to_owned())))
        })
    })
}

#[gpui::test]
fn a_protocol_breaking_update_counts_a_refusal_for_no_common_protocol_as_updated(
    cx: &mut TestAppContext,
) {
    let dir = TestDir::new();
    let mut h = updatable_phone(cx, &dir);
    h.updater().offer_breaks(
        NEWEST,
        Breaks {
            sessions: false,
            protocol: true,
        },
    );
    let id = ask_update(&mut h);
    started_and_dropped(&mut h, id, NEWEST);

    h.host(&saved_remote()).send(DaemonMessage::AuthFailed {
        reason: format!(
            "{}: client advertises scalar=30 + range=[30], daemon supports [31]",
            protocol::NO_COMMON_PROTOCOL_REASON
        ),
    });

    assert_eq!(
        notices(&mut h),
        [(format!("{REMOTE} updated to {NEWEST}"), None)]
    );
    h.advance(Duration::from_secs(121));
    assert!(
        !notices(&mut h)
            .iter()
            .any(|(title, _)| title.contains("hasn't come back")),
        "{:?}",
        notices(&mut h)
    );
    assert_eq!(
        h.updater().checks(),
        0,
        "the phone schedules no update of its own"
    );
}

#[gpui::test]
fn a_tap_on_a_notices_close_over_a_row_button_closes_it_and_sends_nothing(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_host_phone(cx, &dir);
    open_on(&mut h, &saved_remote(), Some(NEWEST), &[], "a");
    drop_connection(&mut h, &saved_remote());
    open_on(&mut h, &den(), Some(NEWEST), &CLIENTS_FROM_HERE, "b");
    open_hosts(&mut h);
    h.host(&den())
        .send(DaemonMessage::ConnectedClientsNotified {
            request_id: None,
            native: 1,
            phones: 0,
            too_old: 0,
        });
    let notice = notice_id(&mut h);
    let close = format!("phone-update-notice-close-{notice}");
    let retry = h.bounds(&format!("phone-host-retry-{REMOTE}"));
    let at = h.bounds(&close).center();
    assert!(
        retry.contains(&at),
        "the notice's × lies over the offline host's Retry: {at:?} in {retry:?}"
    );
    h.host(&saved_remote()).commands();

    h.click_on(&close);

    assert_eq!(notices(&mut h), Vec::new(), "the × closes the notice");
    assert!(
        !h.host(&saved_remote())
            .commands()
            .iter()
            .any(|command| matches!(command, NetCommand::Restart)),
        "the Retry under it is not pressed"
    );
}

#[gpui::test]
fn a_notification_tap_closes_the_update_page_and_opens_the_session(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let platform = Arc::new(FakePushPlatform::default());
    let mut h = updatable_phone_with(cx, &dir, platform.clone());
    h.click_on(&update_button());
    assert!(drawn(&mut h, "phone-host-update"));

    platform.tap(REMOTE, "b1");
    h.cx.run_until_parked_with_frame();

    assert!(update_page(&mut h).is_none(), "the update page closes");
    assert!(!drawn(&mut h, "phone-host-update"));
    assert_eq!(
        shown_session(&mut h),
        Some((wire(&saved_remote()), "b1".to_owned()))
    );
}

#[gpui::test]
fn two_hosts_answers_show_two_notices(cx: &mut TestAppContext) {
    let dir = TestDir::new();
    let mut h = two_host_phone(cx, &dir);
    open_on(
        &mut h,
        &saved_remote(),
        Some(NEWEST),
        &CLIENTS_FROM_HERE,
        "a",
    );
    open_on(&mut h, &den(), Some(NEWEST), &CLIENTS_FROM_HERE, "b");

    for (target, native) in [(saved_remote(), 1), (den(), 2)] {
        h.host(&target)
            .send(DaemonMessage::ConnectedClientsNotified {
                request_id: None,
                native,
                phones: 0,
                too_old: 0,
            });
    }

    assert_eq!(
        notices(&mut h),
        [
            ("Told 1 client to update".to_owned(), None),
            ("Told 2 clients to update".to_owned(), None),
        ]
    );
}
