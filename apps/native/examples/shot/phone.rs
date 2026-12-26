//! The phone app's shots: Home, session pages, sheets and the layout checks they make.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result, bail};
use chrono::Utc;
use futures::channel::mpsc::unbounded;
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use rustling_tulip_native::offscreen::show_cloaked;
use rustling_tulip_native::phone::push::UnsupportedPlatform;
use rustling_tulip_native::phone::quick_replies::ReplySet;
use rustling_tulip_native::phone::{PhoneLayout, PhoneRoot};
use rustling_tulip_native::target::{HostKey, Target};
use rustling_tulip_native::{Connection, NetEvent, PhoneFetched, RootView};

use crate::capture::{capture, press};
use crate::consts::{
    DRIVE_WAIT, LAB_SESSIONS, LOAD_WAIT, PHONE_INSET_BOTTOM, PHONE_LINEAR_ISSUE,
    PHONE_LINEAR_TITLE, PHONE_SHEET_SESSION, PHONE_TERMINAL_SESSION, PHONE_WAITING_SESSION,
    SHOT_LAB_HOST, SHOT_PHONE_COPIES, SHOT_TAILNET_HOST,
};
use crate::daemon::check_daemon;
use crate::phone_data::{SHOT_BROWSE_PATH, SHOT_BROWSE_ROWS, shot_phone_local_path};
use crate::remote::RemoteFixture;
use crate::shot::Shot;
use crate::start::{HostPair, deps, start_box_daemon, start_remote_daemon};
use crate::texts::{
    SHOT_PHONE_MD, SHOT_PHONE_MD_NAME, SHOT_PHONE_MD_PATH, SHOT_PHONE_RS, SHOT_PHONE_RS_NAME,
    SHOT_PHONE_RS_PATH,
};
use crate::view::View;
use crate::win32;

/// How many session rows the `phone-home` shot's Home lists.
const PHONE_HOME_ROWS: usize = 5;

/// How many rows the `phone-session` shot's chat draws: each of its seven
/// top-level entries, its three reads being too few to fold, and its script
/// one row (the calls it ran are not rows).
const PHONE_SESSION_ROWS: usize = 7;

/// The prompt the `phone-session-sheet` shot's sheet raises: the `chat`
/// view's question.
const PHONE_SHEET_PROMPT: &str = "ask-1";

/// Opens the phone's root over a phone-shape root view in a cloaked,
/// phone-sized window, its content inside a phone's insets, with "box"
/// answering as its one saved host; once Home lists the fixture's rows,
/// captures it and quits. `slot` receives the outcome.
pub(super) fn start_phone_home_shot(
    shot: Shot,
    slot: Rc<RefCell<Option<Result<()>>>>,
    cx: &mut App,
) -> Result<()> {
    let now = Utc::now();
    let failure = Arc::new(Mutex::new(None));
    // The phone opens no This PC connection: "box" takes the first pair.
    let remote = if shot.view == View::PhonePairing {
        not_approved_pair()
    } else {
        start_box_daemon(shot.view, now, &failure)?
    };
    let lab = if shot.view.pages_hosts() {
        let fixture = RemoteFixture::phone_lab(now)?;
        Some(start_remote_daemon(
            shot.view,
            now,
            fixture,
            SHOT_LAB_HOST,
            &failure,
        )?)
    } else {
        None
    };
    let deps = deps(shot.view, remote, lab, &shot.ui_dir);
    // The phone's root sweeps its copies folder as it opens: point it at the
    // shot's own folder first, never the real one.
    let copies = shot.ui_dir.join(SHOT_PHONE_COPIES);
    let insets = shot.view.phone_insets();
    let window_size = shot.view.window_size();
    let (width, height) = window_size;
    let bounds = Bounds::centered(None, size(px(width.into()), px(height.into())), cx);
    let handle = cx
        .open_window_sync(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                show: false,
                ..Default::default()
            },
            move |window, cx| {
                show_cloaked(window, window_size);
                let root = cx.new(|cx| RootView::with_transport(deps, window, cx));
                root.update(cx, |root, _| root.set_remote_files_root(copies));
                cx.new(|cx| {
                    PhoneRoot::new(root, Arc::new(UnsupportedPlatform), window, cx)
                        .with_insets_override(Some(insets))
                })
            },
        )
        .context("opening the window")?;
    let address = handle.update(cx, |_, window, _| win32::window_address(window))??;
    cx.spawn(async move |cx| {
        let result = capture_phone_home(handle, &shot, address, cx, &failure).await;
        *slot.borrow_mut() = Some(result);
        cx.update(|cx| cx.quit());
    })
    .detach();
    Ok(())
}

