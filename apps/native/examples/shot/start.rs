//! Starts the shot: its fake daemons, hosts and the window it drives.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context as _, Result};
use chrono::{DateTime, Utc};
use daemon_client::device_tokens::{DeviceTokenStore as _, MemoryTokens};
use futures::FutureExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::App;
use rustling_tulip_native::fonts;
use rustling_tulip_native::target::Target;
use rustling_tulip_native::update::{Breaks, BreaksOffer};
use rustling_tulip_native::{
    Clock, Connection, FileFilter, FilePicker, FolderPicker, NATIVE_PROTOCOL_VERSIONS, NetCommand,
    NetEvent, RootDeps, SavePicker, SystemToastPlacer, Transport, bind_keys,
};

use crate::capture::{drive_and_capture, open_window};
use crate::consts::{SHOT_INSTALLER, SHOT_LAB_HOST, SHOT_TAILNET_HOST};
use crate::daemon::FakeDaemon;
use crate::fakes::{NoAutostart, NoNotifier, NoOpener};
use crate::fixture::Fixture;
use crate::phone::start_phone_home_shot;
use crate::remote::RemoteFixture;
use crate::settings::ShotUpdater;
use crate::shot::Shot;
use crate::toast::start_toast_shot;
use crate::view::View;
use crate::win32;

/// The device tokens the window holds: none, so the `connections` shots'
/// saved tailnet host reads as not paired, except one for "box" in the
/// `phone-home` shot, whose phone is paired with it, and one for "lab" too
/// in the `phone-home-hosts` shot.
fn shot_tokens(view: View) -> Arc<MemoryTokens> {
    let tokens = MemoryTokens::default();
    let hosts: &[&str] = match view {
        View::PhoneHomeHosts | View::PhoneSpawnTarget => &[SHOT_TAILNET_HOST, SHOT_LAB_HOST],
        view if view.is_phone() => &[SHOT_TAILNET_HOST],
        _ => &[],
    };
    for host in hosts {
        if let Err(err) = tokens.set(host, "shot-token") {
            tracing::warn!("the shot's device token was not stored: {err}");
        }
    }
    Arc::new(tokens)
}

/// Opens the window on the fake daemon, then drives it to the view and
/// captures it; `slot` receives the outcome and the app quits.
pub(super) fn start(shot: Shot, slot: Rc<RefCell<Option<Result<()>>>>, cx: &mut App) -> Result<()> {
    bind_keys(cx);
    fonts::register_bundled(cx);
    if shot.view == View::Toast {
        return start_toast_shot(shot, slot, cx);
    }
    if shot.view.is_phone() {
        return start_phone_home_shot(shot, slot, cx);
    }
    let (cmd_tx, cmd_rx) = unbounded();
    let (event_tx, event_rx) = unbounded();
    let now = Utc::now();
    let fixture = Fixture::build(shot.view, now)?;
    let failure = Arc::new(Mutex::new(None));
    let remote = if shot.view.on_hosts() {
        Some(start_box_daemon(shot.view, now, &failure)?)
    } else {
        None
    };
    let handle = open_window(
        deps(shot.view, (cmd_tx, event_rx), remote, &shot.ui_dir),
        shot.view.window_size(),
        cx,
    )?;
    let address = handle.update(cx, |_, window, _| win32::window_address(window))??;
    let daemon = FakeDaemon {
        events: event_tx,
        view: shot.view,
        now,
        failure: Arc::clone(&failure),
    };
    std::thread::Builder::new()
        .name("fake-daemon".to_owned())
        .spawn(move || daemon.run(&fixture, cmd_rx))
        .context("starting the fake daemon's thread")?;
    cx.spawn(async move |cx| {
        let result = drive_and_capture(handle, &shot, address, cx, &failure).await;
        *slot.borrow_mut() = Some(result);
        cx.update(|cx| cx.quit());
    })
    .detach();
    Ok(())
}

/// One connection's channels: the commands the window sends and the
/// events it reads.
pub(super) type HostPair = (UnboundedSender<NetCommand>, UnboundedReceiver<NetEvent>);

/// Starts the fake daemon the `multi-host` shot's "box" answers with in
/// `view`, on a thread of its own, and returns the channels the window's
/// connection to "box" uses.
pub(super) fn start_box_daemon(
    view: View,
    now: DateTime<Utc>,
    failure: &Arc<Mutex<Option<anyhow::Error>>>,
) -> Result<HostPair> {
    let fixture = RemoteFixture::build(view, now)?;
    start_remote_daemon(view, now, fixture, SHOT_TAILNET_HOST, failure)
}

/// Starts a fake daemon answering as the tailnet host `host` with
/// `fixture` in `view`, on a thread of its own, and returns the channels
/// the window's connection to it uses.
pub(super) fn start_remote_daemon(
    view: View,
    now: DateTime<Utc>,
    fixture: RemoteFixture,
    host: &str,
    failure: &Arc<Mutex<Option<anyhow::Error>>>,
) -> Result<HostPair> {
    let (cmd_tx, cmd_rx) = unbounded();
    let (event_tx, event_rx) = unbounded();
    let daemon = FakeDaemon {
        events: event_tx,
        view,
        now,
        failure: Arc::clone(failure),
    };
    let target = Target::tailnet(host, Some(8787));
    std::thread::Builder::new()
        .name(format!("fake-{host}-daemon"))
        .spawn(move || daemon.run_remote(&fixture, &target, cmd_rx))
        .with_context(|| format!("starting the {host} daemon's thread"))?;
    Ok((cmd_tx, event_rx))
}

