//! The Settings and updater shots and the fake daemon data they serve.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{App, Window};
use protocol::DaemonMessage;
use rustling_tulip_native::connection_picker::PeerSource;
use rustling_tulip_native::target::HostKey;
use rustling_tulip_native::update::{BreaksOffer, LastResult, Ready, Updater};
use rustling_tulip_native::{RootView, ToastKind, ToastSpec};

use crate::capture::press;
use crate::consts::{SHOT_NOTES, SHOT_TAILNET_HOST};
use crate::fakes::{ShotPeers, ShotSsh};
use crate::view::View;
use crate::win32;

/// How many Downs on the Settings tab list reach the Claude tab, the page of
/// the registry's first agent: every tab this PC offers sits above it.
const CLAUDE_TAB_DOWNS: usize = 8;

/// How many Downs on the Settings tab list reach the Dashboard tab.
const DASHBOARD_TAB_DOWNS: usize = 2;

/// How many Downs on the Settings tab list reach the Linear tab, right after
/// Dashboard.
const LINEAR_TAB_DOWNS: usize = 3;

/// How many Tabs from the tab list reach the Linear tab's Test: past the
/// switch, the key field and Clear, which a saved key offers.
const LINEAR_TEST_TABS: usize = 4;

/// The Ground the `themes-edit` shot types.
const SHOT_EDITED_GROUND: &str = "#5a6478";

/// The SSH host the `connections-ssh` shot types, and its short name.
const SHOT_SSH_TYPED: &str = "me@devbox";

/// Step `step` of the `themes` shot: Settings, then the modal over it, then
/// Down, so the preview shows the theme after the one in use.
pub(super) fn drive_themes(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    match step {
        0 => press("ctrl-,", window, cx),
        1 => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| root.open_themes_modal(window, cx));
            Ok(())
        }
        _ => press("down", window, cx),
    }
}

/// Step `step` of the `themes-edit` shot: the modal as in the `themes` shot,
/// then Duplicate and edit on the theme in use, the hex input, and a new Ground
/// that takes some pairs below their floor.
pub(super) fn drive_themes_edit(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    match step {
        0 | 1 => drive_themes(step, window, cx),
        2 => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| root.duplicate_theme(window, cx));
            Ok(())
        }
        3 => press("enter", window, cx),
        _ => {
            for key in SHOT_EDITED_GROUND.chars() {
                press(&key.to_string(), window, cx)?;
            }
            press("enter", window, cx)
        }
    }
}

/// Opens the Connections picker over the shot's Tailscale and `ssh`.
pub(super) fn open_picker(window: &mut Window, cx: &mut App) -> Result<()> {
    open_picker_over(Arc::new(ShotPeers), window, cx)
}

/// Opens the Update host confirm over "box", as its Connections row's
/// Update host does.
pub(super) fn open_update_host(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        let host = HostKey::Remote(SHOT_TAILNET_HOST.to_owned());
        root.open_host_update_dialog(host, SHOT_TAILNET_HOST.to_owned(), window, cx);
    });
    Ok(())
}

/// Opens the Connections picker over `peers` and the shot's `ssh`.
pub(super) fn open_picker_over(
    peers: Arc<dyn PeerSource + Send + Sync>,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.set_peer_source(peers);
        root.set_ssh_tester(Arc::new(ShotSsh));
        root.open_connection_picker(window, cx);
    });
    Ok(())
}

/// Step `step` of the `connections-ssh` shot: open the picker; Shift+Tab
/// twice from This PC's row (past Close) to `+ Add host` and press Enter,
/// which opens the form on its Name field; Shift+Tab once to the SSH
/// segment and press Enter, which focuses the Host field; type the host and
/// press Enter, which runs Test connection.
pub(super) fn drive_connections_ssh(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    match step {
        0 => open_picker(window, cx),
        1 => ["shift-tab", "shift-tab", "enter"]
            .into_iter()
            .try_for_each(|key| press(key, window, cx)),
        2 => ["shift-tab", "enter"]
            .into_iter()
            .try_for_each(|key| press(key, window, cx)),
        _ => {
            for c in SHOT_SSH_TYPED.chars() {
                press(&c.to_string(), window, cx)?;
            }
            press("enter", window, cx)
        }
    }
}