/// Waits for the fixture to draw, checks Home lists its rows, then
/// captures the window.
async fn capture_phone_home(
    handle: WindowHandle<PhoneRoot>,
    shot: &Shot,
    address: usize,
    cx: &mut AsyncApp,
    failure: &Mutex<Option<anyhow::Error>>,
) -> Result<()> {
    cx.background_executor().timer(LOAD_WAIT).await;
    if shot.view == View::PhonePairing {
        open_phone_pairing(handle, cx).await?;
    } else {
        check_phone_home(shot.view, handle, cx)?;
    }
    check_phone_home_view(shot.view, handle, cx).await?;
    let layout = handle.update(cx, |phone, _, _| phone.layout())?;
    check_phone_layout(shot.view, layout)?;
    open_phone_screen(shot.view, handle, cx).await?;
    open_phone_file_page(shot, handle, cx).await?;
    check_phone_session_sheet(shot.view, handle, cx)?;
    check_phone_linear(shot.view, handle, cx)?;
    check_phone_title_chip(shot.view, handle, cx)?;
    check_phone_home_chip(shot.view, handle, cx)?;
    check_daemon(failure)?;
    capture(shot.out.clone(), address, failure).await
}

/// The `phone-pairing` shot's "box": a pair nothing answers but its state,
/// which says "box" does not know this device.
fn not_approved_pair() -> HostPair {
    let (tx, _) = unbounded();
    let (states, events) = unbounded();
    let mut conn = Connection::for_target(Target::tailnet(SHOT_TAILNET_HOST, Some(8787)));
    conn.on_connecting();
    conn.on_socket_open(8787);
    conn.on_not_approved("device not approved".to_owned(), false);
    if states.unbounded_send(NetEvent::State(conn)).is_err() {
        tracing::warn!("the phone-pairing shot's host state found no listener");
    }
    (tx, events)
}

/// Opens the `phone-pairing` view's dialog with "box", as its row's Pair
/// does, and checks it names the phone.
async fn open_phone_pairing(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let host = HostKey::of(&Target::tailnet(SHOT_TAILNET_HOST, Some(8787)));
    let line = handle.update(cx, |phone, window, cx| {
        phone.pair_with(&host, window, cx);
        phone.root().read(cx).device_pairing_line()
    })?;
    if !line
        .as_deref()
        .is_some_and(|line| line.contains("this phone"))
    {
        bail!("the phone-pairing view's dialog reads {line:?}, not naming this phone");
    }
    cx.background_executor().timer(DRIVE_WAIT).await;
    Ok(())
}

/// Checks the `view`'s Home lists the rows its fixture docks — the shot's
/// four sessions, plus "lab"'s when the view pages its hosts — and that its
/// tray shows the first of its two cards.
fn check_phone_home(view: View, handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let rows = handle.update(cx, |phone, _, cx| phone.home_row_count(cx))?;
    let want = if view.pages_hosts() {
        PHONE_HOME_ROWS + LAB_SESSIONS.len()
    } else {
        PHONE_HOME_ROWS
    };
    if rows != want {
        bail!("the {} view lists {rows} rows, not {want}", view.name());
    }
    let header = handle.update(cx, |phone, _, cx| phone.tray_header(cx))?;
    if header.as_deref() != Some("Needs you · 1 of 2") {
        bail!("the phone-home view's tray reads {header:?}, not the first of two cards");
    }
    Ok(())
}