/// The state a later connection's pair reports: the `multi-host` shot's
/// other hosts were reached and dropped, and the `connections` shots'
/// saved tailnet host does not know this PC.
fn later_host_state(view: View, target: &Target) -> Option<Connection> {
    let mut conn = Connection::for_target(target.clone());
    conn.on_connecting();
    conn.on_socket_open(8787);
    if view.on_hosts() {
        let version = NATIVE_PROTOCOL_VERSIONS.first().copied().unwrap_or(1);
        conn.on_welcome(version, Vec::new(), None);
        let _ = conn.on_closed("socket closed".to_owned());
        return Some(conn);
    }
    target.tailnet_host()?;
    conn.on_not_approved("device not approved".to_owned(), false);
    Some(conn)
}

/// The root view's dependencies: the fake daemon's channels (and, for the
/// `multi-host` shot, the "box" daemon's), a frozen clock, and an opener,
/// notifier and folder picker that do nothing.
pub(super) fn deps(
    view: View,
    local: HostPair,
    remote: Option<HostPair>,
    ui_dir: &Path,
) -> RootDeps {
    let started = Instant::now();
    let now: Clock = Arc::new(move || started);
    let pick_folder: FolderPicker =
        Rc::new(|_: &mut App, _: Option<PathBuf>| futures::future::ready(None).boxed_local());
    let pick_file: FilePicker = Rc::new(|_: &mut App, _: Option<PathBuf>, _: FileFilter| {
        futures::future::ready(None).boxed_local()
    });
    let pick_save: SavePicker = Rc::new(
        |_: &mut App, _: Option<PathBuf>, _: String, _: FileFilter| {
            futures::future::ready(Ok(None)).boxed_local()
        },
    );
    // The fake daemon's channels serve the first connection, and the "box"
    // daemon's the `multi-host` shot's "box"; in the `phone-home-hosts`
    // shot "box" takes the first pair and "lab" the other, whichever dials
    // first. Any other gets a pair nothing answers but its state.
    let first = RefCell::new(Some(local));
    let remote = RefCell::new(remote);
    let (first_host, remote_host) = if view.pages_hosts() {
        (Some(SHOT_TAILNET_HOST), SHOT_LAB_HOST)
    } else {
        (None, SHOT_TAILNET_HOST)
    };
    let open_host: Transport = Rc::new(move |target: &Target| {
        let named = |name: &str| {
            target
                .tailnet_host()
                .is_some_and(|host| host.name() == name)
        };
        if first_host.is_none_or(named)
            && let Some(pair) = first.borrow_mut().take()
        {
            return pair;
        }
        if named(remote_host)
            && let Some(pair) = remote.borrow_mut().take()
        {
            return pair;
        }
        let (tx, _) = unbounded();
        let (states, events) = unbounded();
        if let Some(conn) = later_host_state(view, target)
            && states.unbounded_send(NetEvent::State(conn)).is_err()
        {
            tracing::warn!("the shot's host state found no listener");
        }
        (tx, events)
    });
    RootDeps {
        start_mode: if view == View::SafeStart {
            rustling_tulip_native::start_guard::StartMode::Ask
        } else {
            rustling_tulip_native::start_guard::StartMode::Normal
        },
        open_host,
        ui_dir: Some(ui_dir.to_path_buf()),
        paths: Err("the shot has no config dir".to_owned()),
        wanted: None,
        now,
        quit: Box::new(|cx: &mut App| cx.quit()),
        is_minimized: std::rc::Rc::new(|_| false),
        open: Arc::new(NoOpener),
        notify: Arc::new(NoNotifier),
        toast_placer: Arc::new(SystemToastPlacer),
        sound: Arc::new(rustling_tulip_native::SilentSounder),
        badge: std::rc::Rc::new(rustling_tulip_native::NoTaskbarBadge),
        pick_folder,
        pick_file,
        pick_save,
        autostart: Arc::new(NoAutostart),
        tokens: shot_tokens(view),
        updater: Arc::new(ShotUpdater {
            installer: ui_dir.join(SHOT_INSTALLER),
            offers: matches!(view, View::Update | View::UpdateNotes),
            breaks: matches!(view, View::UpdateHostBreaks | View::PhoneUpdateHostBreaks).then(
                || BreaksOffer {
                    newest: semver::Version::new(0, 99, 0),
                    breaks: Breaks {
                        sessions: true,
                        protocol: true,
                    },
                },
            ),
        }),
        shape: if view.is_phone() {
            rustling_tulip_native::RootShape::Phone
        } else {
            rustling_tulip_native::RootShape::Desktop
        },
    }
}