/// Where the `update` shot's wheel turns: inside Settings' General page.
const SETTINGS_PAGE_POINT: (i32, i32) = (560, 300);

/// Enough wheel notches to reach a Settings page's end.
const SETTINGS_PAGE_NOTCHES: i16 = 40;

/// Step `step` of the `settings-claude` and `settings-hosts` shots: Settings
/// opens with the keyboard on its tab list, where Down walks the tabs to the
/// last, Claude; then (`settings-claude` only) the wheel takes the page to
/// its end, where the Hooks section is drawn whole.
pub(super) fn drive_claude_page(
    step: usize,
    address: usize,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    if step == 1 {
        return win32::wheel_down(address, SETTINGS_PAGE_POINT, SETTINGS_PAGE_NOTCHES);
    }
    press("ctrl-,", window, cx)?;
    for _ in 0..CLAUDE_TAB_DOWNS {
        press("down", window, cx)?;
    }
    Ok(())
}

/// Step `step` of the `update` shot: Check now, which the shot's updater
/// answers with a ready 0.99.0, and Settings; then the wheel over the
/// General page down to its end, where the update rows are.
pub(super) fn drive_update(
    step: usize,
    address: usize,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    if step == 0 {
        let root = window
            .root::<RootView>()
            .flatten()
            .context("the window has no root view")?;
        root.update(cx, RootView::check_for_updates_now);
        return press("ctrl-,", window, cx);
    }
    win32::wheel_down(address, SETTINGS_PAGE_POINT, SETTINGS_PAGE_NOTCHES)
}

/// Step `step` of the `update-notes` shot: Check now, which the shot's
/// updater answers with a ready 0.99.0, then the What's new window the
/// footer's button opens over it.
pub(super) fn drive_update_notes(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    if step == 0 {
        root.update(cx, RootView::check_for_updates_now);
        return Ok(());
    }
    root.update(cx, |root, cx| root.whats_new_ready(window, cx));
    Ok(())
}

/// Opens Settings and walks the tab list down to the Dashboard tab; once it
/// is drawn, Shift+Tab from the list wraps to its last stop, Test, and
/// Enter presses it; then the page scrolls down to the Test result.
pub(super) fn drive_settings_dashboard(
    step: usize,
    address: usize,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    match step {
        0 => {
            press("ctrl-,", window, cx)?;
            for _ in 0..DASHBOARD_TAB_DOWNS {
                press("down", window, cx)?;
            }
            Ok(())
        }
        1 => {
            press("shift-tab", window, cx)?;
            press("enter", window, cx)
        }
        _ => win32::wheel_down(address, SETTINGS_PAGE_POINT, SETTINGS_PAGE_NOTCHES),
    }
}

/// The `settings-dashboard` shot's summarizer: a keyed provider chosen with
/// its key stored, 37 cents of a dollar spent today.
fn shot_summarizer_status() -> DaemonMessage {
    let provider =
        |id: &str, name: &str, needs_key: bool, privacy: &str| protocol::SummarizerProvider {
            id: id.to_owned(),
            name: name.to_owned(),
            needs_key,
            privacy: privacy.to_owned(),
        };
    DaemonMessage::SummarizerStatus {
        settings: protocol::SummarizerSettings {
            enabled: true,
            provider: "deepseek".to_owned(),
            key_source: protocol::SummarizerKeySource::Stored,
            daily_cap_usd: 1.0,
        },
        providers: vec![
            provider(
                "claude-haiku",
                "Claude Haiku (CLI)",
                false,
                "Runs through the claude CLI on your own account.",
            ),
            provider(
                "deepseek",
                "DeepSeek",
                true,
                "Sends session text to DeepSeek's API.",
            ),
        ],
        keys: vec![protocol::SummarizerKey {
            provider: "deepseek".to_owned(),
            state: protocol::KeyState::Stored,
        }],
        spend_today_usd: 0.37,
        cap_reached: false,
    }
}