/// Runs the preconditions the `view`'s Home adds to the tray's: the paged
/// hosts' pin, the sorted groups, the sheet, and the session it opens.
async fn check_phone_home_view(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    if view == View::PhoneHomeHosts {
        pin_lab_header(handle, cx).await?;
    }
    if view == View::PhoneHomeSorted {
        check_phone_home_sorted(handle, cx)?;
    }
    if view == View::PhoneSheet {
        open_phone_sheet(handle, cx).await?;
    }
    if view.opens_session() {
        open_phone_session(view, handle, cx).await?;
    }
    if view == View::PhoneIpadCollapsed
        && !handle.update(cx, |phone, _, cx| phone.list_collapsed(cx))?
    {
        bail!("the phone-ipad-collapsed view's list is not collapsed");
    }
    Ok(())
}

/// Checks the `phone-home-sorted` view's Home groups its rows as the shot's
/// fixture sorts them.
fn check_phone_home_sorted(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let groups = handle.update(cx, |phone, _, cx| phone.home_group_names(cx))?;
    if groups != PHONE_SORTED_GROUPS {
        bail!("the phone-home-sorted view's groups are {groups:?}, not {PHONE_SORTED_GROUPS:?}");
    }
    Ok(())
}

/// Opens the `phone-sheet` view's sheet on [`PHONE_SHEET_SESSION`], and
/// checks the sheet shows that session.
async fn open_phone_sheet(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let opened = handle.update(cx, |phone, _, cx| {
        phone.open_sheet_on(PHONE_SHEET_SESSION, cx)
    })?;
    if !opened {
        bail!("the phone-sheet view's Home does not list {PHONE_SHEET_SESSION}");
    }
    cx.background_executor().timer(DRIVE_WAIT).await;
    let open = handle.update(cx, |phone, _, _| phone.sheet_session().map(str::to_owned))?;
    if open.as_deref() != Some(PHONE_SHEET_SESSION) {
        bail!("the phone-sheet view's sheet is {open:?}, not {PHONE_SHEET_SESSION}'s");
    }
    Ok(())
}

/// The session whose page the `view` opens: the one waiting on two questions
/// for `phone-session-waiting`, else the working one.
fn page_session(view: View) -> &'static str {
    if view == View::PhoneSessionWaiting {
        PHONE_WAITING_SESSION
    } else {
        PHONE_SHEET_SESSION
    }
}

/// Opens the fixture's session the `view` shows over Home, checks
/// its Chat page draws the fixture's rows, and drives the composer the
/// view's own shot edits.
async fn open_phone_session(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let session = page_session(view);
    let opened = handle.update(cx, |phone, _, cx| phone.open_session_on(session, cx))?;
    if !opened {
        bail!("the phone-session view's Home does not list {session}");
    }
    cx.background_executor().timer(DRIVE_WAIT).await;
    let toggle = handle.update(cx, |phone, _, cx| phone.session_toggle(cx))?;
    if toggle != Some("Terminal") {
        bail!("the phone-session view's toggle reads {toggle:?}, not Terminal");
    }
    let rows = handle.update(cx, |phone, _, cx| {
        phone.root().read(cx).phone_chat_display_rows(session).len()
    })?;
    if rows != PHONE_SESSION_ROWS {
        bail!("the phone-session view's chat draws {rows} rows, not {PHONE_SESSION_ROWS}");
    }
    // The sheet's view opens no dock: the sheet covers the composer.
    if view == View::PhoneSession {
        handle.update(cx, |phone, _, cx| phone.tap_composer_keys(cx))?;
        cx.background_executor().timer(DRIVE_WAIT).await;
    }
    if view == View::PhoneComposerEdit {
        edit_phone_composer(handle, cx).await?;
    }
    Ok(())
}

/// Opens the page past Home a phone view shows a file on: the viewer's
/// page, the browser's folder.
async fn open_phone_file_page(
    shot: &Shot,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    if matches!(shot.view, View::PhoneViewer | View::PhoneViewerMd) {
        open_phone_viewer(shot, handle, cx).await?;
    }
    if shot.view == View::PhoneBrowser {
        open_phone_browser(handle, cx).await?;
    }
    Ok(())
}

/// Opens the `phone-linear` view's Terminal page as `phone-terminal` does,
/// then taps [`PHONE_LINEAR_ISSUE`] where the shell printed it, which
/// raises its card.
async fn raise_phone_linear_card(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    open_phone_terminal(handle, cx).await?;
    let at = handle.update(cx, |phone, _, cx| {
        let pane = phone.root().read(cx).phone_terminal_view()?;
        let pane = pane.read(cx);
        let (row, col) = pane
            .grid_text()
            .iter()
            .enumerate()
            .find_map(|(row, text)| text.find(PHONE_LINEAR_ISSUE).map(|col| (row, col + 1)))?;
        pane.cell_center(col, row)
    })?;
    let Some(at) = at else {
        bail!("the phone-linear view's terminal does not draw {PHONE_LINEAR_ISSUE}");
    };
    cx.update_window(handle.into(), |_, window, cx| {
        let down = gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        };
        window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
        window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
    })?;
    cx.background_executor().timer(LOAD_WAIT).await;
    Ok(())
}

/// Checks the `phone-linear-title` view's header leads with its title's
/// `RT-12` chip.
fn check_phone_title_chip(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    if view != View::PhoneLinearTitle {
        return Ok(());
    }
    let shown = handle.update(cx, |phone, _, cx| phone.session_issue_identifier(cx))?;
    if shown.as_deref() != Some("RT-12") {
        bail!("the phone-linear-title view's header draws {shown:?}, not RT-12's chip");
    }
    Ok(())
}

/// Checks the `phone-home-linear` view's Home row draws its title's `RT-12`
/// chip.
fn check_phone_home_chip(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    if view != View::PhoneHomeLinear {
        return Ok(());
    }
    let shown = handle.update(cx, |phone, _, cx| {
        phone.home_row_issue(PHONE_SHEET_SESSION, cx)
    })?;
    if shown.as_deref() != Some(PHONE_LINEAR_ISSUE) {
        bail!("the phone-home-linear view's row draws {shown:?}, not RT-12's chip");
    }
    Ok(())
}

/// Checks the `phone-linear` view's terminal holds its issue's filled
/// card, which its sheet draws.
fn check_phone_linear(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    if view != View::PhoneLinear {
        return Ok(());
    }
    let lines = handle.update(cx, |phone, _, cx| {
        let pane = phone.root().read(cx).phone_terminal_view()?;
        pane.read(cx).linear_card_lines()
    })?;
    let filled = lines
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line == PHONE_LINEAR_TITLE));
    if !filled {
        bail!("the phone-linear view's card is {lines:?}, not {PHONE_LINEAR_TITLE}'s");
    }
    Ok(())
}

/// Checks the `phone-session-sheet` view's sheet shows its prompt's card, and
/// the `phone-session-waiting` view's its waiting card.
fn check_phone_session_sheet(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    if view == View::PhoneSessionWaiting {
        let card = handle.update(cx, |phone, _, cx| {
            let root = phone.root().read(cx);
            root.chat_waiting_card(PHONE_WAITING_SESSION)
        })?;
        if card.is_none() {
            bail!("the phone-session-waiting view shows no waiting card");
        }
    }
    if view != View::PhoneSessionSheet {
        return Ok(());
    }
    let card = handle.update(cx, |phone, _, cx| {
        phone.root().read(cx).chat_card(PHONE_SHEET_SESSION)
    })?;
    if card.as_ref().map(|(id, _)| id.as_str()) != Some(PHONE_SHEET_PROMPT) {
        bail!("the phone-session-sheet view's card is {card:?}, not {PHONE_SHEET_PROMPT}");
    }
    Ok(())
}

/// Scrolls the `phone-home-hosts` shot's Home to its end, which takes
/// "lab"'s header past the list's top, and checks that header is the one
/// pinned there and that "lab"'s rows carry its chip.
async fn pin_lab_header(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    handle.update(cx, |phone, _, cx| {
        let scroll = phone.home_scroll();
        scroll.set_offset(gpui::point(px(0.0), -scroll.max_offset().y));
        cx.notify();
    })?;
    cx.background_executor().timer(DRIVE_WAIT).await;
    let pinned = handle.update(cx, |phone, _, cx| phone.pinned_host(cx))?;
    if pinned.as_deref() != Some(SHOT_LAB_HOST) {
        bail!("the phone-home-hosts view pins {pinned:?}, not {SHOT_LAB_HOST}");
    }
    let &(id, _) = LAB_SESSIONS.last().context("lab lists no session")?;
    let chip = handle.update(cx, |phone, _, cx| phone.home_row_chip(id, cx))?;
    if chip.is_none() {
        bail!("the phone-home-hosts view draws no host chip on {id}'s row");
    }
    Ok(())
}