/// The `settings-dashboard` shot's Test reply, answering `request_id`.
pub(super) fn shot_summary_test(request_id: Option<String>) -> DaemonMessage {
    DaemonMessage::SummaryTest {
        result: protocol::SummaryTestResult {
            kind: None,
            headline: "Tests pass after the parser fix".to_owned(),
            notification: "The parser fix is in and all 214 tests pass.".to_owned(),
            source: protocol::SummarySource::Model,
        },
        latency_ms: 840,
        cost_usd: 0.0004,
        request_id,
    }
}

/// Opens Settings and walks the tab list down to the Linear tab; once it is
/// drawn, Tab from the list walks its stops (the switch, the key field and
/// Clear) to Test, and Enter presses it.
pub(super) fn drive_settings_linear(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    if step == 0 {
        press("ctrl-,", window, cx)?;
        for _ in 0..LINEAR_TAB_DOWNS {
            press("down", window, cx)?;
        }
        return Ok(());
    }
    for _ in 0..LINEAR_TEST_TABS {
        press("tab", window, cx)?;
    }
    press("enter", window, cx)
}

/// The status a Settings shot's daemon sends first: the summarizer's for
/// `settings-dashboard`, Linear's for `settings-linear`.
pub(super) fn shot_settings_status(view: View) -> Option<DaemonMessage> {
    match view {
        View::SettingsDashboard => Some(shot_summarizer_status()),
        View::SettingsLinear => Some(shot_linear_status()),
        _ => None,
    }
}

/// The `settings-linear` shot's status: Linear on, a saved key, the
/// workspace Leftos and its teams RT and YAAT.
fn shot_linear_status() -> DaemonMessage {
    DaemonMessage::LinearStatus {
        enabled: true,
        key: protocol::LinearKeyState::Stored,
        workspace_name: Some("Leftos".to_owned()),
        team_keys: vec!["RT".to_owned(), "YAAT".to_owned()],
        last_error: None,
        key_saved: true,
    }
}

/// The `settings-linear` shot's Test reply, answering `request_id`.
pub(super) fn shot_linear_test(request_id: Option<String>) -> DaemonMessage {
    DaemonMessage::LinearTest {
        workspace_name: Some("Leftos".to_owned()),
        team_keys: vec!["RT".to_owned(), "YAAT".to_owned()],
        error: None,
        request_id,
    }
}

/// An updater whose every check finds 0.99.0 ready at `installer` in the
/// `update` shot and nothing in any other, which starts nothing and has no
/// last result.
pub(super) struct ShotUpdater {
    pub(super) installer: PathBuf,
    /// Whether a check finds the update: only the `update` shot's does.
    pub(super) offers: bool,
    /// What a release check finds: only the `update-host-breaks` shot's
    /// finds anything, and only that shot's updater is active, so its
    /// dialog runs the check.
    pub(super) breaks: Option<BreaksOffer>,
}

impl Updater for ShotUpdater {
    /// The shot's window never records a version or announces an install,
    /// but in the `update-host-breaks` shot, whose dialog runs a release
    /// check only for an active updater.
    fn is_active(&self) -> bool {
        self.breaks.is_some()
    }