/// What the `phone-composer-edit` shot types into the composer.
const COMPOSER_EDIT_TEXT: &str = "Retry the flaky upload test";

/// A point on the `phone-composer-edit` shot's composer field, in the
/// phone's window: its text's left plus `x`, and the middle of its one row.
/// The field's row sits over the composer's buttons row at the bottom of
/// the window's drawn area (`height`, which the desktop can make shorter
/// than the phone's), its middle [`COMPOSER_ROW_RISE`] above the bottom
/// inset, as the `phone-session` shot draws it. [`edit_phone_composer`]
/// checks the text it typed there, so a moved field fails the shot.
fn composer_point(x: f32, height: gpui::Pixels) -> gpui::Point<gpui::Pixels> {
    // The side padding, the field's border and its own padding.
    let text_left = 16.0 + 1.0 + 11.0;
    gpui::point(
        px(text_left + x),
        height - px(PHONE_INSET_BOTTOM + COMPOSER_ROW_RISE),
    )
}

/// How far above the bottom inset the composer field's row has its middle:
/// the composer's padding, its buttons row, the gap and half the field.
const COMPOSER_ROW_RISE: f32 = 80.0;

/// Taps the shown session's composer, types [`COMPOSER_EDIT_TEXT`] into it
/// and holds its first word down, as a finger does: the word is selected
/// and the edit bar opens. Fails when the text or the selection is not
/// what the shot drew.
async fn edit_phone_composer(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let height = handle.update(cx, |_, window, _| window.viewport_size().height)?;
    let tap = composer_point(4.0, height);
    cx.update_window(handle.into(), |_, window, cx| {
        let down = gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: tap,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: tap,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        };
        window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
        window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
    })?;
    cx.background_executor().timer(DRIVE_WAIT).await;
    cx.update_window(handle.into(), |_, window, cx| -> Result<()> {
        for c in COMPOSER_EDIT_TEXT.chars() {
            let key = if c == ' ' {
                "space".to_owned()
            } else {
                c.to_lowercase().to_string()
            };
            let key = if c.is_uppercase() {
                format!("shift-{key}")
            } else {
                key
            };
            press(&key, window, cx)?;
        }
        Ok(())
    })??;
    cx.background_executor().timer(DRIVE_WAIT).await;
    let text = handle.update(cx, |phone, _, cx| {
        phone
            .root()
            .read(cx)
            .chat_composer_text(PHONE_SHEET_SESSION, cx)
    })?;
    if text.as_deref() != Some(COMPOSER_EDIT_TEXT) {
        bail!("the phone-composer-edit view's composer holds {text:?}, not {COMPOSER_EDIT_TEXT:?}");
    }
    let held = composer_point(6.0, height);
    cx.update_window(handle.into(), |_, window, cx| {
        // The typing left the window's last input a keyboard's, under which
        // nothing counts as hovered: the finger lands first, as a touch does.
        let lands = gpui::MouseMoveEvent {
            position: held,
            pressed_button: None,
            modifiers: gpui::Modifiers::default(),
        };
        window.dispatch_event(gpui::PlatformInput::MouseMove(lands), cx);
        for phase in [gpui::TouchPhase::Started, gpui::TouchPhase::Ended] {
            let press = gpui::LongPressEvent {
                phase,
                start_position: held,
                position: held,
            };
            window.dispatch_event(gpui::PlatformInput::LongPress(press), cx);
        }
    })?;
    cx.background_executor().timer(DRIVE_WAIT).await;
    let selected = handle.update(cx, |phone, _, cx| {
        phone
            .root()
            .read(cx)
            .chat_composer_selection(PHONE_SHEET_SESSION, cx)
    })?;
    if selected != Some(0..5) {
        bail!("the phone-composer-edit view's composer selects {selected:?}, not its first word");
    }
    Ok(())
}

/// Fails when a two-pane `view` lays out as one pane, or a landscape one
/// not as an iPhone on its side: its window's size or insets are wrong.
fn check_phone_layout(view: View, layout: PhoneLayout) -> Result<()> {
    if view.is_two_pane() && !layout.two_pane() {
        bail!(
            "the {} view lays out as {layout:?}, not two panes",
            view.name()
        );
    }
    if view.is_landscape() && layout != PhoneLayout::TerminalFull {
        bail!(
            "the {} view lays out as {layout:?}, not TerminalFull",
            view.name()
        );
    }
    Ok(())
}

/// Hands the phone the saved fetch the `phone-viewer` or `phone-viewer-md`
/// view's page shows, under the shot's copies folder, and checks the page
/// opened on it.
async fn open_phone_viewer(
    shot: &Shot,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let (name, host_path, text) = if shot.view == View::PhoneViewerMd {
        (SHOT_PHONE_MD_NAME, SHOT_PHONE_MD_PATH, SHOT_PHONE_MD)
    } else {
        (SHOT_PHONE_RS_NAME, SHOT_PHONE_RS_PATH, SHOT_PHONE_RS)
    };
    let copies = shot.ui_dir.join(SHOT_PHONE_COPIES);
    let saved = PhoneFetched {
        host: SHOT_TAILNET_HOST.to_owned(),
        host_path: host_path.to_owned(),
        local_path: shot_phone_local_path(host_path),
        size: u64::try_from(text.len()).context("the fixture's size")?,
        host_label: SHOT_TAILNET_HOST.to_owned(),
    };
    handle.update(cx, |phone, _, cx| {
        phone.root().update(cx, |root, cx| {
            root.set_remote_files_root(copies);
            root.phone_file_saved(saved, cx);
        });
    })?;
    cx.background_executor().timer(LOAD_WAIT).await;
    let header = handle.update(cx, |phone, _, _| phone.viewer_header())?;
    let Some((shown, _, _, _)) = header else {
        bail!("the {} view's page did not open", shot.view.name());
    };
    if shown != name {
        bail!(
            "the {} view's page shows {shown:?}, not {name}",
            shot.view.name()
        );
    }
    Ok(())
}

/// Opens the `phone-browser` view's browser on "box"'s checkout and checks
/// it lists both of the host's pages.
async fn open_phone_browser(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let host = HostKey::of(&Target::tailnet(SHOT_TAILNET_HOST, Some(8787)));
    handle.update(cx, |phone, _, cx| {
        phone.open_browser(host, SHOT_BROWSE_PATH.to_owned(), cx);
    })?;
    cx.background_executor().timer(LOAD_WAIT).await;
    let rows = handle.update(cx, |phone, _, _| phone.browser_rows())?;
    if rows != SHOT_BROWSE_ROWS {
        bail!("the phone-browser view lists {rows:?}, not {SHOT_BROWSE_ROWS:?}");
    }
    Ok(())
}