    fn breaks_since(
        &self,
        _from: semver::Version,
    ) -> BoxFuture<'static, Result<Option<BreaksOffer>>> {
        futures::future::ready(Ok(self.breaks.clone())).boxed()
    }

    /// Every shot's feed lists 0.99.0 as its newest release.
    fn newest_release(&self) -> BoxFuture<'static, Result<Option<semver::Version>>> {
        futures::future::ready(Ok(Some(semver::Version::new(0, 99, 0)))).boxed()
    }

    fn check(&self, _current: &semver::Version) -> BoxFuture<'static, Result<Option<Ready>>> {
        if !self.offers {
            return futures::future::ready(Ok(None)).boxed();
        }
        let path = self.installer.clone();
        let ready = std::fs::File::open(&path)
            .with_context(|| format!("opening {}", path.display()))
            .map(|file| {
                Some(Ready {
                    version: semver::Version::new(0, 99, 0),
                    path,
                    file,
                    notes: SHOT_NOTES.to_owned(),
                })
            });
        futures::future::ready(ready).boxed()
    }

    fn start_installer(&self, _ready: &Ready) -> Result<()> {
        bail!("the shot starts no installer")
    }

    fn changelog(
        &self,
        _after: Option<semver::Version>,
        _through: semver::Version,
    ) -> BoxFuture<'static, Result<String>> {
        use futures::FutureExt as _;
        futures::future::ready(Ok(SHOT_NOTES.to_owned())).boxed()
    }

    fn read_last_result(&self) -> Option<LastResult> {
        None
    }
}

/// Opens the sessions panel's ⋯ menu, which lies over the repo rows, and
/// raises a sticky toast over the panes, so both floating surfaces show.
pub(super) fn open_menu(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.push_toast_spec(
            ToastSpec {
                kind: ToastKind::Info,
                title: "Resumed 2 sessions after restart".to_owned(),
                detail: Some("1 stays in Recover".to_owned()),
                key: None,
                sticky: true,
                actions: Vec::new(),
            },
            cx,
        );
        root.open_more_menu(window, cx);
    });
    Ok(())
}

/// Step `step` of the `settings-accounts` shot, and the first of the
/// `settings-accounts-rows` one: Settings on its Accounts
/// tab, then the wheel down the page to the auto-switch block. The tab list's
/// position depends on the host's feature list and the agents it offers, so
/// the tab is chosen by name rather than walked to with Down.
pub(super) fn drive_settings_accounts(
    step: usize,
    address: usize,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    if step > 0 {
        return win32::wheel_down(address, SETTINGS_PAGE_POINT, SETTINGS_PAGE_NOTCHES);
    }
    press("ctrl-,", window, cx)?;
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.show_settings_tab("Accounts", window, cx);
    });
    Ok(())
}

/// The most Tab presses the rows shot takes to reach ops' Log in again.
const ACCOUNT_ROWS_TABS: usize = 60;

/// Step 0 opens the `settings-accounts-rows` shot's page; step 1 Tabs to
/// ops' Log in again and presses it, so its login runs.
pub(super) fn drive_settings_accounts_rows(
    step: usize,
    address: usize,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    if step == 0 {
        return drive_settings_accounts(0, address, window, cx);
    }
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    for _ in 0..ACCOUNT_ROWS_TABS {
        press("tab", window, cx)?;
        if root.read(cx).settings_focus(window, cx) == Some("settings-accounts-relogin-2") {
            return press("enter", window, cx);
        }
    }
    bail!("Tab never reached ops' Log in again")
}

pub(super) fn drive_settings_sounds(window: &mut Window, cx: &mut App) -> Result<()> {
    for key in ["ctrl-,", "down", "tab", "tab", "tab", "enter"] {
        press(key, window, cx)?;
    }
    Ok(())
}

/// Opens Settings and searches for the Toast position row, which the search
/// scrolls into view on the Notifications tab and outlines.
pub(super) fn drive_settings_toast_position(window: &mut Window, cx: &mut App) -> Result<()> {
    press("ctrl-,", window, cx)?;
    press("ctrl-f", window, cx)?;
    for c in "toast position".chars() {
        let key = if c == ' ' {
            "space".to_owned()
        } else {
            c.to_string()
        };
        press(&key, window, cx)?;
    }
    Ok(())
}