/// Opens the screen a phone view shows past Home: the `phone-terminal`
/// view's Terminal page, the `phone-settings` view's Settings; nothing for
/// the others.
async fn open_phone_screen(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    match view {
        View::PhoneTerminal => open_phone_terminal(handle, cx).await,
        View::PhoneLinear => raise_phone_linear_card(handle, cx).await,
        View::PhoneLandscapeTerminal => open_landscape_terminal(handle, cx).await,
        View::PhoneUpdateHost | View::PhoneUpdateHostBreaks => {
            let opened = handle.update(cx, |phone, window, cx| {
                phone.open_update_host(SHOT_TAILNET_HOST, window, cx)
            })?;
            if !opened {
                bail!("the {} view's host offers no Update host", view.name());
            }
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        View::PhoneSettings => {
            handle.update(cx, |phone, _, cx| phone.open_settings(cx))?;
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        View::PhoneSettingsAppearance => {
            handle.update(cx, |phone, _, cx| phone.open_settings_appearance(cx))?;
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        View::PhoneSettingsKeys => {
            handle.update(cx, |phone, _, cx| phone.open_settings_keys(cx))?;
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        View::PhoneSettingsKeyEdit => {
            // The default grid's Ctrl+C, the twelfth key.
            handle.update(cx, |phone, window, cx| {
                phone.open_settings_key_editor(Some(11), window, cx);
            })?;
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        View::PhoneSettingsReplies => {
            handle.update(cx, |phone, _, cx| phone.open_settings_replies(cx))?;
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        View::PhoneSpawn | View::PhoneSpawnTarget | View::PhoneSpawnAdvanced => {
            open_phone_spawn(view, handle, cx).await
        }
        View::PhoneSettingsReplyGroup => {
            // The agent set's `common` group, the second of its two.
            handle.update(cx, |phone, _, cx| {
                phone.open_settings_reply_group(ReplySet::Agent, 1, cx);
            })?;
            cx.background_executor().timer(DRIVE_WAIT).await;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Opens the spawn page a `phone-spawn` view shows, as Home's New does:
/// the form, its Target picker, or the form with Advanced open scrolled to
/// its end; checks the form opened.
async fn open_phone_spawn(
    view: View,
    handle: WindowHandle<PhoneRoot>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let opened = handle.update(cx, |phone, _, cx| match view {
        View::PhoneSpawnTarget => phone.open_spawn_target_for_shot(cx),
        View::PhoneSpawnAdvanced => phone.open_spawn_advanced_for_shot(cx),
        _ => phone.open_spawn(cx),
    })?;
    if !opened {
        bail!(
            "the {} view's form did not open: no host offers a repo",
            view.name()
        );
    }
    cx.background_executor().timer(LOAD_WAIT).await;
    if view == View::PhoneSpawnAdvanced {
        handle.update(cx, |phone, _, cx| phone.scroll_spawn_to_end_for_shot(cx))?;
        cx.background_executor().timer(DRIVE_WAIT).await;
    }
    Ok(())
}

/// Opens the `phone-terminal` view's shell session, checks it shows on its
/// Terminal page with no toggle, and that its terminal draws the shell's
/// screen.
async fn open_phone_terminal(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    let opened = handle.update(cx, |phone, _, cx| {
        phone.open_session_on(PHONE_TERMINAL_SESSION, cx)
    })?;
    if !opened {
        bail!("the phone-terminal view's Home does not list {PHONE_TERMINAL_SESSION}");
    }
    cx.background_executor().timer(LOAD_WAIT).await;
    let toggle = handle.update(cx, |phone, _, cx| phone.session_toggle(cx))?;
    if toggle.is_some() {
        bail!("the phone-terminal view's shell shows the toggle {toggle:?}");
    }
    let screen = handle.update(cx, |phone, _, cx| {
        phone
            .root()
            .read(cx)
            .phone_terminal_view()
            .map(|pane| pane.read(cx).grid_text())
    })?;
    let Some(screen) = screen else {
        bail!("the phone-terminal view's page holds no terminal");
    };
    if !screen.iter().any(|row| row.contains("git log")) {
        bail!("the phone-terminal view's terminal does not draw the shell: {screen:?}");
    }
    Ok(())
}

/// Taps the `phone-landscape-terminal` view's Terminal toggle, and checks
/// the session shows on its Terminal page with its terminal drawn.
async fn open_landscape_terminal(handle: WindowHandle<PhoneRoot>, cx: &mut AsyncApp) -> Result<()> {
    handle.update(cx, |phone, _, cx| phone.tap_session_toggle(cx))?;
    cx.background_executor().timer(LOAD_WAIT).await;
    let toggle = handle.update(cx, |phone, _, cx| phone.session_toggle(cx))?;
    if toggle != Some("Chat") {
        bail!("the phone-landscape-terminal view's toggle reads {toggle:?}, not Chat");
    }
    let screen = handle.update(cx, |phone, _, cx| {
        phone
            .root()
            .read(cx)
            .phone_terminal_view()
            .map(|pane| pane.read(cx).grid_text())
    })?;
    if !screen.is_some_and(|rows| rows.iter().any(|row| !row.trim().is_empty())) {
        bail!("the phone-landscape-terminal view's terminal draws nothing");
    }
    Ok(())
}

/// The tab groups the `phone-home-sorted` view's Home shows, in order.
const PHONE_SORTED_GROUPS: [&str; 3] = ["Relay", "harbour", "Release"];
