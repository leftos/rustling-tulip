//! A fake daemon for the native client's UI specs: the root view on a test
//! window, fed daemon messages, read back through the commands it sends.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use daemon_client::device_tokens::MemoryTokens;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{
    App, AppContext as _, Bounds, ClipboardKind, DevicePixels, Entity, Font, FontId, FontMetrics,
    FontRun, GlyphId, InputHandler, KeyDownEvent, Keystroke, LineLayout, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, NoopTextSystem, Pixels, Platform as _, PlatformTextSystem, Point,
    RenderGlyphParams, ScrollDelta, ScrollEvent, Size, TestAppContext,
    TestBackgroundExecutorExt as _, TextRenderingMode, TouchPhase, VisualTestContext, Window,
    WindowId, point, px,
};
use protocol::{
    ClientMessage, DaemonMessage, GridNode, KeyState, PaneFollow, RepoEntry, SessionSnapshot,
    SpawnTarget, SplitDirection, SummarizerKey, SummarizerKeySource, SummarizerSettings, TabEntry,
    WorkspaceEntry,
};
use rustling_tulip_native::{
    Activity, BadgeOverlay, Clip, ClipSource, Clock, Connection, ContainerKind, FileFilter,
    FilePicker, FolderPicker, HandshakeInfo, LogPaths, MinimizedQuery, NetCommand, NetDeps,
    NetEvent, NoTaskbarBadge, NoToastPlacer, Notifier, NotifyKind, NotifyState, OpenFailure,
    OpenLocalFuture, Opener, PairingAction, PairingActionSink, PairingToast, PhysicalRect, QuitFn,
    RootDeps, RootShape, RootView, SavePicker, ScPanel, SilentNotifier, SilentSounder, Sounder,
    TaskbarBadge, ToastPlacer, TranscriptView, Transport, WorkArea, bind_keys, log_paths,
    phone::PhoneRoot,
    phone::push::{FakePushPlatform, PushPlatform},
    remote_access::Autostart,
    set_bitmap_reader, set_idle_reader, spawn_net,
    target::{HostKey, Target},
    ui_theme::UiTheme,
    update::{AlreadyRunning, Breaks, BreaksOffer, LastResult, Ready, Updater},
};
use serde_json::{Value, json};

pub mod linear_server;
pub mod live;
pub mod profile_server;
pub mod update_feed;

pub const PROTOCOL: u32 = 1;

/// The width, in points, of the window [`Harness::phone`] opens: under the
/// 700 points two panes need, so it draws one pane at a time, and wide
/// enough that the terminal's key bar shows every key unscrolled (an
/// iPhone's 402 scrolls it sideways).
pub const PHONE_WIDTH: f32 = 600.0;

/// The height, in points, of the window [`Harness::phone`] opens: an
/// iPhone's in portrait.
pub const PHONE_HEIGHT: f32 = 874.0;

/// The platform's secondary modifier alone (Cmd on macOS, Ctrl elsewhere),
/// as `Modifiers::secondary_key` reads it off the test platform, for code
/// with no `App` at hand.
pub fn secondary_key() -> Modifiers {
    let mac = cfg!(target_os = "macos");
    Modifiers {
        platform: mac,
        control: !mac,
        ..Modifiers::none()
    }
}

/// The families gpui 0.2.2's test text system listed; the pinned gpui's lists none.
pub const LISTED_FAMILIES: &[&str] = &[
    "Adwaita Sans",
    "Arial",
    "Cantarell",
    "DejaVu Sans",
    "Helvetica",
    "Noto Sans",
    "Segoe UI",
    "Ubuntu",
];

/// The test text system with a list of font families, as gpui 0.2.2's had.
struct ListedFamilies {
    families: &'static [&'static str],
    inner: NoopTextSystem,
}

impl PlatformTextSystem for ListedFamilies {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui::Result<()> {
        self.inner.add_fonts(fonts)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.families
            .iter()
            .map(|name| (*name).to_owned())
            .collect()
    }

    fn font_id(&self, descriptor: &Font) -> gpui::Result<FontId> {
        self.inner.font_id(descriptor)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> gpui::Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> gpui::Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(
        &self,
        params: &RenderGlyphParams,
    ) -> gpui::Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> gpui::Result<(Size<DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.inner.layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }
}

/// Runs `spec` as `#[gpui::test]` does, on a test platform whose text system lists `families`.
pub fn with_listed_families(
    name: &'static str,
    families: &'static [&'static str],
    spec: impl Fn(&mut TestAppContext) + std::panic::RefUnwindSafe,
) {
    gpui::run_test(
        1,
        &[],
        0,
        &mut |runtime, _| {
            let text_system = Arc::new(ListedFamilies {
                families,
                inner: NoopTextSystem,
            });
            let mut cx = TestAppContext::builder()
                .with_scheduler(runtime.scheduler().clone())
                .with_text_system(text_system)
                .build();
            cx.update(|cx| cx.set_name(name));
            spec(&mut cx);
            cx.run_until_parked_with_frame();
            cx.background_executor().forbid_parking();
            cx.quit();
            cx.run_until_parked_with_frame();
            drop(cx);
            runtime.finish();
        },
        None,
    );
}

/// The `NetDeps::open_local` of every spec: a plain loopback connection, no
/// daemon proof.
pub fn plain_open() -> Box<dyn Fn(u16, String) -> OpenLocalFuture + Send> {
    Box::new(|port, _| {
        Box::pin(async move {
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .map_err(|err| daemon_client::ProvenConnectError::Connect(err.into()))
        })
    })
}

/// The features the fake daemon lists in its `Welcome`, as a current daemon
/// does.
pub fn daemon_features() -> Vec<String> {
    vec![
        protocol::FEATURE_AGENT_COMMANDS.to_owned(),
        protocol::FEATURE_DETAILED_LOGGING.to_owned(),
        protocol::FEATURE_SPAWN_EXTRA_ARGS.to_owned(),
    ]
}

/// A fresh copy of Linear issue `identifier` titled `title`: In Progress,
/// High, in project `Linear links`, fetched now.
pub fn linear_issue(identifier: &str, title: &str) -> protocol::LinearIssue {
    let now = chrono::Utc::now();
    protocol::LinearIssue {
        identifier: identifier.to_owned(),
        title: title.to_owned(),
        url: format!("https://linear.app/acme/issue/{identifier}"),
        state: Some(protocol::LinearState {
            name: "In Progress".to_owned(),
            kind: protocol::LinearStateKind::Started,
            color: "#f2c94c".to_owned(),
        }),
        priority: 2,
        priority_label: "High".to_owned(),
        project: Some("Linear links".to_owned()),
        releases: vec!["vNext".to_owned()],
        assignee: Some("Ada".to_owned()),
        updated_at: Some(now),
        completed_at: None,
        fetched_at: now,
        stale: false,
    }
}

/// The daemon's `LinearIssues` carrying `issues`.
pub fn linear_issues(issues: Vec<protocol::LinearIssue>) -> DaemonMessage {
    DaemonMessage::LinearIssues { issues }
}

/// The fake daemon's `Welcome` on `protocol_version`, listing
/// [`daemon_features`].
pub fn welcome(protocol_version: u32) -> DaemonMessage {
    DaemonMessage::Welcome {
        protocol_version,
        supported_versions: vec![protocol_version],
        features: daemon_features(),
        daemon_id: None,
        origin: None,
        build_version: None,
    }
}

/// The fake daemon's `Welcome` on `protocol_version`, reporting its build
/// version as `build_version`, as a daemon of that release does.
pub fn welcome_with_version(protocol_version: u32, build_version: &str) -> DaemonMessage {
    DaemonMessage::Welcome {
        protocol_version,
        supported_versions: vec![protocol_version],
        features: daemon_features(),
        daemon_id: None,
        origin: None,
        build_version: Some(build_version.to_owned()),
    }
}

/// The fake daemon's `Welcome` on `protocol_version` as [`welcome`] sends
/// it, naming the daemon `daemon_id`.
pub fn welcome_with_id(protocol_version: u32, daemon_id: &str) -> DaemonMessage {
    DaemonMessage::Welcome {
        protocol_version,
        supported_versions: vec![protocol_version],
        features: daemon_features(),
        daemon_id: Some(daemon_id.to_owned()),
        origin: None,
        build_version: None,
    }
}

/// A connection to `target` open on `port`, welcomed with `features`.
fn connected_to(target: Target, port: u16, features: Vec<String>) -> Connection {
    let mut conn = Connection::for_target(target);
    conn.on_connecting();
    conn.on_socket_open(port);
    conn.on_welcome(PROTOCOL, features, None);
    conn
}

/// A connection open on the fake daemon's port, welcomed with `features`.
fn connected(features: Vec<String>) -> Connection {
    connected_to(Target::Local, 4242, features)
}

/// Whether the Gates panel is the one showing.
fn gates_open(root: &RootView) -> bool {
    !root.sidebar_collapsed() && root.shown_activity() == Activity::Gates
}

/// The row index after `prefix` in a Gates row selector such as
/// `gates-recent-2-command=...`.
fn gates_index(selector: &str, prefix: &str) -> Option<usize> {
    selector
        .strip_prefix(prefix)?
        .split(['-', '='])
        .next()?
        .parse()
        .ok()
}

/// Whether the rail's side of the window shows what `selector` tags: the
/// panels, the divider, the badge and the source-control panel's parts.
/// Selectors it does not know count as present.
fn side_part_shown(root: &RootView, selector: &str) -> bool {
    let open = !root.sidebar_collapsed();
    match selector {
        "sidebar-panel" => open && root.shown_activity() == Activity::Sessions,
        "sidebar-divider" => open,
        "activity-badge" => root.activity_badge().is_some(),
        "activity-gates" => !root.gates_hosts().is_empty(),
        "footer-gates" => root.gates_header().is_some(),
        "gates-host" => gates_open(root) && root.gates_hosts().len() > 1,
        _ if selector.starts_with("gates@") => {
            gates_open(root)
                && root.gates_hosts().iter().any(|host| {
                    host.wire()
                        .is_some_and(|key| selector.starts_with(&format!("gates@{key}-")))
                })
        }
        _ if selector.starts_with("footer-gates-tail") => root.gates_failure_tail().is_some(),
        "gates-badge" => root.gates_badge().is_some(),
        "gates-panel" | "gates-header" => open && root.shown_activity() == Activity::Gates,
        _ if selector == "gates-menu" || selector.starts_with("gates-menu-") => {
            root.gates_menu_open()
        }
        "gates-recent" => gates_open(root) && root.gates_recent_count().is_some(),
        _ if selector.starts_with("gates-recent-empty") => {
            gates_open(root) && root.gates_recent_count() == Some(0)
        }
        _ if selector.starts_with("gates-recent-") => {
            gates_open(root)
                && gates_index(selector, "gates-recent-")
                    .is_some_and(|n| root.gates_recent_count().is_some_and(|count| n < count))
        }
        "gates-week" | "gates-week-toggle" => gates_open(root) && root.gates_week_count().is_some(),
        _ if selector.starts_with("gates-week-empty") => {
            gates_open(root) && root.gates_week_open() && root.gates_week_count() == Some(0)
        }
        _ if selector.starts_with("gates-week-") => {
            gates_open(root)
                && root.gates_week_open()
                && gates_index(selector, "gates-week-")
                    .is_some_and(|n| root.gates_week_count().is_some_and(|count| n < count))
        }
        "recover-badge" => root.recover_badge().is_some(),
        "needs-you-badge" => root.needs_you_badge().is_some(),
        "needs-you-panel" | "needs-you-header" => open && root.activity() == Activity::NeedsYou,
        "needs-you-empty" => {
            open && root.activity() == Activity::NeedsYou && root.needs_you_rows().is_empty()
        }
        _ if selector.starts_with("needs-you-row-") => {
            open && root.activity() == Activity::NeedsYou
                && root
                    .needs_you_rows()
                    .iter()
                    .any(|row| selector.strip_prefix("needs-you-row-") == Some(&row.session_id))
        }
        "sc-picker-menu" => sc_picker_shown(root),
        _ if selector.starts_with("sc-picker-") => {
            sc_picker_shown(root)
                && root
                    .sc_picker_rows()
                    .iter()
                    .any(|row| row.selector == selector)
        }
        _ if selector.starts_with("sc-") => {
            open && root.activity() == Activity::SourceControl
                && sc_part_shown(&root.source_control_panel(), selector)
        }
        _ => true,
    }
}

/// Whether the picker's menu draws: open, and its button offered, since the
/// menu hangs under the button.
fn sc_picker_shown(root: &RootView) -> bool {
    root.sc_picker_open() && root.source_control_panel().picker.is_some()
}

/// Whether the layout chooser, the worktree cleanup-failed dialog, the pane
/// dialogs, the empty pane's menu, the Recover dialog or the exit dialog
/// shows `selector`: the
/// dialog while it is open, a control while the open dialog has it, and the
/// header's move button on a shown pane with a session. `None` for any
/// other selector.
/// Whether the session menu shows its part `selector` tags: the menu, its
/// state actions, the rows under them, its appearance rows or an open
/// submenu's rows; `None` for a selector of no session menu part.
fn session_menu_part_shown(root: &RootView, selector: &str) -> Option<bool> {
    let selector = selector.to_owned();
    let shown = if selector == "session-menu-accent" || selector.starts_with("accent-") {
        root.appearance_group_rows().contains(&selector)
    } else if selector == "session-menu" {
        root.session_menu().is_some()
    } else if selector.starts_with("menu-") {
        root.menu_rows().contains(&selector)
    } else if selector.starts_with("session-menu-")
        || selector.starts_with("duplicate-")
        || selector.starts_with("move-")
    {
        root.menu_groups().concat().contains(&selector)
    } else {
        return None;
    };
    Some(shown)
}

/// Whether the model shows the toast part `selector` tags: an action
/// button (`toast-action-<id>-<action>`), the × or the card; None when it
/// tags no toast part.
fn toast_part_shown(root: &RootView, selector: &str) -> Option<bool> {
    if let Some((id, action)) = selector
        .strip_prefix("toast-action-")
        .and_then(|rest| rest.split_once('-'))
    {
        return Some(root.toasts().iter().any(|toast| {
            toast.id.to_string() == id && toast.actions.iter().any(|a| a.id == action)
        }));
    }
    let id = selector
        .strip_prefix("toast-close-")
        .or_else(|| selector.strip_prefix("toast-"))?;
    Some(root.toasts().iter().any(|toast| toast.id.to_string() == id))
}

fn modal_part_shown(root: &RootView, selector: &str) -> Option<bool> {
    let has = |controls: Vec<(String, String)>| controls.iter().any(|(c, _)| c == selector);
    let shown = if selector == "layout-chooser" {
        root.layout_chooser_open()
    } else if selector.starts_with("layout-choose-") || selector.starts_with("chooser-") {
        has(root.layout_chooser_controls())
    } else if selector == "cleanup-failed" {
        root.cleanup_failed_open()
    } else if selector.starts_with("cleanup-") {
        has(root.cleanup_failed_controls())
    } else if selector == "pane-close" {
        root.pane_close_open()
    } else if selector.starts_with("pane-close-") {
        has(root.pane_close_controls())
    } else if selector == "move-panes" {
        root.move_panes_open()
    } else if selector.starts_with("move-panes-") {
        has(root.move_panes_controls())
    } else if selector == "empty-pane-menu" {
        root.empty_pane_menu().is_some()
    } else if selector.starts_with("empty-pane-menu-")
        || selector.starts_with("empty-pane-move-")
        || selector == "empty-pane-close"
    {
        root.empty_pane_menu_rows()
            .iter()
            .any(|row| row == selector)
    } else if let Some(pane) = selector.strip_prefix("pane-move-new-tab-") {
        root.active_pane_ids().iter().any(|p| p == pane) && root.pane_session(pane).is_some()
    } else if selector == "undo-shelf" {
        !root.undo_entries().is_empty()
    } else if let Some(id) = selector
        .strip_prefix("undo-entry-")
        .or_else(|| selector.strip_prefix("undo-action-"))
        .or_else(|| selector.strip_prefix("undo-dismiss-"))
    {
        root.undo_entries()
            .iter()
            .any(|entry| entry.id.to_string() == id)
    } else if selector == "worktrees-manager" {
        root.worktrees_manager_open()
    } else if selector.starts_with("worktrees-manager-") {
        root.worktrees_manager_buttons()
            .iter()
            .any(|button| button.selector == selector)
    } else if selector == "recover" {
        root.recover_open()
    } else if selector.starts_with("recover-") && selector != "recover-badge" {
        has(root.recover_controls())
    } else if selector == "workspace-creator" || selector == "workspace-creator-panel" {
        root.workspace_creator_open()
    } else if selector.starts_with("workspace-creator-") {
        has(root.workspace_creator_controls())
    } else if selector == "vscode-prompt" || selector == "vscode-prompt-panel" {
        root.vscode_prompt_open()
    } else if selector.starts_with("vscode-prompt-") {
        has(root.vscode_prompt_controls())
    } else if selector == "repo-remove-dialog" || selector == "repo-remove-panel" {
        root.repo_remove_open()
    } else if selector.starts_with("repo-remove-") {
        has(root.repo_remove_buttons())
    } else if selector == "exit-confirm-dialog" {
        root.exit_dialog_open()
    } else if selector.starts_with("exit-") {
        root.exit_dialog_buttons()
            .iter()
            .any(|(button, _, _)| button == selector)
    } else {
        return None;
    };
    Some(shown)
}

/// Whether `selector` tags a part drawn only inside the Settings window: its
/// own controls, and the themes editor the Settings window's Appearance tab
/// opens. The activity bar's Settings button is tagged `settings-open` and
/// stays out, since the rail draws it with Settings closed.
fn is_settings_only(selector: &str) -> bool {
    selector != "settings-open"
        && (selector.starts_with("settings-") || selector.starts_with("themes-"))
}

/// Whether the sessions panel's model still shows what a sidebar selector
/// tags, assuming the panel itself is shown: a leaf while an expanded
/// container lists the session, its pill too once the tab list is in, the
/// Unbound or Detached banner while that container is expanded, and the
/// view toggle. `None` for any other selector.
fn sidebar_part_shown(root: &RootView, selector: &str) -> Option<bool> {
    if let Some(shown) = container_banner_part_shown(root, selector) {
        return Some(shown);
    }
    if let Some(shown) = container_row_shown(root, selector) {
        return Some(shown);
    }
    let containers = || {
        root.sidebar_containers()
            .into_iter()
            .filter(|c| !c.collapsed)
    };
    // A leaf part names its leaf by `leaf_key`: `<host key>::<id>` on a
    // remote host, the bare id on This PC.
    let on_host = |key: &str| -> (HostKey, String) {
        key.rsplit_once("::").map_or_else(
            || (HostKey::Local, key.to_owned()),
            |(host, id)| (HostKey::Remote(host.to_owned()), id.to_owned()),
        )
    };
    let listed = |host: &HostKey, id: &str| {
        containers().any(|c| &c.host == host && c.leaves.iter().any(|leaf| leaf.id == id))
    };
    if selector == "unbound-banner" {
        Some(containers().any(|c| c.kind == ContainerKind::Unbound))
    } else if selector == "detached-banner" {
        Some(containers().any(|c| c.kind == ContainerKind::Detached))
    } else if selector.starts_with("sidebar-view-") {
        Some(true)
    } else if selector == "sidebar-no-repos" || selector == "sidebar-add-repo" {
        Some(root.no_repos_yet())
    } else if let Some(key) = selector.strip_prefix("leaf-pill-") {
        let (host, id) = on_host(key);
        Some(root.leaf_tab_pill_on(&host, &id).is_some() && listed(&host, &id))
    } else if let Some(key) = selector
        .strip_prefix("leaf-resume-")
        .or_else(|| selector.strip_prefix("leaf-dismiss-"))
    {
        let (host, id) = on_host(key);
        let offered = root
            .leaf_buttons_on(&host, &id)
            .iter()
            .any(|(s, _)| s == selector);
        Some(offered && listed(&host, &id))
    } else {
        // A leaf's label draws while its leaf is listed.
        let key = selector.strip_prefix("leaf-")?;
        let (host, id) = on_host(key.strip_suffix("-label").unwrap_or(key));
        Some(listed(&host, &id))
    }
}

/// The prefixes a sidebar container's key starts with, and the keys that
/// are a whole key on their own.
const CONTAINER_KEY_PREFIXES: &[&str] = &["ws:", "repo:", "standalone:", "cwd:", "tab:"];
const CONTAINER_BARE_KEYS: &[&str] = &["detached", "unbound"];

/// Whether the sidebar lists the container a `container-<key>` row selector
/// names, as the last painted frame may still hold the bounds of a row the
/// sidebar no longer draws. A part of a listed container's row
/// (`container-<key>-name`) is left to the other checks; `None` for any
/// selector that names no container key.
fn container_row_shown(root: &RootView, selector: &str) -> Option<bool> {
    let rest = selector.strip_prefix("container-")?;
    let names_a_key = CONTAINER_KEY_PREFIXES
        .iter()
        .any(|prefix| rest.starts_with(prefix))
        || CONTAINER_BARE_KEYS.contains(&rest);
    if !names_a_key {
        return None;
    }
    let keys: Vec<String> = root
        .sidebar_containers()
        .into_iter()
        .map(|container| container.key)
        .collect();
    if keys.iter().any(|key| key == rest) {
        return Some(true);
    }
    let part_of_listed = keys.iter().any(|key| rest.starts_with(&format!("{key}-")));
    (!part_of_listed).then_some(false)
}

/// Whether the folder banner of the DIR or SH container a
/// `container-<key>-banner`, `-add-repo` or `-add-workspace` selector names
/// is drawn; `None` for any other selector.
fn container_banner_part_shown(root: &RootView, selector: &str) -> Option<bool> {
    let rest = selector.strip_prefix("container-")?;
    let (key, wants_suggestion) = if let Some(key) = rest.strip_suffix("-banner") {
        (key, false)
    } else if let Some(key) = rest.strip_suffix("-add-repo") {
        (key, false)
    } else {
        (rest.strip_suffix("-add-workspace")?, true)
    };
    let Some((host, path)) = banner_path(root, key) else {
        return Some(false);
    };
    Some(!wants_suggestion || root.cwd_workspace_suggestion_on(&host, &path).is_some())
}

/// The host and folder an expanded DIR or SH container with `key` draws its
/// banner for.
fn banner_path(root: &RootView, key: &str) -> Option<(HostKey, String)> {
    root.sidebar_containers()
        .into_iter()
        .find(|c| c.key == key && !c.collapsed)
        .filter(|c| matches!(c.kind, ContainerKind::Shell | ContainerKind::Dir))
        .and_then(|c| c.path.map(|path| (c.host, path)))
}

/// Whether the shown source-control panel draws what `selector` tags.
fn sc_part_shown(panel: &ScPanel, selector: &str) -> bool {
    let section = |id: &str| panel.sections.iter().any(|row| row.id == id);
    if let Some(id) = selector.strip_prefix("sc-section-body-") {
        section(id)
    } else if let Some(id) = selector.strip_prefix("sc-section-") {
        section(id)
    } else {
        match selector {
            "sc-refresh" => panel.refresh,
            "sc-picker" => panel.picker.is_some(),
            "sc-context" => panel.context.is_some(),
            _ => true,
        }
    }
}

/// A scratch directory under the system temp dir, removed on drop.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "rt-native-spec-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create the spec's ui dir");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A clock the spec moves by hand, together with the executor's.
#[derive(Clone)]
pub struct TestClock(Arc<Mutex<Instant>>);

impl TestClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    fn clock(&self) -> Clock {
        let now = Arc::clone(&self.0);
        Arc::new(move || *now.lock().expect("test clock lock"))
    }

    fn advance(&self, by: Duration) {
        *self.0.lock().expect("test clock lock") += by;
    }
}

/// A session fixture: an idle interactive claude session with no members.
pub struct SessionBuilder(Value);

pub fn session(id: &str) -> SessionBuilder {
    SessionBuilder(json!({
        "id": id,
        "label": id,
        "kind": "single",
        "members": [],
        "status": "idle",
        "mode": "interactive",
        "started_at": "2026-01-01T00:00:00Z",
        "exit_code": null,
        "metrics": { "input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "last_activity_at": null },
        "recent_actions": [],
        "agent": "claude",
    }))
}

impl SessionBuilder {
    fn set(mut self, key: &str, value: Value) -> Self {
        self.0[key] = value;
        self
    }

    /// The subagents the session's agent started, as [`subagent`] builds
    /// them.
    pub fn subagents(self, list: Vec<Value>) -> Self {
        self.set("subagents", Value::Array(list))
    }

    /// A plain shell outside every repo, in `cwd`.
    pub fn shell(self, cwd: &str) -> Self {
        self.set("mode", json!("plain_shell"))
            .set("kind", json!("standalone"))
            .set("current_cwd", json!(cwd))
    }

    /// A plain shell with an owner kind, so an unregistered cwd groups as DIR.
    pub fn dir_shell(self, cwd: &str) -> Self {
        self.set("mode", json!("plain_shell"))
            .set("current_cwd", json!(cwd))
    }

    pub fn agent(self, agent: &str) -> Self {
        self.set("agent", json!(agent))
    }

    /// Without an agent, so no summary of it can be written.
    pub fn no_agent(self) -> Self {
        self.set("agent", Value::Null)
    }

    pub fn headless(self) -> Self {
        self.set("mode", json!("headless"))
    }

    pub fn status(self, status: &str) -> Self {
        self.set("status", json!(status))
    }

    /// When the status last changed.
    pub fn status_since(self, at: DateTime<Utc>) -> Self {
        self.set("status_since", json!(at))
    }

    /// With a model-written summary of `kind` (`needs_answer`,
    /// `working_update`, `done_waiting`) made at `updated_at`.
    pub fn summary(self, kind: &str, updated_at: DateTime<Utc>) -> Self {
        self.set(
            "summary",
            json!({ "kind": kind, "headline": "", "lines": [], "updated_at": updated_at, "source": "model" }),
        )
    }

    /// Idle with its turn's background work still running.
    pub fn background(self) -> Self {
        self.set("background", json!(true))
    }

    /// Marked "Don't count as busy".
    pub fn busy_excluded(self) -> Self {
        self.set("busy_excluded", json!(true))
    }

    /// What its agent's hooks last reported it is waiting for.
    pub fn pending_input(self, value: Value) -> Self {
        self.set("pending_input", value)
    }

    pub fn in_repo(self, repo_id: &str) -> Self {
        self.set(
            "members",
            json!([{ "repo_id": repo_id, "repo_name": repo_id, "branch": "main", "worktree_path": "" }]),
        )
    }

    /// Members as `(repo id, branch, worktree path)`, each repo named by
    /// its id.
    pub fn members(self, members: &[(&str, &str, &str)]) -> Self {
        let members: Vec<Value> = members
            .iter()
            .map(|(repo_id, branch, path)| {
                json!({ "repo_id": repo_id, "repo_name": repo_id, "branch": branch, "worktree_path": path })
            })
            .collect();
        self.set("members", Value::Array(members))
    }

    /// A member of `repo_id` on a worktree of its own.
    pub fn worktree(self, repo_id: &str) -> Self {
        self.set(
            "members",
            json!([{ "repo_id": repo_id, "repo_name": repo_id, "branch": "wt/x", "worktree_path": "C:/wt/x" }]),
        )
        .set("has_per_session_worktree", json!(true))
        .set("worktree_paths", json!(["C:/wt/x"]))
    }

    /// Stopped with its child's exit code.
    pub fn exited(self, code: i32) -> Self {
        self.set("status", json!("stopped"))
            .set("exit_code", json!(code))
    }

    /// Left behind by a daemon restart that could not reattach it.
    pub fn abandoned(self) -> Self {
        self.set("status", json!("stopped"))
            .set("is_abandoned", json!(true))
    }

    /// Still running, but its PTY was lost across a daemon restart.
    pub fn orphan(self) -> Self {
        self.set("is_orphan", json!(true))
    }

    /// Parked: stopped and kept in the sidebar to resume.
    pub fn inactive(self) -> Self {
        self.set("status", json!("stopped"))
            .set("is_inactive", json!(true))
    }

    pub fn in_workspace(self, workspace_id: &str) -> Self {
        self.set("kind", json!("workspace"))
            .set("workspace_id", json!(workspace_id))
    }

    /// Named `label` by the user.
    pub fn user_label(self, label: &str) -> Self {
        self.set("user_label", json!(label))
    }

    /// The daemon's account-login session, in its scratch folder.
    pub fn account_login(self) -> Self {
        self.set("role", json!("account_login"))
    }

    /// With `label` as the daemon's label.
    pub fn label(self, label: &str) -> Self {
        self.set("label", json!(label))
    }

    /// Showing `chips`, as the daemon evaluates them from the session's
    /// agent options.
    pub fn agent_chips(self, chips: Value) -> Self {
        self.set("agent_chips", chips)
    }

    pub fn terminal_title(self, title: &str) -> Self {
        self.set("terminal_title", json!(title))
    }

    pub fn program_name(self, program: &str) -> Self {
        self.set("program_name", json!(program))
    }

    /// The prompt it was running when the daemon went down.
    pub fn last_prompt(self, prompt: &str) -> Self {
        self.set("last_prompt", json!(prompt))
    }

    pub fn cwd(self, cwd: &str) -> Self {
        self.set("current_cwd", json!(cwd))
    }

    /// The agent's conversation the session runs, which a dispatch run's
    /// `session_id` names.
    pub fn conversation_id(self, id: &str) -> Self {
        self.set("conversation_id", json!(id))
    }

    /// When the session started.
    pub fn started_at(self, at: DateTime<Utc>) -> Self {
        self.set("started_at", json!(at))
    }

    /// With a model-written summary headed `headline` whose lines are
    /// `lines` as `(text, at)`, newest first.
    pub fn summary_lines(self, headline: &str, lines: &[(&str, DateTime<Utc>)]) -> Self {
        let lines: Vec<Value> = lines
            .iter()
            .map(|(text, at)| json!({ "text": text, "at": at, "source": "model" }))
            .collect();
        let updated_at = lines
            .first()
            .map_or_else(|| json!(Utc::now()), |line| line["at"].clone());
        self.set(
            "summary",
            json!({ "kind": null, "headline": headline, "lines": lines, "updated_at": updated_at, "source": "model" }),
        )
    }

    pub fn build(self) -> SessionSnapshot {
        serde_json::from_value(self.0).expect("session fixture")
    }
}

/// A Dashboard facts fixture: nothing known yet but the session id, and a
/// now line no daemon rule worded.
pub struct FactsBuilder(Value);

pub fn facts(session_id: &str) -> FactsBuilder {
    FactsBuilder(json!({ "session_id": session_id, "now": { "kind": "unknown", "text": "" } }))
}

impl FactsBuilder {
    fn set(mut self, key: &str, value: Value) -> Self {
        self.0[key] = value;
        self
    }

    /// The daemon's now line, e.g. `("running_tool", "Running Bash · 1m: cargo test")`.
    pub fn now(self, kind: &str, text: &str) -> Self {
        self.set("now", json!({ "kind": kind, "text": text }))
    }

    pub fn context(self, percent: u8) -> Self {
        self.set("context_percent", json!(percent))
    }

    /// The tokens the newest reply's context held.
    pub fn context_tokens(self, tokens: u64) -> Self {
        self.set("context_tokens", json!(tokens))
    }

    pub fn cost(self, usd: f64) -> Self {
        self.set("cost_usd", json!(usd))
    }

    pub fn tokens_in(self, tokens: u64) -> Self {
        self.set("tokens_in", json!(tokens))
    }

    /// Ten one-minute tool-call counts, oldest first.
    pub fn activity(self, counts: &[u16]) -> Self {
        self.set("activity", json!(counts))
    }

    /// The stuck reasons, as the wire spells them.
    pub fn stuck(self, reasons: Value) -> Self {
        self.set("stuck", reasons)
    }

    /// The agent tree below the main agent, as the wire spells it.
    pub fn agents(self, tree: Value) -> Self {
        self.set("agents", tree)
    }

    pub fn last_activity(self, at: DateTime<Utc>) -> Self {
        self.set("last_activity_at", json!(at))
    }

    pub fn issue(self, key: &str) -> Self {
        self.set("issue", json!(key))
    }

    pub fn build(self) -> protocol::SessionFacts {
        serde_json::from_value(self.0).expect("facts fixture")
    }
}

/// A `DashboardFacts` message carrying `facts`, with the day's totals not
/// known yet.
pub fn facts_message(facts: Vec<protocol::SessionFacts>) -> DaemonMessage {
    DaemonMessage::DashboardFacts {
        facts,
        totals: protocol::DayTotals::default(),
        linear_synced_at: None,
    }
}

/// An `ActivityTracks` message: the whole two-hour window as of `now`.
pub fn activity_tracks_message(
    now: DateTime<Utc>,
    hours: u32,
    segments: Vec<protocol::ActivitySegment>,
) -> DaemonMessage {
    DaemonMessage::ActivityTracks {
        now,
        hours,
        segments,
    }
}

/// An account fixture: store number `number`, aliased `alias` with the
/// email `{alias}@example.com`, signed in, not in use, its five-hour window
/// at 34 % resetting in two hours and its seven-day window at 12 %
/// resetting in two days, fetched just now.
pub fn account(number: u32, alias: &str) -> AccountBuilder {
    let now = Utc::now();
    AccountBuilder(protocol::AccountSnapshot {
        number,
        email: format!("{alias}@example.com"),
        alias: Some(alias.to_owned()),
        organization_name: None,
        kind: protocol::AccountKind::Oauth,
        active: false,
        disabled: false,
        status: protocol::AccountUsageStatus::Ok,
        five_hour: Some(protocol::AccountUsageWindow {
            pct: 34.0,
            resets_at: Some(now + chrono::Duration::hours(2)),
        }),
        seven_day: Some(protocol::AccountUsageWindow {
            pct: 12.0,
            resets_at: Some(now + chrono::Duration::days(2)),
        }),
        model_limits: Vec::new(),
        extra_usage: None,
        prepaid: None,
        may_spend_credits: false,
        sign_in_ends_at: None,
        fetched_at: Some(now),
        error: None,
    })
}

/// The [`protocol::AccountSnapshot`] a spec words.
pub struct AccountBuilder(protocol::AccountSnapshot);

impl AccountBuilder {
    /// Its email, in place of `{alias}@example.com`.
    pub fn email(mut self, email: &str) -> Self {
        email.clone_into(&mut self.0.email);
        self
    }

    /// The account in use.
    pub fn active(mut self) -> Self {
        self.0.active = true;
        self
    }

    /// Taken out of rotation.
    pub fn disabled(mut self) -> Self {
        self.0.disabled = true;
        self
    }

    /// With the last poll finding `status`.
    pub fn status(mut self, status: protocol::AccountUsageStatus) -> Self {
        self.0.status = status;
        self
    }

    /// With its five-hour window at `pct`.
    pub fn five_hour(mut self, pct: f64) -> Self {
        if let Some(window) = &mut self.0.five_hour {
            window.pct = pct;
        }
        self
    }

    /// With its seven-day window at `pct`.
    pub fn seven_day(mut self, pct: f64) -> Self {
        if let Some(window) = &mut self.0.seven_day {
            window.pct = pct;
        }
        self
    }

    /// With a per-model limit of `pct` for `model`, no reset time.
    pub fn model_limit(mut self, model: &str, pct: f64) -> Self {
        self.0.model_limits.push(protocol::AccountModelLimit {
            model: model.to_owned(),
            pct,
            resets_at: None,
        });
        self
    }

    /// With `extra` as its extra (paid) usage.
    pub fn extra_usage(mut self, extra: protocol::AccountExtraUsage) -> Self {
        self.0.extra_usage = Some(extra);
        self
    }

    /// With `prepaid` as its prepaid credit balance.
    pub fn prepaid(mut self, prepaid: protocol::AccountPrepaid) -> Self {
        self.0.prepaid = Some(prepaid);
        self
    }

    /// Allowing, or not, the auto-switch to spend its prepaid credits.
    pub fn may_spend_credits(mut self, allowed: bool) -> Self {
        self.0.may_spend_credits = allowed;
        self
    }

    /// With its usage fetched `minutes` ago.
    pub fn fetched_minutes_ago(mut self, minutes: i64) -> Self {
        self.0.fetched_at = Some(Utc::now() - chrono::Duration::minutes(minutes));
        self
    }

    pub fn build(self) -> protocol::AccountSnapshot {
        self.0
    }
}

/// An auto-switch state: on at 90 %, paused for `paused` when it is set.
pub fn auto_switch(paused: Option<&str>) -> protocol::AutoSwitchState {
    protocol::AutoSwitchState {
        enabled: true,
        threshold_pct: 90.0,
        hysteresis_pct: 5.0,
        cooldown_secs: 300,
        strategy: protocol::AutoSwitchStrategy::Best,
        rate_window_minutes: None,
        paused_reason: paused.map(str::to_owned),
        warm_up_done: true,
        last_decision: None,
        fleet_verdict: None,
        continue_across_accounts: Some(false),
    }
}

/// The `Accounts` reply to the request `request_id`.
pub fn accounts_reply(
    accounts: Vec<protocol::AccountSnapshot>,
    auto: Option<protocol::AutoSwitchState>,
    request_id: &str,
) -> DaemonMessage {
    DaemonMessage::Accounts {
        accounts,
        auto,
        request_id: Some(request_id.to_owned()),
    }
}

/// The `AccountsUpdated` broadcast of `accounts`, with no auto-switch state.
pub fn accounts_updated(accounts: Vec<protocol::AccountSnapshot>) -> DaemonMessage {
    DaemonMessage::AccountsUpdated {
        accounts,
        auto: None,
    }
}

/// A gate slot `index` in `state`, with no claim.
fn gate_slot(index: u32, state: protocol::GateSlotState) -> protocol::GateSlot {
    protocol::GateSlot {
        index,
        name: format!("gate-slot-{index}"),
        state,
        claim: None,
        stale: None,
        processes: 0,
        last_line: None,
        critical: false,
        extra: Some(false),
    }
}

/// A `GateState` fixture for `machine`: a heavy pool of 3 with a busy, a
/// held and a free slot, and a light pool of 2 with a busy and a free slot,
/// so 3 slots are busy or held.
pub fn gate_state(machine: &str) -> protocol::GateState {
    use protocol::{GateClaim, GatePool, GateSlotKind, GateSlotState};
    let busy = |index| protocol::GateSlot {
        claim: Some(GateClaim {
            pid: Some(4100 + index),
            started: Some(Utc::now()),
            cwd: Some(r"X:\dev\repo".to_owned()),
            command: Some("cargo nextest run".to_owned()),
            log: None,
            timeout_seconds: None,
            command_key: None,
            repo: None,
            reason: None,
            expected: None,
        }),
        ..gate_slot(index, GateSlotState::Busy)
    };
    let pool = |kind, count, slots| GatePool {
        kind,
        count,
        default: count,
        set: None,
        problem: None,
        slots,
        waiting: Vec::new(),
    };
    protocol::GateState {
        now: Some(Utc::now()),
        machine: machine.to_owned(),
        processors: 16,
        critical: None,
        queue: Vec::new(),
        pools: vec![
            pool(
                GateSlotKind::Heavy,
                3,
                vec![
                    busy(0),
                    gate_slot(1, GateSlotState::Held),
                    gate_slot(2, GateSlotState::Free),
                ],
            ),
            pool(
                GateSlotKind::Light,
                2,
                vec![busy(0), gate_slot(1, GateSlotState::Free)],
            ),
        ],
        remote: None,
        builders: Vec::new(),
        covered: Vec::new(),
    }
}

/// A fuller `GateState` for `machine`: a heavy pool of 4 with a busy slot
/// (`C:\tools\cargo.exe nextest run` in `X:\dev\repo.wt\rt-7`, held five
/// minutes, logging to `log`), a held slot, a free slot with pid 4040's
/// stale claim and a free slot, and one gate (`cargo clippy` in
/// `X:\dev\other`) waiting two minutes; a light pool of 2 with a busy slot
/// that has no log and a free slot; a critical gate waiting; one queue
/// ticket; and a remote pool with a busy slot. 3 local slots are busy or
/// held, of 6.
pub fn gate_state_full(machine: &str, log: &Path) -> protocol::GateState {
    use protocol::{
        GateClaim, GateCriticalState, GateQueueTicket, GateRemotePool, GateSlotKind, GateSlotState,
        GateWaiting,
    };
    let mut state = gate_state(machine);
    let now = Utc::now();
    let claim = |pid, command: &str, cwd: &str, log: Option<String>| GateClaim {
        pid: Some(pid),
        started: Some(now - chrono::Duration::minutes(5)),
        cwd: Some(cwd.to_owned()),
        command: Some(command.to_owned()),
        log,
        timeout_seconds: Some(600.0),
        command_key: None,
        repo: None,
        reason: None,
        expected: None,
    };
    let heavy = &mut state.pools[0];
    heavy.count = 4;
    heavy.slots = vec![
        protocol::GateSlot {
            claim: Some(claim(
                4100,
                r"C:\tools\cargo.exe nextest run",
                r"X:\dev\repo.wt\rt-7",
                Some(log.display().to_string()),
            )),
            processes: 3,
            last_line: Some("Compiling foo".to_owned()),
            ..gate_slot(0, GateSlotState::Busy)
        },
        gate_slot(1, GateSlotState::Held),
        protocol::GateSlot {
            stale: Some(claim(4040, "cargo build", r"X:\dev\repo", None)),
            ..gate_slot(2, GateSlotState::Free)
        },
        gate_slot(3, GateSlotState::Free),
    ];
    heavy.waiting = vec![GateWaiting {
        pid: 4200,
        since: Some(now - chrono::Duration::minutes(2)),
        cwd: Some(r"X:\dev\other".to_owned()),
        command_line: "cargo clippy".to_owned(),
        command_key: None,
        repo: None,
    }];
    state.pools[1].slots[0].claim = Some(claim(4101, "cargo fmt", r"X:\dev\repo", None));
    state.critical = Some(GateCriticalState {
        holder: None,
        waiting: vec![GateWaiting {
            pid: 4300,
            since: Some(now - chrono::Duration::minutes(1)),
            cwd: Some(r"X:\dev\repo".to_owned()),
            command_line: "pwsh tools/release.ps1".to_owned(),
            command_key: None,
            repo: None,
        }],
    });
    state.queue = vec![GateQueueTicket {
        kind: "heavy".to_owned(),
        holds: false,
        remote: false,
        pool: None,
        pinned: false,
        pid: 4200,
        arrived: Some(now - chrono::Duration::minutes(2)),
        age_seconds: 120.0,
        cwd: Some(r"X:\dev\other".to_owned()),
        command_line: Some("cargo clippy".to_owned()),
        reason: None,
        expected: None,
        command_key: None,
        repo: None,
        also_pools: Vec::new(),
    }];
    state.remote = Some(GateRemotePool {
        count: 1,
        problem: None,
        name: None,
        slots: vec![protocol::GateSlot {
            claim: Some(claim(4400, "cargo test", r"X:\dev\repo", None)),
            ..gate_slot(0, GateSlotState::Busy)
        }],
        hold: None,
        held_back: Vec::new(),
        own_slots: None,
    });
    debug_assert_eq!(state.pools[1].kind, GateSlotKind::Light);
    state
}

/// The `GateState` push of `state`; `None` says the host has no gate state.
pub fn gate_state_msg(state: Option<protocol::GateState>) -> DaemonMessage {
    DaemonMessage::GateState {
        state: state.map(Box::new),
    }
}

/// The `Perf` push of a machine at `cpu` percent with `used` of `total`
/// bytes of memory in use.
pub fn perf_msg(cpu: Option<f32>, used: u64, total: u64) -> DaemonMessage {
    DaemonMessage::Perf {
        sample: protocol::PerfSample {
            at: Utc::now(),
            interval_ms: 2000,
            machine: protocol::MachineSample {
                cpu_percent: cpu,
                mem_used_bytes: used,
                mem_total_bytes: total,
            },
        },
    }
}

/// A finished gate run of `pid`: `command` in `repo` on heavy slot
/// `slot`, in `state`, which held its slot 108 s and ended `ago` minutes
/// before now.
pub fn gate_history_run(
    pid: u32,
    command: &str,
    repo: &str,
    slot: u32,
    state: protocol::GateRunState,
    ago: i64,
) -> protocol::GateHistoryRun {
    let end = Utc::now() - chrono::Duration::minutes(ago);
    let started = end - chrono::Duration::seconds(108);
    protocol::GateHistoryRun {
        command: command.to_owned(),
        cwd: Some(format!(r"X:\dev\{repo}")),
        repo: Some(repo.to_owned()),
        kind: "heavy".to_owned(),
        slot: Some(slot),
        remote: false,
        host: None,
        fallback: None,
        reason: None,
        pid,
        process_start: Some(started - chrono::Duration::seconds(5)),
        parent_pid: None,
        state,
        running: false,
        queued: Some(started - chrono::Duration::seconds(5)),
        started: Some(started),
        waited_seconds: Some(5.0),
        held_seconds: Some(108.0),
        status: match state {
            protocol::GateRunState::Ok => Some(0),
            protocol::GateRunState::Failed => Some(1),
            _ => None,
        },
        verdict: None,
        wall_seconds: None,
        adjusted_seconds: None,
        abandoned: Vec::new(),
        remote_take: None,
        cold: None,
        critical_pid: None,
        log: None,
        log_overwritten: false,
        not_routed: None,
        fell_back: Vec::new(),
    }
}

/// A gate history's recent runs, newest first in the window: an ok
/// `cargo nextest run --workspace` in rustling-tulip 10 minutes ago, a
/// failed `dotnet test` (exit 1) in yaat on heavy slot 1 20 minutes ago, a
/// remote `cargo build` in claude-config that fell back (`full`) 30
/// minutes ago, and an ok run 3 hours ago, outside the window.
pub fn gate_history_runs() -> Vec<protocol::GateHistoryRun> {
    use protocol::GateRunState;
    let mut fell_back = gate_history_run(
        5003,
        "cargo build",
        "claude-config",
        0,
        GateRunState::Ok,
        30,
    );
    fell_back.fallback = Some("full".to_owned());
    vec![
        gate_history_run(
            5001,
            "cargo nextest run --workspace",
            "rustling-tulip",
            0,
            GateRunState::Ok,
            10,
        ),
        gate_history_run(5002, "dotnet test", "yaat", 1, GateRunState::Failed, 20),
        fell_back,
        gate_history_run(
            5004,
            "cargo fmt",
            "rustling-tulip",
            0,
            GateRunState::Ok,
            180,
        ),
    ]
}

/// Five seven-day summary rows, `cmd-0` to `cmd-4`, `cmd-n` counting
/// `10 + n` runs with a p90 of 108 s.
pub fn gate_history_summary() -> Vec<protocol::GateCommandSummary> {
    (0..5)
        .map(|n| protocol::GateCommandSummary {
            command: format!("cmd-{n}"),
            repo: Some("rustling-tulip".to_owned()),
            remote: false,
            count: 10 + n,
            p50_seconds: 60.0,
            p90_seconds: 108.0,
            max_seconds: 200.0,
        })
        .collect()
}

/// The `GateHistory` reply to `request_id`.
pub fn gate_history_msg(
    request_id: Option<String>,
    runs: Vec<protocol::GateHistoryRun>,
    open: Vec<protocol::GateHistoryRun>,
    summary: Vec<protocol::GateCommandSummary>,
) -> DaemonMessage {
    DaemonMessage::GateHistory {
        request_id,
        runs,
        open,
        summary,
    }
}

/// A `SummarizerStatus` fixture: summaries on, provider `p1` with a stored
/// key, nothing spent and the cap not reached.
pub fn summarizer_status() -> SummarizerStatusBuilder {
    SummarizerStatusBuilder {
        enabled: true,
        provider: "p1".to_owned(),
        providers: Vec::new(),
        key: KeyState::Stored,
        key_source: SummarizerKeySource::Stored,
        spend: 0.0,
        cap_reached: false,
    }
}

/// The [`DaemonMessage::SummarizerStatus`] a spec words.
pub struct SummarizerStatusBuilder {
    enabled: bool,
    provider: String,
    providers: Vec<protocol::SummarizerProvider>,
    key: KeyState,
    key_source: SummarizerKeySource,
    spend: f64,
    cap_reached: bool,
}

impl SummarizerStatusBuilder {
    /// Offering provider `id`, labelled `name`, needing a key or not, with
    /// `privacy` as its line.
    pub fn offers(mut self, id: &str, name: &str, needs_key: bool, privacy: &str) -> Self {
        self.providers.push(protocol::SummarizerProvider {
            id: id.to_owned(),
            name: name.to_owned(),
            needs_key,
            privacy: privacy.to_owned(),
        });
        self
    }

    /// With provider `id` chosen; [`Self::key`] then names its key.
    pub fn chosen(mut self, id: &str) -> Self {
        id.clone_into(&mut self.provider);
        self
    }

    /// With the key read from environment variable `variable`.
    pub fn env(mut self, variable: &str) -> Self {
        self.key_source = SummarizerKeySource::Env {
            variable: variable.to_owned(),
        };
        self
    }

    /// With `usd` spent today.
    pub fn spent(mut self, usd: f64) -> Self {
        self.spend = usd;
        self
    }

    /// With summaries turned on or off.
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }

    /// With provider `p1`'s key in `state`.
    pub fn key(mut self, state: KeyState) -> Self {
        self.key = state;
        self
    }

    /// With the day's spending cap reached or not.
    pub fn cap_reached(mut self, reached: bool) -> Self {
        self.cap_reached = reached;
        self
    }

    pub fn build(self) -> DaemonMessage {
        let provider = self.provider;
        DaemonMessage::SummarizerStatus {
            settings: SummarizerSettings {
                enabled: self.enabled,
                provider: provider.clone(),
                key_source: self.key_source,
                daily_cap_usd: 1.0,
            },
            providers: self.providers,
            keys: vec![SummarizerKey {
                provider,
                state: self.key,
            }],
            spend_today_usd: self.spend,
            cap_reached: self.cap_reached,
        }
    }
}

/// A history fixture: a Claude session in repo `r1` that the daemon lost
/// ten minutes ago, with one conversation to resume.
pub struct HistoryItemBuilder(Value);

pub fn history_item(id: &str) -> HistoryItemBuilder {
    let ended = chrono::Utc::now() - chrono::Duration::minutes(10);
    HistoryItemBuilder(json!({
        "entry": {
            "session_id": id, "label": format!("label-{id}"), "kind": "single",
            "mode": "interactive", "agent": "claude",
            "spawn_config": {
                "target": {
                    "kind": "single", "repo_id": "r1", "branch_name": "main", "base_branch": null,
                    "use_worktree": false, "worktree_reuse": "reuse"
                },
                "mode": "interactive", "dangerously_skip_permissions": false,
                "agent": { "agent": "claude", "options": { "permission_mode": null } }, "extra_env": []
            },
            "members": [{"repo_id": "r1", "repo_name": "r1", "branch": "main", "worktree_path": "D:\\r1"}],
            "workspace_id": null, "primary_cwd": "D:\\r1", "current_cwd": null,
            "program_name": "claude", "started_at": null, "ended_at": ended,
            "end": {"type": "tracer_lost"}, "conversation_id": null, "source": "record",
            "recovered_at": null
        },
        "candidates": [{"id": format!("c-{id}"), "last_active": ended, "title": format!("Chat {id}")}],
        "folder_is_git_repo": true, "folder_repo_id": null
    }))
}

impl HistoryItemBuilder {
    fn entry(mut self, key: &str, value: Value) -> Self {
        self.0["entry"][key] = value;
        self
    }

    /// Ended how `end` says (a `SessionEnd` in its wire form).
    pub fn end(self, end: Value) -> Self {
        self.entry("end", end)
    }

    /// Stopped by the user.
    pub fn stopped(self) -> Self {
        self.end(json!({"type": "stopped_by_user"}))
    }

    /// Run by the `agent` CLI: `"claude"`.
    pub fn agent(self, agent: &str) -> Self {
        self.entry("agent", json!(agent))
    }

    /// The daemon says whether a shell can resume the entry's conversation.
    pub fn shell_resume(mut self, can: bool) -> Self {
        self.0["shell_resume"] = json!(can);
        self
    }

    /// Ended `minutes` ago.
    pub fn ended_minutes_ago(self, minutes: i64) -> Self {
        let at = chrono::Utc::now() - chrono::Duration::minutes(minutes);
        self.entry("ended_at", json!(at))
    }

    /// Already recovered.
    pub fn recovered(self) -> Self {
        let at = chrono::Utc::now() - chrono::Duration::minutes(1);
        self.entry("recovered_at", json!(at))
    }

    /// Conversations `ids`, the first the newest.
    pub fn candidates(mut self, ids: &[&str]) -> Self {
        let candidates: Vec<Value> = (11_i64..)
            .zip(ids)
            .map(|(age, id)| {
                let at = chrono::Utc::now() - chrono::Duration::minutes(age);
                json!({"id": id, "last_active": at, "title": format!("Chat {id}")})
            })
            .collect();
        self.0["candidates"] = Value::Array(candidates);
        self
    }

    /// Known only by its folder `cwd`: no spawn config, no repo member.
    /// `repo_id` is the registered repo at that folder, if any.
    pub fn folder_only(mut self, cwd: &str, git: bool, repo_id: Option<&str>) -> Self {
        self.0["folder_is_git_repo"] = json!(git);
        self.0["folder_repo_id"] = json!(repo_id);
        self.entry("spawn_config", Value::Null)
            .entry("members", json!([]))
            .entry("primary_cwd", json!(cwd))
    }

    /// A plain shell in `cwd` with no conversation.
    pub fn shell(mut self, cwd: &str) -> Self {
        self.0["candidates"] = json!([]);
        self.0["folder_is_git_repo"] = json!(false);
        self.entry("mode", json!("plain_shell"))
            .entry("members", json!([]))
            .entry("primary_cwd", json!(cwd))
    }

    pub fn build(self) -> protocol::SessionHistoryItem {
        serde_json::from_value(self.0).expect("history item fixture")
    }
}

pub fn repo(id: &str, path: &str) -> RepoEntry {
    serde_json::from_value(json!({ "id": id, "name": id, "path": path })).expect("repo fixture")
}

/// `repo(id, path)` as a folder that is not a git repository.
pub fn plain_repo(id: &str, path: &str) -> RepoEntry {
    RepoEntry {
        is_git: false,
        ..repo(id, path)
    }
}

pub fn workspace(id: &str, members: &[&str]) -> WorkspaceEntry {
    serde_json::from_value(json!({ "id": id, "name": id, "member_repo_ids": members }))
        .expect("workspace fixture")
}

/// A dispatch run fixture: a working run titled `title <run_id>` in
/// `C:\elsewhere\wt`, with no main checkout.
pub struct DispatchRunBuilder(Value);

pub fn dispatch_run(run_id: &str) -> DispatchRunBuilder {
    DispatchRunBuilder(json!({
        "run_id": run_id,
        "title": format!("title {run_id}"),
        "backend": "backend-x",
        "worktree": "C:\\elsewhere\\wt",
        "run_dir": format!("C:\\runs\\{run_id}"),
        "started_at": "2026-01-01T00:00:00Z",
        "status": "working",
    }))
}

impl DispatchRunBuilder {
    /// The folder the run works in.
    pub fn worktree(mut self, path: &str) -> Self {
        self.0["worktree"] = json!(path);
        self
    }

    /// The worktree's main checkout, which places the run.
    pub fn main_checkout(mut self, path: &str) -> Self {
        self.0["main_checkout"] = json!(path);
        self
    }

    /// The run's status.
    pub fn status(mut self, status: protocol::DispatchRunStatus) -> Self {
        self.0["status"] = json!(status);
        self
    }

    /// The conversation id of the session that dispatched the run.
    pub fn session_id(mut self, id: &str) -> Self {
        self.0["session_id"] = json!(id);
        self
    }

    /// The run's tier.
    pub fn tier(mut self, tier: u8) -> Self {
        self.0["tier"] = json!(tier);
        self
    }

    /// The run's cost in dollars and its input and output tokens.
    pub fn metrics(mut self, cost_usd: f64, input: u64, output: u64) -> Self {
        self.0["metrics"] = json!({
            "input_tokens": input,
            "output_tokens": output,
            "cost_usd": cost_usd,
        });
        self
    }

    /// The run's recent actions, oldest first.
    pub fn actions(mut self, actions: &[&str]) -> Self {
        self.0["recent_actions"] = json!(actions);
        self
    }

    pub fn build(self) -> protocol::DispatchRunSnapshot {
        serde_json::from_value(self.0).expect("dispatch run fixture")
    }
}

/// A subagent fixture for [`SessionBuilder::subagents`]: a running
/// depth-1 subagent described as `task <agent_id>`.
pub fn subagent(agent_id: &str) -> Value {
    json!({
        "agent_id": agent_id,
        "depth": 1,
        "description": format!("task {agent_id}"),
        "state": "running",
    })
}

/// A subagent fixture for [`SessionBuilder::subagents`], as [`subagent`]
/// with its agent type, model and state (`running`, `finished`, …); an
/// empty `agent_type` or `model` is left out.
pub fn subagent_with(agent_id: &str, agent_type: &str, model: &str, state: &str) -> Value {
    let mut value = subagent(agent_id);
    value["state"] = json!(state);
    if !agent_type.is_empty() {
        value["agent_type"] = json!(agent_type);
    }
    if !model.is_empty() {
        value["model"] = json!(model);
    }
    value
}

pub fn pane(id: &str, session: Option<&str>) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: session.map(str::to_owned),
        host: None,
        follow: None,
    }
}

/// A pane following dispatch run `run_id`, showing no session.
pub fn follow_pane(id: &str, run_id: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: None,
        host: None,
        follow: Some(PaneFollow::DispatchRun {
            run_id: run_id.to_owned(),
        }),
    }
}

/// A pane following subagent `agent_id` of session `session_id`, showing
/// no session.
pub fn follow_subagent_pane(id: &str, session_id: &str, agent_id: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: None,
        host: None,
        follow: Some(PaneFollow::Subagent {
            session_id: session_id.to_owned(),
            agent_id: agent_id.to_owned(),
        }),
    }
}

/// A pane following the subagent `agent_id` of dispatch run `run_id`,
/// showing no session.
pub fn follow_run_subagent_pane(id: &str, run_id: &str, agent_id: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: None,
        host: None,
        follow: Some(PaneFollow::RunSubagent {
            run_id: run_id.to_owned(),
            agent_id: agent_id.to_owned(),
        }),
    }
}

pub fn split(direction: SplitDirection, first: GridNode, second: GridNode) -> GridNode {
    GridNode::Split {
        direction,
        ratio: 0.5,
        first: Box::new(first),
        second: Box::new(second),
    }
}

pub fn tab(id: &str, grid: &GridNode) -> TabEntry {
    serde_json::from_value(json!({
        "id": id,
        "name": id,
        "content": { "kind": "grid", "grid": grid },
        "created_at": "2026-01-01T00:00:00Z",
    }))
    .expect("tab fixture")
}

/// The tailnet host the mixed-host specs connect beside This PC.
pub const REMOTE: &str = "box.tail1234.ts.net";

/// A pane showing `session` of [`REMOTE`].
pub fn remote_pane(id: &str, session: &str) -> GridNode {
    GridNode::Pane {
        pane_id: id.to_owned(),
        session_id: Some(session.to_owned()),
        host: Some(REMOTE.to_owned()),
        follow: None,
    }
}

/// This PC lists `a1`; [`REMOTE`] lists `b1` and `b2`. Tab `t1` splits
/// `a1` (pane `p1`) beside `b1` (pane `p2`); tab `t2` holds `b2` alone
/// (pane `p3`).
pub fn mixed_tabs<'a>(cx: &'a mut TestAppContext, dir: &TestDir) -> Harness<'a> {
    let mut fixture = Fixture::single(session("a1").build());
    fixture.tabs = vec![
        tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("a1")),
                remote_pane("p2", "b1"),
            ),
        ),
        tab("t2", &remote_pane("p3", "b2")),
    ];
    let mut h = Harness::with(cx, dir, &fixture);
    let mut host = h.host(&Target::tailnet(REMOTE, None));
    host.connect();
    host.send(DaemonMessage::Sessions {
        sessions: vec![session("b1").build(), session("b2").build()],
    });
    h.sent();
    h
}

/// Writes `ui` as the `native-ui.json` the window opens over.
pub fn seed_ui(dir: &TestDir, ui: &Value) {
    std::fs::write(dir.path().join("native-ui.json"), ui.to_string())
        .expect("write native-ui.json");
}

/// The `native-ui.json` the window last saved.
pub fn saved_ui(dir: &TestDir) -> Value {
    let text = std::fs::read_to_string(dir.path().join("native-ui.json")).expect("a saved layout");
    serde_json::from_str(&text).expect("native-ui.json is JSON")
}

/// Switches pane `pane_id`, which follows a dispatch run or a subagent, to
/// draw its transcript as a log, as its header's Log segment does.
pub fn show_log(h: &mut Harness<'_>, pane_id: &str) {
    let root = h.root.clone();
    h.cx.update(|_, cx| {
        root.update(cx, |root, cx| {
            root.set_pane_transcript_view(pane_id, TranscriptView::Log, cx);
        });
    });
    h.cx.run_until_parked_with_frame();
}

/// The saved host [`REMOTE`] as launch dials it.
pub fn saved_remote() -> Target {
    Target::tailnet(REMOTE, Some(8787))
}

/// This PC lists `a1`; tab `t1` splits it (pane `p1`) beside [`REMOTE`]'s
/// `b1` (pane `p2`), and tab `t2` holds [`REMOTE`]'s `b2` (pane `p3`).
pub fn two_tab_fixture() -> Fixture {
    Fixture {
        sessions: vec![session("a1").build()],
        tabs: two_tabs(),
        ..Fixture::default()
    }
}

/// The tabs of [`two_tab_fixture`].
pub fn two_tabs() -> Vec<TabEntry> {
    vec![
        tab(
            "t1",
            &split(
                SplitDirection::Horizontal,
                pane("p1", Some("a1")),
                remote_pane("p2", "b1"),
            ),
        ),
        tab("t2", &remote_pane("p3", "b2")),
    ]
}

/// [`REMOTE`] saved and connected beside This PC over `fixture`, listing
/// `remote_sessions`; nothing sent is left unread on either host.
pub fn saved_remote_over<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    fixture: &Fixture,
    remote_sessions: &[&str],
) -> Harness<'a> {
    seed_ui(
        dir,
        &json!({ "saved_hosts": [{ "name": REMOTE, "port": 8787 }] }),
    );
    let mut h = Harness::with(cx, dir, fixture);
    h.host(&saved_remote()).connect();
    remote_lists(&mut h, remote_sessions);
    h.sent();
    h.host(&saved_remote()).sent();
    h
}

/// [`REMOTE`]'s daemon lists `ids`.
pub fn remote_lists(h: &mut Harness<'_>, ids: &[&str]) {
    h.host(&saved_remote()).send(DaemonMessage::Sessions {
        sessions: ids.iter().map(|id| session(id).build()).collect(),
    });
}

/// This PC lists `a1`; tab `t1` splits it (pane `p1`) beside [`REMOTE`]'s
/// `remote` (pane `p2`). [`REMOTE`] is saved and connected, listing the
/// repos `repos` (each at `C:/repos/<id>`). `native-ui.json` holds `ui`
/// with [`REMOTE`] put first in its `saved_hosts`, so a host `ui` saves is
/// dialled too, after it; both sessions' scrollback is answered, `p2` is
/// focused, and nothing sent is left unread on This PC or [`REMOTE`].
pub fn remote_in_pane<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    ui: &Value,
    repos: &[&str],
    remote: SessionSnapshot,
) -> Harness<'a> {
    remote_in_pane_with_features(cx, dir, ui, repos, remote, &[])
}

/// [`remote_in_pane`], [`REMOTE`]'s daemon listing `features` beside
/// [`daemon_features`].
pub fn remote_in_pane_with_features<'a>(
    cx: &'a mut TestAppContext,
    dir: &TestDir,
    ui: &Value,
    repos: &[&str],
    remote: SessionSnapshot,
    features: &[&str],
) -> Harness<'a> {
    let mut hosts = vec![json!({ "name": REMOTE, "port": 8787 })];
    if let Some(more) = ui.get("saved_hosts").and_then(Value::as_array) {
        hosts.extend(more.iter().cloned());
    }
    let mut seeded = ui.clone();
    seeded["saved_hosts"] = Value::Array(hosts);
    seed_ui(dir, &seeded);
    let id = remote.id.clone();
    let grid = split(
        SplitDirection::Horizontal,
        pane("p1", Some("a1")),
        remote_pane("p2", &id),
    );
    let fixture = Fixture {
        sessions: vec![session("a1").build()],
        tabs: vec![tab("t1", &grid)],
        ..Fixture::default()
    };
    let mut h = Harness::with(cx, dir, &fixture);
    h.answer_scrollback("a1", b"");
    let mut host = h.host(&saved_remote());
    host.connect_with_features(features);
    host.send(DaemonMessage::Repos {
        repos: repos
            .iter()
            .map(|id| repo(id, &format!("C:/repos/{id}")))
            .collect(),
    });
    host.send(DaemonMessage::Sessions {
        sessions: vec![remote],
    });
    host.answer_scrollback(&id, b"");
    // The window starts inactive and gets no focus events until it is
    // activated; a frame lets the activation land.
    h.cx.update(|window, _| window.activate_window());
    let at = h.cell_center("p2", 0, 0);
    h.click(at, Modifiers::none());
    assert_eq!(
        h.root(|root, _| root.focused_pane()).as_deref(),
        Some("p2"),
        "the click focuses the remote pane"
    );
    h.sent();
    h.host(&saved_remote()).sent();
    h
}

/// What the fake daemon holds at connect.
#[derive(Default)]
pub struct Fixture {
    pub repos: Vec<RepoEntry>,
    pub workspaces: Vec<WorkspaceEntry>,
    pub sessions: Vec<SessionSnapshot>,
    pub tabs: Vec<TabEntry>,
}

impl Fixture {
    /// `session` alone, in pane `p1` of tab `t1`.
    pub fn single(session: SessionSnapshot) -> Self {
        let grid = pane("p1", Some(&session.id));
        Self {
            sessions: vec![session],
            tabs: vec![tab("t1", &grid)],
            ..Self::default()
        }
    }
}

/// The root view on a test window, connected to a fake daemon.
pub struct Harness<'a> {
    pub cx: VisualTestContext,
    /// The spec's context, held for as long as the harness.
    app: PhantomData<&'a mut TestAppContext>,
    pub root: Entity<RootView>,
    events: UnboundedSender<NetEvent>,
    commands: UnboundedReceiver<NetCommand>,
    /// Every target the window opened a connection to, in order.
    opened: Rc<RefCell<Vec<Target>>>,
    clock: TestClock,
    answered: HashSet<String>,
    outbox: Outbox,
    /// How many times the view asked the app to quit.
    quits: Rc<Cell<usize>>,
    /// What the terminals' Ctrl+clicks opened.
    opener: Arc<OpenRecorder>,
    /// The notifications attention events showed.
    notifier: Arc<NotifyRecorder>,
    /// Where the client placed its own toast windows.
    placer: Arc<PlaceRecorder>,
    /// The sounds the client played.
    sounder: Arc<SoundRecorder>,
    /// What the main window's taskbar badge was set to.
    badge: Rc<BadgeRecorder>,
    /// What the folder picker answers, and how often it was asked.
    picker: Rc<PickRecorder>,
    /// The login launch the Remote access page reads and switches.
    autostart: Arc<AutostartRecorder>,
    /// The device tokens the client holds per tailnet host.
    tokens: Arc<MemoryTokens>,
    /// The updater the client checks, installs and reads back through.
    updater: Arc<UpdaterRecorder>,
    /// The fake-daemon ends of every host the window opened after This PC.
    extra_hosts: ExtraHosts,
    /// The windows the client is told are minimized.
    minimized: Rc<MinimizedWindows>,
}

/// The windows a spec says are minimized, as gpui's test windows cannot be
/// asked.
#[derive(Default)]
pub struct MinimizedWindows(RefCell<HashSet<WindowId>>);

impl MinimizedWindows {
    /// The client's question, answered from `windows`.
    fn query(windows: &Rc<Self>) -> MinimizedQuery {
        let windows = Rc::clone(windows);
        Rc::new(move |window| {
            let id = window.window_handle().window_id();
            windows.0.borrow().contains(&id)
        })
    }
}

/// A folder picker that answers with the folder a spec set, as the test
/// platform cannot prompt, and records the folder each ask opened at.
#[derive(Default)]
pub struct PickRecorder {
    next: std::cell::RefCell<Option<PathBuf>>,
    next_file: std::cell::RefCell<Option<PathBuf>>,
    asks: Cell<usize>,
    file_asks: Cell<usize>,
    starts: std::cell::RefCell<Vec<Option<PathBuf>>>,
    file_starts: std::cell::RefCell<Vec<Option<PathBuf>>>,
    file_filters: std::cell::RefCell<Vec<FileFilter>>,
    next_save: std::cell::RefCell<Option<PathBuf>>,
    saves: std::cell::RefCell<Vec<SaveAsk>>,
    /// While set, a folder ask waits for [`Harness::release_picked_folder`].
    hold: Cell<bool>,
    held: std::cell::RefCell<Option<futures::channel::oneshot::Sender<Option<PathBuf>>>>,
}

impl PickRecorder {
    fn picker(recorder: &Rc<Self>) -> FolderPicker {
        let recorder = Rc::clone(recorder);
        Rc::new(move |_: &mut App, start: Option<PathBuf>| {
            recorder.asks.set(recorder.asks.get() + 1);
            recorder.starts.borrow_mut().push(start);
            if recorder.hold.get() {
                let (answer, answered) = futures::channel::oneshot::channel();
                *recorder.held.borrow_mut() = Some(answer);
                return Box::pin(async move { answered.await.ok().flatten() });
            }
            let picked = recorder.next.borrow().clone();
            Box::pin(async move { picked })
        })
    }

    fn file_picker(recorder: &Rc<Self>) -> FilePicker {
        let recorder = Rc::clone(recorder);
        Rc::new(
            move |_: &mut App, start: Option<PathBuf>, filter: FileFilter| {
                recorder.file_asks.set(recorder.file_asks.get() + 1);
                recorder.file_starts.borrow_mut().push(start);
                recorder.file_filters.borrow_mut().push(filter);
                let picked = recorder.next_file.borrow().clone();
                Box::pin(async move { picked })
            },
        )
    }

    fn save_picker(recorder: &Rc<Self>) -> SavePicker {
        let recorder = Rc::clone(recorder);
        Rc::new(
            move |_: &mut App, dir: Option<PathBuf>, suggested: String, filter: FileFilter| {
                recorder.saves.borrow_mut().push(SaveAsk {
                    dir,
                    suggested,
                    filter,
                });
                let picked = recorder.next_save.borrow().clone();
                Box::pin(async move { Ok(picked) })
            },
        )
    }
}

/// One ask of the save picker: the folder it opened at, the file name it
/// suggested and the types it offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveAsk {
    pub dir: Option<PathBuf>,
    pub suggested: String,
    pub filter: FileFilter,
}

/// What a Ctrl+click on a terminal link opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Url(String),
    VsCode {
        path: PathBuf,
        line: u32,
        column: u32,
    },
    /// Folders opened as one multi-root VS Code workspace.
    VsCodeFolder(Vec<PathBuf>),
    /// A `.code-workspace` file opened in VS Code.
    VsCodeWorkspace(PathBuf),
    DefaultApp(PathBuf),
    /// A web page in the browser, at its `?query` and/or `#fragment`.
    Page {
        path: PathBuf,
        suffix: String,
    },
    /// Shown selected in its folder.
    Reveal(PathBuf),
    /// A Linear issue opened in the Linear desktop app, at its `linear://`
    /// address.
    LinearApp(String),
}

/// An opener that only records what it was asked to open, as the test
/// platform can open nothing, and reports the mapped network hosts a spec
/// set.
#[derive(Default)]
pub struct OpenRecorder {
    opened: Mutex<Vec<Opened>>,
    mapped_hosts: Mutex<Vec<String>>,
    /// Every VS Code job reports VS Code missing while this is set.
    vscode_missing: Mutex<bool>,
    /// Whether the Linear app's URL scheme is registered; not by default.
    linear_registered: Mutex<bool>,
    /// Every Linear app open fails while this is set.
    linear_missing: Mutex<bool>,
    /// The paths a spec marked gone; every other path exists.
    missing: Mutex<Vec<PathBuf>>,
    /// The repo every folder sits in, its top and its files; none until a
    /// spec sets one.
    repo: Mutex<Option<(PathBuf, Vec<String>)>>,
}

impl OpenRecorder {
    fn record(&self, opened: Opened) {
        self.opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(opened);
    }

    /// The failure a VS Code job reports, while a spec made VS Code missing.
    fn vscode_failure(&self) -> Option<OpenFailure> {
        (*self
            .vscode_missing
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
        .then_some(OpenFailure::VsCodeNotFound)
    }
}

impl Opener for OpenRecorder {
    fn url(&self, url: &str) -> Result<(), String> {
        self.record(Opened::Url(url.to_owned()));
        Ok(())
    }

    fn scheme_registered(&self, scheme: &str) -> bool {
        scheme == "linear"
            && *self
                .linear_registered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
    }

    fn linear_app(&self, url: &str) -> Result<(), String> {
        if *self
            .linear_missing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            return Err("the Linear app is not installed".to_owned());
        }
        self.record(Opened::LinearApp(url.to_owned()));
        Ok(())
    }

    fn vscode(&self, path: &Path, line: u32, column: u32) -> Result<(), OpenFailure> {
        if let Some(failure) = self.vscode_failure() {
            return Err(failure);
        }
        self.record(Opened::VsCode {
            path: path.to_path_buf(),
            line,
            column,
        });
        Ok(())
    }

    fn vscode_folder(&self, paths: &[PathBuf]) -> Result<(), OpenFailure> {
        if let Some(failure) = self.vscode_failure() {
            return Err(failure);
        }
        self.record(Opened::VsCodeFolder(paths.to_vec()));
        Ok(())
    }

    fn vscode_workspace(&self, path: &Path) -> Result<(), OpenFailure> {
        if let Some(failure) = self.vscode_failure() {
            return Err(failure);
        }
        self.record(Opened::VsCodeWorkspace(path.to_path_buf()));
        Ok(())
    }

    fn default_app(&self, path: &Path) -> Result<(), String> {
        self.record(Opened::DefaultApp(path.to_path_buf()));
        Ok(())
    }

    fn page(&self, path: &Path, suffix: &str) -> Result<(), String> {
        self.record(Opened::Page {
            path: path.to_path_buf(),
            suffix: suffix.to_owned(),
        });
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<(), String> {
        self.record(Opened::Reveal(path.to_path_buf()));
        Ok(())
    }

    fn mapped_unc_hosts(&self) -> Vec<String> {
        self.mapped_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// No type beyond the client's own list: the specs stay the same on
    /// every machine.
    fn is_dangerous_type(&self, _: &str) -> bool {
        false
    }

    /// A network path exists as it is, so a spec never reaches the network;
    /// any other is looked up on disk.
    fn existing(&self, reading: &Path) -> Option<Result<PathBuf, String>> {
        let text = reading.to_string_lossy();
        if text.starts_with(r"\\") || text.starts_with("//") {
            return Some(Ok(reading.to_path_buf()));
        }
        if !reading.exists() {
            return None;
        }
        Some(
            std::fs::canonicalize(reading)
                .map(|resolved| {
                    let text = resolved.to_string_lossy();
                    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
                })
                .map_err(|err| err.to_string()),
        )
    }

    /// Every path exists unless a spec marked it gone; the disk is never
    /// looked at, since the specs name paths no machine has.
    fn path_exists(&self, path: &Path) -> bool {
        !self
            .missing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|gone| gone == path)
    }

    /// Every path a spec has not marked gone is a file.
    fn is_file(&self, path: &Path) -> bool {
        self.path_exists(path)
    }

    fn repo_files(&self, _: &Path) -> Option<(PathBuf, Vec<String>)> {
        self.repo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// A notifier that only records the notifications it was asked to show, as
/// a spec must never show a real toast, and reports the Windows state a
/// spec set (on until set) and whether Do Not Disturb is on (off until set);
/// Windows holds toasts back while either says so. It records the pairing
/// toasts too, and keeps the last one's action sink, so a spec can press
/// its buttons itself. It reports OS toasts as available until a spec says
/// the platform has none.
pub struct NotifyRecorder {
    shown: Mutex<Vec<(String, String)>>,
    silent: Mutex<Vec<bool>>,
    launches: Mutex<Vec<Option<String>>>,
    pairing: Mutex<Vec<PairingToast>>,
    action: Mutex<Option<PairingActionSink>>,
    state: Mutex<NotifyState>,
    do_not_disturb: Mutex<bool>,
    os_toasts: Mutex<bool>,
}

impl Default for NotifyRecorder {
    fn default() -> Self {
        Self {
            shown: Mutex::new(Vec::new()),
            silent: Mutex::new(Vec::new()),
            launches: Mutex::new(Vec::new()),
            pairing: Mutex::new(Vec::new()),
            action: Mutex::new(None),
            state: Mutex::new(NotifyState::On),
            do_not_disturb: Mutex::new(false),
            os_toasts: Mutex::new(true),
        }
    }
}

impl NotifyRecorder {
    /// Every pairing toast the client raised, in order.
    #[must_use]
    pub fn pairing_toasts(&self) -> Vec<PairingToast> {
        self.pairing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The launch argument the notification at `index` carried, if it asked
    /// for one.
    #[must_use]
    pub fn launch(&self, index: usize) -> Option<String> {
        self.launches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(index)
            .cloned()
            .flatten()
    }

    /// Presses the last pairing toast: with a button's argument, or with
    /// `None` for a press on the toast body.
    pub fn activate(&self, arg: Option<&str>) {
        let action = PairingAction::from_activation(arg);
        let sink = self
            .action
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let (Some(sink), Some(action)) = (sink, action) {
            sink(action);
        }
    }
}

impl Notifier for NotifyRecorder {
    fn notify(&self, title: &str, body: &str, silent: bool, launch: Option<&str>) {
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((title.to_owned(), body.to_owned()));
        self.silent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(silent);
        self.launches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(launch.map(str::to_owned));
    }

    fn notify_pairing(&self, toast: &PairingToast, on_action: PairingActionSink) {
        self.pairing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(toast.clone());
        *self.action.lock().unwrap_or_else(PoisonError::into_inner) = Some(on_action);
    }

    fn state(&self) -> NotifyState {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn suppressed(&self) -> bool {
        self.state() == NotifyState::Blocked
            || *self
                .do_not_disturb
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
    }

    fn user_busy(&self) -> bool {
        *self
            .do_not_disturb
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn has_os_toasts(&self) -> bool {
        *self
            .os_toasts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// A placer over a 1920x1080 work area at 96 DPI that only records what it
/// was asked to place, as a spec's windows are the test platform's.
#[derive(Default)]
pub struct PlaceRecorder {
    shown: Mutex<Vec<PhysicalRect>>,
    restacked: Mutex<Vec<PhysicalRect>>,
}

impl ToastPlacer for PlaceRecorder {
    fn work_area(&self, _near: Option<usize>) -> Option<(WorkArea, u32)> {
        let area = WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1080.0,
        };
        Some((area, 96))
    }

    fn show(&self, _hwnd_address: Option<usize>, rect: PhysicalRect) -> bool {
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(rect);
        true
    }

    fn restack(&self, _hwnd_address: Option<usize>, rect: PhysicalRect) {
        self.restacked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(rect);
    }

    fn address_of(&self, _window: &gpui::Window) -> Option<usize> {
        None
    }
}

/// A sounder that only records where each clip it was asked to play came
/// from, as a spec must never make a sound.
#[derive(Default)]
pub struct SoundRecorder {
    played: Mutex<Vec<ClipSource>>,
}

impl Sounder for SoundRecorder {
    fn play(&self, clip: Clip) {
        self.played
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(clip.source);
    }

    fn drop_waiting(&self, _kind: NotifyKind) {}
}

/// A taskbar badge that records each overlay the client put on a window's
/// taskbar button, and the window, as a spec draws on no taskbar.
#[derive(Default)]
pub struct BadgeRecorder {
    shown: RefCell<Vec<(WindowId, Option<BadgeOverlay>)>>,
}

impl TaskbarBadge for BadgeRecorder {
    fn show(&self, window: &Window, overlay: Option<&BadgeOverlay>) -> bool {
        self.shown
            .borrow_mut()
            .push((window.window_handle().window_id(), overlay.cloned()));
        true
    }
}

/// How the recording updater answers an installer start.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InstallAnswer {
    Started,
    Fails(String),
    AlreadyRunning,
}

/// An updater that answers the checks, installer starts, the changelog and the
/// last result a spec set, and records each call; it reaches no feed and runs
/// nothing.
pub struct UpdaterRecorder {
    /// The release a check offers: its version and the installer file a
    /// `Ready` holds open.
    offer: Mutex<Option<(String, PathBuf)>>,
    /// The error a check fails with, before any offer.
    check_error: Mutex<Option<String>>,
    install: Mutex<InstallAnswer>,
    last_result: Mutex<Option<LastResult>>,
    /// The notes a check's `Ready` carries.
    notes: Mutex<String>,
    /// Each changelog call's `(after, through)` versions.
    changelog_calls: Mutex<Vec<(Option<String>, String)>>,
    /// The answer a changelog call gives.
    changelog_answer: Mutex<Result<String, String>>,
    /// Each release check's `from` version.
    breaks_calls: Mutex<Vec<String>>,
    /// The answer a release check gives.
    breaks_answer: Mutex<Result<Option<BreaksOffer>, String>>,
    /// While set, release checks wait for [`UpdaterRecorder::release_breaks`].
    breaks_held: AtomicBool,
    /// The release checks waiting while held.
    breaks_waiting:
        Mutex<Vec<futures::channel::oneshot::Sender<anyhow::Result<Option<BreaksOffer>>>>>,
    /// How many newest release reads ran.
    newest_calls: AtomicUsize,
    /// The answer a newest release read gives.
    newest_answer: Mutex<Result<Option<semver::Version>, String>>,
    /// While set, newest release reads wait for
    /// [`UpdaterRecorder::release_newest`].
    newest_held: AtomicBool,
    /// The newest release reads waiting while held.
    newest_waiting:
        Mutex<Vec<futures::channel::oneshot::Sender<anyhow::Result<Option<semver::Version>>>>>,
    checks: AtomicUsize,
    /// While set, update checks wait for [`UpdaterRecorder::release_checks`].
    checks_held: AtomicBool,
    /// The update checks waiting while held.
    checks_waiting: Mutex<Vec<futures::channel::oneshot::Sender<anyhow::Result<Option<Ready>>>>>,
    installs: Mutex<Vec<PathBuf>>,
    last_result_reads: AtomicUsize,
    /// Whether the updater checks for updates and records the version: on
    /// unless a spec makes it inactive.
    inactive: AtomicBool,
}

impl Default for UpdaterRecorder {
    fn default() -> Self {
        Self {
            offer: Mutex::new(None),
            check_error: Mutex::new(None),
            install: Mutex::new(InstallAnswer::Started),
            last_result: Mutex::new(None),
            notes: Mutex::new(String::new()),
            changelog_calls: Mutex::new(Vec::new()),
            changelog_answer: Mutex::new(Ok(String::new())),
            breaks_calls: Mutex::new(Vec::new()),
            breaks_answer: Mutex::new(Ok(None)),
            breaks_held: AtomicBool::new(false),
            breaks_waiting: Mutex::new(Vec::new()),
            newest_calls: AtomicUsize::new(0),
            newest_answer: Mutex::new(Ok(None)),
            newest_held: AtomicBool::new(false),
            newest_waiting: Mutex::new(Vec::new()),
            checks: AtomicUsize::new(0),
            checks_held: AtomicBool::new(false),
            checks_waiting: Mutex::new(Vec::new()),
            installs: Mutex::new(Vec::new()),
            last_result_reads: AtomicUsize::new(0),
            inactive: AtomicBool::new(false),
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl UpdaterRecorder {
    /// Checks offer `version`, its installer at `installer` (which must
    /// exist), and stop failing.
    pub fn offer(&self, version: &str, installer: &Path) {
        *locked(&self.offer) = Some((version.to_owned(), installer.to_path_buf()));
        *locked(&self.check_error) = None;
    }

    /// Checks find nothing newer.
    pub fn offer_nothing(&self) {
        *locked(&self.offer) = None;
        *locked(&self.check_error) = None;
    }

    /// Checks fail with `error`.
    pub fn fail_checks(&self, error: &str) {
        *locked(&self.check_error) = Some(error.to_owned());
    }

    /// Installer starts fail with `error`.
    pub fn fail_installs(&self, error: &str) {
        *locked(&self.install) = InstallAnswer::Fails(error.to_owned());
    }

    /// Installer starts find another update holding the lock.
    pub fn refuse_installs_as_running(&self) {
        *locked(&self.install) = InstallAnswer::AlreadyRunning;
    }

    /// The last update's outcome, handed out once.
    pub fn set_last_result(&self, result: LastResult) {
        *locked(&self.last_result) = Some(result);
    }

    /// Checks offer these notes on the `Ready` they answer with.
    pub fn set_offer_notes(&self, notes: &str) {
        notes.clone_into(&mut locked(&self.notes));
    }

    /// Changelog calls answer `answer`.
    pub fn answer_changelog(&self, answer: Result<&str, &str>) {
        *locked(&self.changelog_answer) = answer.map(str::to_owned).map_err(str::to_owned);
    }

    /// Each changelog call's `(after, through)` versions, oldest first.
    pub fn changelog_calls(&self) -> Vec<(Option<String>, String)> {
        locked(&self.changelog_calls).clone()
    }

    /// Release checks find `newest` after the host's version, breaking
    /// `breaks`.
    pub fn offer_breaks(&self, newest: &str, breaks: Breaks) {
        let answer = semver::Version::parse(newest)
            .map(|newest| Some(BreaksOffer { newest, breaks }))
            .map_err(|err| format!("the spec's version {newest:?} is not semver: {err}"));
        *locked(&self.breaks_answer) = answer;
    }

    /// Release checks fail with `error`.
    pub fn fail_breaks(&self, error: &str) {
        *locked(&self.breaks_answer) = Err(error.to_owned());
    }

    /// Release checks wait until [`Self::release_breaks`].
    pub fn hold_breaks(&self) {
        self.breaks_held.store(true, Ordering::SeqCst);
    }

    /// Every waiting release check answers, and later ones answer at once.
    pub fn release_breaks(&self) {
        self.breaks_held.store(false, Ordering::SeqCst);
        for waiting in std::mem::take(&mut *locked(&self.breaks_waiting)) {
            let _ = waiting.send(self.answer_breaks());
        }
    }

    /// Each release check's `from` version, oldest first.
    pub fn breaks_calls(&self) -> Vec<String> {
        locked(&self.breaks_calls).clone()
    }

    fn answer_breaks(&self) -> anyhow::Result<Option<BreaksOffer>> {
        locked(&self.breaks_answer)
            .clone()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    /// Newest release reads find `version`.
    pub fn offer_newest(&self, version: &str) {
        let answer = semver::Version::parse(version)
            .map(Some)
            .map_err(|err| format!("the spec's version {version:?} is not semver: {err}"));
        *locked(&self.newest_answer) = answer;
    }

    /// Newest release reads fail with `error`.
    pub fn fail_newest(&self, error: &str) {
        *locked(&self.newest_answer) = Err(error.to_owned());
    }

    /// Newest release reads wait until [`Self::release_newest`].
    pub fn hold_newest(&self) {
        self.newest_held.store(true, Ordering::SeqCst);
    }

    /// Every waiting newest release read answers, and later ones answer at
    /// once.
    pub fn release_newest(&self) {
        self.newest_held.store(false, Ordering::SeqCst);
        for waiting in std::mem::take(&mut *locked(&self.newest_waiting)) {
            let _ = waiting.send(self.answer_newest());
        }
    }

    /// How many newest release reads ran.
    pub fn newest_reads(&self) -> usize {
        self.newest_calls.load(Ordering::SeqCst)
    }

    fn answer_newest(&self) -> anyhow::Result<Option<semver::Version>> {
        locked(&self.newest_answer)
            .clone()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    /// Update checks wait until [`Self::release_checks`].
    pub fn hold_checks(&self) {
        self.checks_held.store(true, Ordering::SeqCst);
    }

    /// Every waiting update check answers, and later ones answer at once.
    pub fn release_checks(&self) {
        self.checks_held.store(false, Ordering::SeqCst);
        for waiting in std::mem::take(&mut *locked(&self.checks_waiting)) {
            let _ = waiting.send(self.answer_check());
        }
    }

    /// How many checks ran.
    pub fn checks(&self) -> usize {
        self.checks.load(Ordering::SeqCst)
    }

    /// The installer each start was asked to run, oldest first.
    pub fn installs(&self) -> Vec<PathBuf> {
        locked(&self.installs).clone()
    }

    /// The updater stops checking and recording the version, as a build
    /// that does not check for updates does.
    pub fn set_inactive(&self) {
        self.inactive.store(true, Ordering::SeqCst);
    }

    /// How many times the last result was read.
    pub fn last_result_reads(&self) -> usize {
        self.last_result_reads.load(Ordering::SeqCst)
    }

    fn answer_check(&self) -> anyhow::Result<Option<Ready>> {
        if let Some(error) = locked(&self.check_error).clone() {
            anyhow::bail!("{error}");
        }
        let Some((version, path)) = locked(&self.offer).clone() else {
            return Ok(None);
        };
        let version = semver::Version::parse(&version).map_err(|err| {
            anyhow::anyhow!("the spec's version {version:?} is not semver: {err}")
        })?;
        let file = std::fs::File::open(&path)
            .map_err(|err| anyhow::anyhow!("opening {}: {err}", path.display()))?;
        Ok(Some(Ready {
            version,
            path,
            file,
            notes: locked(&self.notes).clone(),
        }))
    }
}

impl Updater for UpdaterRecorder {
    fn is_active(&self) -> bool {
        !self.inactive.load(Ordering::SeqCst)
    }

    fn check(
        &self,
        _current: &semver::Version,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Option<Ready>>> {
        use futures::FutureExt as _;
        self.checks.fetch_add(1, Ordering::SeqCst);
        if !self.checks_held.load(Ordering::SeqCst) {
            return futures::future::ready(self.answer_check()).boxed();
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        locked(&self.checks_waiting).push(tx);
        async move {
            rx.await
                .map_err(|_| anyhow::anyhow!("the held update check was dropped"))?
        }
        .boxed()
    }

    fn changelog(
        &self,
        after: Option<semver::Version>,
        through: semver::Version,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<String>> {
        use futures::FutureExt as _;
        locked(&self.changelog_calls)
            .push((after.map(|after| after.to_string()), through.to_string()));
        let answer = locked(&self.changelog_answer).clone();
        futures::future::ready(match answer {
            Ok(text) => Ok(text),
            Err(error) => Err(anyhow::anyhow!("{error}")),
        })
        .boxed()
    }

    fn breaks_since(
        &self,
        from: semver::Version,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Option<BreaksOffer>>> {
        use futures::FutureExt as _;
        locked(&self.breaks_calls).push(from.to_string());
        if !self.breaks_held.load(Ordering::SeqCst) {
            return futures::future::ready(self.answer_breaks()).boxed();
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        locked(&self.breaks_waiting).push(tx);
        async move {
            rx.await
                .map_err(|_| anyhow::anyhow!("the held release check was dropped"))?
        }
        .boxed()
    }

    fn newest_release(
        &self,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Option<semver::Version>>> {
        use futures::FutureExt as _;
        self.newest_calls.fetch_add(1, Ordering::SeqCst);
        if !self.newest_held.load(Ordering::SeqCst) {
            return futures::future::ready(self.answer_newest()).boxed();
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        locked(&self.newest_waiting).push(tx);
        async move {
            rx.await
                .map_err(|_| anyhow::anyhow!("the held newest release read was dropped"))?
        }
        .boxed()
    }

    fn start_installer(&self, ready: &Ready) -> anyhow::Result<()> {
        locked(&self.installs).push(ready.path.clone());
        match locked(&self.install).clone() {
            InstallAnswer::Started => Ok(()),
            InstallAnswer::Fails(error) => Err(anyhow::anyhow!("{error}")),
            InstallAnswer::AlreadyRunning => Err(AlreadyRunning.into()),
        }
    }

    fn read_last_result(&self) -> Option<LastResult> {
        self.last_result_reads.fetch_add(1, Ordering::SeqCst);
        locked(&self.last_result).take()
    }
}

/// A login launch that never touches the registry: it starts off, records
/// each switch the client asks for, and fails the next one with the error a
/// spec queued.
#[derive(Default)]
pub struct AutostartRecorder {
    enabled: Mutex<bool>,
    sets: Mutex<Vec<bool>>,
    next_failure: Mutex<Option<String>>,
}

impl AutostartRecorder {
    /// Every switch the client asked for, in order.
    pub fn sets(&self) -> Vec<bool> {
        self.sets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Makes the next switch fail with `error`, leaving the launch as it is.
    pub fn fail_next_set(&self, error: &str) {
        *self
            .next_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(error.to_owned());
    }
}

impl Autostart for AutostartRecorder {
    fn get(&self) -> Result<bool, String> {
        Ok(*self.enabled.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn set(&self, enabled: bool) -> Result<(), String> {
        self.sets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(enabled);
        if let Some(error) = self
            .next_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            return Err(error);
        }
        *self.enabled.lock().unwrap_or_else(PoisonError::into_inner) = enabled;
        Ok(())
    }
}

/// What the client sent, drained from its channel: the messages
/// [`Harness::sent`] has not returned yet, the other commands
/// [`Harness::commands`] has not, and the ids of its `LoadScrollback`
/// requests by session, in the order sent.
#[derive(Default)]
pub struct Outbox {
    unread: Vec<ClientMessage>,
    commands: Vec<NetCommand>,
    scrollback_ids: HashMap<String, Vec<String>>,
    preset_ids: Vec<String>,
}

/// A quit that only counts itself in `quits`, as the test platform's quit
/// does nothing.
pub fn quit_recorder(quits: &Rc<Cell<usize>>) -> QuitFn {
    let quits = Rc::clone(quits);
    Box::new(move |_| quits.set(quits.get() + 1))
}

/// The fake-daemon ends of a connection the window opened after its first:
/// the target it was opened for, the sender its events go on, the receiver
/// its commands arrive on, and what the client sent on it not yet read.
pub struct ExtraHost {
    target: Target,
    events: UnboundedSender<NetEvent>,
    commands: UnboundedReceiver<NetCommand>,
    unread: Vec<ClientMessage>,
    other_commands: Vec<NetCommand>,
    /// The ids of each session's `LoadScrollback`s so far, oldest first.
    scrollback_ids: HashMap<String, Vec<String>>,
    /// The sessions whose scrollback a spec has answered.
    answered: HashSet<String>,
    /// Whether every sender of the command channel has gone.
    released: bool,
}

/// The connections a window opened after its first, in order.
pub type ExtraHosts = Rc<RefCell<Vec<ExtraHost>>>;

/// A transport that hands out `first` on its first call and a fresh pair on
/// any later one, and records every target it is asked for in `opened`.
pub fn fake_transport(
    first: (UnboundedSender<NetCommand>, UnboundedReceiver<NetEvent>),
    opened: &Rc<RefCell<Vec<Target>>>,
) -> Transport {
    fake_transport_sharing(first, opened, &ExtraHosts::default())
}

/// [`fake_transport`], keeping each later pair's fake-daemon ends in
/// `extra_hosts`, where [`Harness::host`] reaches them.
pub fn fake_transport_sharing(
    first: (UnboundedSender<NetCommand>, UnboundedReceiver<NetEvent>),
    opened: &Rc<RefCell<Vec<Target>>>,
    extra_hosts: &ExtraHosts,
) -> Transport {
    transport_handing(Some(first), opened, extra_hosts)
}

/// A transport that makes every call a host in `extra_hosts`, none of them
/// This PC's, and records every target it is asked for in `opened`: the
/// phone's, which opens no connection to This PC.
pub fn fake_transport_extra_only(
    opened: &Rc<RefCell<Vec<Target>>>,
    extra_hosts: &ExtraHosts,
) -> Transport {
    transport_handing(None, opened, extra_hosts)
}

/// [`fake_transport_sharing`], handing out `first`, when there is one, on
/// the first call.
fn transport_handing(
    first: Option<(UnboundedSender<NetCommand>, UnboundedReceiver<NetEvent>)>,
    opened: &Rc<RefCell<Vec<Target>>>,
    extra_hosts: &ExtraHosts,
) -> Transport {
    let first = RefCell::new(first);
    let opened = Rc::clone(opened);
    let extra_hosts = Rc::clone(extra_hosts);
    Rc::new(move |target: &Target| {
        opened.borrow_mut().push(target.clone());
        if let Some(pair) = first.borrow_mut().take() {
            return pair;
        }
        let (tx, commands) = unbounded();
        let (events, rx) = unbounded();
        extra_hosts.borrow_mut().push(ExtraHost {
            target: target.clone(),
            events,
            commands,
            unread: Vec::new(),
            other_commands: Vec::new(),
            scrollback_ids: HashMap::new(),
            answered: HashSet::new(),
            released: false,
        });
        (tx, rx)
    })
}

/// A host the window holds beside This PC's, as a spec drives its fake
/// daemon: what [`Harness::send`] and [`Harness::sent`] are for This PC.
pub struct HostHandle<'h, 'a> {
    harness: &'h mut Harness<'a>,
    target: Target,
    /// Which of the connections opened to the target this handle drives,
    /// counted back from the newest: 0 is the newest.
    back: usize,
}

impl<'h, 'a> HostHandle<'h, 'a> {
    /// The connection the window opened to this target before the one this
    /// handle drives: a replaced connection, whose events the window must
    /// ignore.
    #[must_use]
    pub fn old_connection(self) -> HostHandle<'h, 'a> {
        HostHandle {
            back: self.back + 1,
            ..self
        }
    }

    /// Runs `act` on this host's fake-daemon ends.
    fn wire<R>(&mut self, act: impl FnOnce(&mut ExtraHost) -> R) -> R {
        let mut hosts = self.harness.extra_hosts.borrow_mut();
        let host = hosts
            .iter_mut()
            .rev()
            .filter(|host| host.target == self.target)
            .nth(self.back)
            .expect("the window opened that connection to the host's target");
        act(host)
    }

    /// Delivers `event` on this host's connection and lets the view settle.
    pub fn event(&mut self, event: NetEvent) {
        self.wire(|host| {
            host.events
                .unbounded_send(event)
                .expect("the root view listens");
        });
        self.harness.cx.run_until_parked_with_frame();
    }

    /// Delivers `events` on this host's connection back to back, then lets
    /// the view settle, so the view reads them in one go.
    pub fn events_together(&mut self, events: Vec<NetEvent>) {
        self.wire(|host| {
            for event in events {
                host.events
                    .unbounded_send(event)
                    .expect("the root view listens");
            }
        });
        self.harness.cx.run_until_parked_with_frame();
    }

    /// Delivers `msg` from this host's daemon and lets the view settle.
    pub fn send(&mut self, msg: DaemonMessage) {
        self.event(NetEvent::Message(Box::new(msg)));
    }

    /// Reports this host's connection open and welcomed, then what its
    /// daemon sends first: `Welcome`, its agents and their Settings values.
    /// A tailnet host reports no handshake. What the client sends on
    /// `Welcome` is drained.
    pub fn connect(&mut self) {
        self.connect_keeping_sent();
        self.sent();
    }

    /// Connects as [`Self::connect`] does, leaving what the client sent on
    /// `Welcome` for [`Self::sent`] to read.
    pub fn connect_keeping_sent(&mut self) {
        self.connect_keeping_sent_with(daemon_features());
    }

    /// Connects as [`Self::connect`] does with [`daemon_features`] and
    /// `extra` listed, draining what the client sent on `Welcome`.
    pub fn connect_with_features(&mut self, extra: &[&str]) {
        let mut features = daemon_features();
        features.extend(extra.iter().map(|feature| (*feature).to_owned()));
        self.connect_keeping_sent_with(features);
        self.sent();
    }

    /// [`Self::connect_keeping_sent`], the connection welcomed with
    /// `features`.
    pub fn connect_keeping_sent_with(&mut self, features: Vec<String>) {
        self.connect_keeping_sent_with_welcome(features, None);
    }

    /// Connects as [`Self::connect`] does, the host's daemon reporting
    /// `build_version`.
    pub fn connect_with_version(&mut self, build_version: &str) {
        self.connect_keeping_sent_with_welcome(daemon_features(), Some(build_version.to_owned()));
        self.sent();
    }

    /// Connects as [`Self::connect`] does, the host's daemon reporting
    /// `build_version` and listing [`daemon_features`] and `extra`.
    pub fn connect_with_version_and_features(&mut self, build_version: &str, extra: &[&str]) {
        let mut features = daemon_features();
        features.extend(extra.iter().map(|feature| (*feature).to_owned()));
        self.connect_keeping_sent_with_welcome(features, Some(build_version.to_owned()));
        self.sent();
    }

    /// [`Self::connect_keeping_sent_with`] on a connection whose daemon
    /// reported `build_version`, which its `Welcome` carries too.
    fn connect_keeping_sent_with_welcome(
        &mut self,
        features: Vec<String>,
        build_version: Option<String>,
    ) {
        let target = self.target.clone();
        let mut conn = connected_to(target, 8787, features);
        conn.set_build_version(build_version.clone());
        self.event(NetEvent::State(conn));
        self.send(match build_version {
            Some(version) => welcome_with_version(PROTOCOL, &version),
            None => welcome(PROTOCOL),
        });
        self.send(DaemonMessage::Agents {
            agents: agent_registry::descriptors(),
        });
        self.send(DaemonMessage::AgentSettings {
            settings: BTreeMap::new(),
        });
    }

    /// [`Self::connect_keeping_sent`], its daemon listing `agents` in place
    /// of the registry's (an older daemon's descriptors, say).
    pub fn connect_listing(&mut self, agents: Vec<protocol::AgentDescriptor>) {
        let target = self.target.clone();
        self.event(NetEvent::State(connected_to(
            target,
            8787,
            daemon_features(),
        )));
        self.send(welcome(PROTOCOL));
        self.send(DaemonMessage::Agents { agents });
        self.send(DaemonMessage::AgentSettings {
            settings: BTreeMap::new(),
        });
    }

    /// Every message the client sent on this host's connection since the
    /// last call.
    pub fn sent(&mut self) -> Vec<ClientMessage> {
        self.drain();
        self.wire(|host| std::mem::take(&mut host.unread))
    }

    /// Every command other than a message the client sent on this host's
    /// connection since the last call.
    pub fn commands(&mut self) -> Vec<NetCommand> {
        self.drain();
        self.wire(|host| std::mem::take(&mut host.other_commands))
    }

    /// The ids of `session`'s scrollback requests on this connection so
    /// far, oldest first.
    pub fn scrollback_requests(&mut self, session: &str) -> Vec<String> {
        self.drain();
        self.wire(|host| {
            host.scrollback_ids
                .get(session)
                .cloned()
                .unwrap_or_default()
        })
    }

    /// The input bytes sent to `session` on this connection since the last
    /// drain.
    pub fn sent_input(&mut self, session: &str) -> Vec<u8> {
        input_to(&self.sent(), session)
    }

    /// Answers `session`'s latest scrollback request on this connection with
    /// `history`, echoing its id, its forwarder restarted.
    pub fn answer_scrollback(&mut self, session: &str, history: &[u8]) {
        let latest = self.scrollback_requests(session).pop();
        self.wire(|host| host.answered.insert(session.to_owned()));
        self.send(DaemonMessage::Scrollback {
            session_id: session.to_owned(),
            data_b64: B64.encode(history),
            truncated: false,
            request_id: latest,
            forwarder_restarted: true,
        });
    }

    /// Live output for `session` from this host, its (empty) scrollback
    /// answered first.
    pub fn pty(&mut self, session: &str, bytes: &[u8]) {
        if !self.wire(|host| host.answered.contains(session)) {
            self.answer_scrollback(session, b"");
        }
        self.send(DaemonMessage::PtyOutput {
            session_id: session.to_owned(),
            data_b64: B64.encode(bytes),
        });
    }

    /// Whether every sender of this connection's command channel has gone,
    /// so its network thread would quit.
    pub fn is_released(&mut self) -> bool {
        self.drain();
        self.wire(|host| host.released)
    }

    fn drain(&mut self) {
        self.harness.cx.run_until_parked_with_frame();
        self.wire(|host| {
            loop {
                match host.commands.try_recv() {
                    Ok(NetCommand::Send(msg)) => {
                        if let ClientMessage::LoadScrollback {
                            session_id,
                            request_id: Some(id),
                        } = msg.as_ref()
                        {
                            host.scrollback_ids
                                .entry(session_id.clone())
                                .or_default()
                                .push(id.clone());
                        }
                        host.unread.push(*msg);
                    }
                    Ok(other) => host.other_commands.push(other),
                    Err(err) => {
                        host.released = err.is_closed();
                        break;
                    }
                }
            }
        });
    }
}

/// A `ForgetHostSessions` the client sent: the host it names, the session
/// ids it forgets and whether it forgets every pane of that host.
pub type Forget = (String, Vec<String>, bool);

/// The plain-shell spawns among `sent`, by the folder each names.
pub fn shell_spawns(sent: &[ClientMessage]) -> Vec<Option<String>> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::SpawnSession(request) => match &request.target {
                SpawnTarget::Standalone { cwd, .. } => Some(cwd.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The `ForgetHostSessions` messages among `sent`, in order.
pub fn forgets(sent: &[ClientMessage]) -> Vec<Forget> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::ForgetHostSessions {
                host,
                session_ids,
                all,
                ..
            } => Some((host.clone(), session_ids.clone(), *all)),
            _ => None,
        })
        .collect()
}

/// A `RehostPanes` the client sent: the host it moves panes from, the host
/// it moves them to (`None` for This PC) and the session ids it names.
pub type Rehost = (String, Option<String>, Vec<String>);

/// The `RehostPanes` messages among `sent`, in order.
pub fn rehosts(sent: &[ClientMessage]) -> Vec<Rehost> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::RehostPanes {
                from,
                to,
                session_ids,
                ..
            } => Some((from.clone(), to.clone(), session_ids.clone())),
            _ => None,
        })
        .collect()
}

/// The input bytes `sent` carries to `session`, in order.
pub fn input_to(sent: &[ClientMessage], session: &str) -> Vec<u8> {
    sent.iter()
        .filter_map(|msg| match msg {
            ClientMessage::SendInput {
                session_id,
                data_b64,
                ..
            } if session_id == session => Some(B64.decode(data_b64).expect("input base64")),
            _ => None,
        })
        .flatten()
        .collect()
}

impl<'a> Harness<'a> {
    /// Opens the window with its layout in `dir` and connects it.
    pub fn open(cx: &'a mut TestAppContext, dir: &TestDir) -> Self {
        Self::open_wanting(cx, dir, None)
    }

    /// Opens the window as [`Self::open`] does, `wanted` given on the
    /// command line as the session to focus once the layout and the
    /// sessions are in.
    pub fn open_wanting(cx: &'a mut TestAppContext, dir: &TestDir, wanted: Option<&str>) -> Self {
        Self::open_with_updater(cx, dir, wanted, Arc::new(UpdaterRecorder::default()))
    }

    /// Opens the window as [`Self::open_wanting`] does, over `updater`, so a
    /// spec sets what the launch reads from it first.
    ///
    /// The window then draws in [`UiTheme::CONTRAST`], whatever theme the
    /// boot resolved: the specs assert the palette's colours, which are
    /// Contrast's. [`Self::with_saved_theme`] keeps the boot's theme.
    pub fn open_with_updater(
        cx: &'a mut TestAppContext,
        dir: &TestDir,
        wanted: Option<&str>,
        updater: Arc<UpdaterRecorder>,
    ) -> Self {
        let mut harness = Self::boot(
            cx,
            dir,
            wanted,
            updater,
            (
                Err("specs have no config dir".to_owned()),
                rustling_tulip_native::start_guard::StartMode::Normal,
            ),
        );
        harness.pin_contrast();
        harness
    }

    /// Opens the window as [`Self::open`] does, as a start in `start_mode`.
    pub fn open_in_mode(
        cx: &'a mut TestAppContext,
        dir: &TestDir,
        start_mode: rustling_tulip_native::start_guard::StartMode,
    ) -> Self {
        let mut harness = Self::boot(
            cx,
            dir,
            None,
            Arc::new(UpdaterRecorder::default()),
            (Err("specs have no config dir".to_owned()), start_mode),
        );
        harness.pin_contrast();
        harness
    }

    /// Opens the window as [`Self::with`] does, but drawing the theme the
    /// boot resolved from `native-ui.json`, not the pinned Contrast.
    pub fn with_saved_theme(cx: &'a mut TestAppContext, dir: &TestDir, fixture: &Fixture) -> Self {
        let mut harness = Self::boot(
            cx,
            dir,
            None,
            Arc::new(UpdaterRecorder::default()),
            (
                Err("specs have no config dir".to_owned()),
                rustling_tulip_native::start_guard::StartMode::Normal,
            ),
        );
        harness.load(fixture);
        harness
    }

    /// Draws the window in [`UiTheme::CONTRAST`].
    fn pin_contrast(&mut self) {
        self.root_update(|root, _, cx| root.set_theme(UiTheme::CONTRAST, cx));
    }

    /// Opens the window over `updater` and connects it, in the theme the
    /// boot resolved.
    fn boot(
        cx: &'a mut TestAppContext,
        dir: &TestDir,
        wanted: Option<&str>,
        updater: Arc<UpdaterRecorder>,
        (paths, start_mode): (
            Result<LogPaths, String>,
            rustling_tulip_native::start_guard::StartMode,
        ),
    ) -> Self {
        cx.update(bind_keys);
        // A spec never reads the developer's own clipboard bitmap.
        cx.update(|cx| set_bitmap_reader(cx, || Ok(None)));
        // Nor the developer's own idle time: input came just now.
        cx.update(|cx| set_idle_reader(cx, || Some(Duration::ZERO)));
        let (tx, commands) = unbounded();
        let (events, rx) = unbounded();
        let clock = TestClock::new();
        let quits = Rc::new(Cell::new(0));
        let opener = Arc::new(OpenRecorder::default());
        let notifier = Arc::new(NotifyRecorder::default());
        let placer = Arc::new(PlaceRecorder::default());
        let sounder = Arc::new(SoundRecorder::default());
        let badge = Rc::new(BadgeRecorder::default());
        let picker = Rc::new(PickRecorder::default());
        let autostart = Arc::new(AutostartRecorder::default());
        let tokens = Arc::new(MemoryTokens::default());
        let opened = Rc::new(RefCell::new(Vec::new()));
        let extra_hosts = ExtraHosts::default();
        let minimized = Rc::new(MinimizedWindows::default());
        let deps = RootDeps {
            open_host: fake_transport_sharing((tx, rx), &opened, &extra_hosts),
            ui_dir: Some(dir.path().to_path_buf()),
            paths,
            start_mode,
            wanted: wanted.map(str::to_owned),
            now: clock.clock(),
            quit: quit_recorder(&quits),
            open: opener.clone(),
            notify: notifier.clone(),
            toast_placer: placer.clone(),
            sound: sounder.clone(),
            badge: badge.clone(),
            pick_folder: PickRecorder::picker(&picker),
            pick_file: PickRecorder::file_picker(&picker),
            pick_save: PickRecorder::save_picker(&picker),
            autostart: autostart.clone(),
            tokens: tokens.clone(),
            updater: updater.clone(),
            is_minimized: MinimizedWindows::query(&minimized),
            shape: RootShape::Desktop,
        };
        let (root, cx) =
            cx.add_window_view(move |window, cx| RootView::with_transport(deps, window, cx));
        let mut harness = Self {
            cx,
            app: PhantomData,
            root,
            events,
            commands,
            opened,
            clock,
            answered: HashSet::new(),
            outbox: Outbox::default(),
            quits,
            opener,
            notifier,
            placer,
            sounder,
            badge,
            picker,
            autostart,
            tokens,
            updater,
            extra_hosts,
            minimized,
        };
        harness.count_the_window_hovered();
        harness.connect();
        harness
    }

    /// gpui's test window never reports the pointer in the window, so the
    /// specs say it is there, as a real pointer over a row would be.
    fn count_the_window_hovered(&mut self) {
        self.root_update(|root, _, cx| root.set_window_hover_override(Some(true), cx));
    }

    /// Opens the window on the real network thread over `net`. The
    /// fake-daemon half of the harness ([`Self::send`], [`Self::sent`])
    /// does nothing here.
    pub fn open_on_net(cx: &'a mut TestAppContext, dir: &TestDir, net: NetDeps) -> Self {
        // The real net thread wakes the app, which gpui's test scheduler
        // refuses unless the spec allows parking.
        cx.executor().allow_parking();
        cx.update(bind_keys);
        // A spec never reads the developer's own clipboard bitmap.
        cx.update(|cx| set_bitmap_reader(cx, || Ok(None)));
        // Nor the developer's own idle time: input came just now.
        cx.update(|cx| set_idle_reader(cx, || Some(Duration::ZERO)));
        let (tx, net_commands) = unbounded();
        let (net_events, rx) = unbounded();
        spawn_net(net, Target::Local, net_commands, net_events);
        let updater = Arc::new(UpdaterRecorder::default());
        let clock = TestClock::new();
        let quits = Rc::new(Cell::new(0));
        let opener = Arc::new(OpenRecorder::default());
        let notifier = Arc::new(NotifyRecorder::default());
        let placer = Arc::new(PlaceRecorder::default());
        let sounder = Arc::new(SoundRecorder::default());
        let badge = Rc::new(BadgeRecorder::default());
        let picker = Rc::new(PickRecorder::default());
        let autostart = Arc::new(AutostartRecorder::default());
        let tokens = Arc::new(MemoryTokens::default());
        let opened = Rc::new(RefCell::new(Vec::new()));
        let extra_hosts = ExtraHosts::default();
        let minimized = Rc::new(MinimizedWindows::default());
        let deps = RootDeps {
            open_host: fake_transport_sharing((tx, rx), &opened, &extra_hosts),
            ui_dir: Some(dir.path().to_path_buf()),
            paths: Err("specs have no config dir".to_owned()),
            start_mode: rustling_tulip_native::start_guard::StartMode::Normal,
            wanted: None,
            now: clock.clock(),
            quit: quit_recorder(&quits),
            open: opener.clone(),
            notify: notifier.clone(),
            toast_placer: placer.clone(),
            sound: sounder.clone(),
            badge: badge.clone(),
            pick_folder: PickRecorder::picker(&picker),
            pick_file: PickRecorder::file_picker(&picker),
            pick_save: PickRecorder::save_picker(&picker),
            autostart: autostart.clone(),
            tokens: tokens.clone(),
            updater: updater.clone(),
            is_minimized: MinimizedWindows::query(&minimized),
            shape: RootShape::Desktop,
        };
        let (root, cx) =
            cx.add_window_view(move |window, cx| RootView::with_transport(deps, window, cx));
        let mut harness = Self {
            cx,
            app: PhantomData,
            root,
            events: unbounded().0,
            commands: unbounded().1,
            opened,
            clock,
            answered: HashSet::new(),
            outbox: Outbox::default(),
            quits,
            opener,
            notifier,
            placer,
            sounder,
            badge,
            picker,
            autostart,
            tokens,
            updater,
            extra_hosts,
            minimized,
        };
        harness.count_the_window_hovered();
        harness.pin_contrast();
        harness
    }

    /// Opens a phone-shaped window ([`PHONE_WIDTH`] by [`PHONE_HEIGHT`],
    /// one pane at a time) over `dir`, drawn by a [`PhoneRoot`] as the
    /// phone app draws it: no connection to This PC, each
    /// saved host's opened as a host [`Self::host`] reaches, the desktop's
    /// notification, sound, toast and badge seams silent, and nothing
    /// connected yet. A phone holds no This PC connection, so
    /// [`Self::send`], [`Self::connect`] and [`Self::sent`], which address
    /// This PC's, do nothing here: drive each host through [`Self::host`].
    /// Its push platform is a default [`FakePushPlatform`].
    pub fn phone(cx: &'a mut TestAppContext, dir: &TestDir) -> Self {
        Self::phone_with(cx, dir, Arc::new(FakePushPlatform::default()))
    }

    /// [`Self::phone`] with its push through `platform`: a spec keeps its
    /// own handle on a [`FakePushPlatform`] to script its answers and read
    /// the questions it was asked.
    pub fn phone_with(
        cx: &'a mut TestAppContext,
        dir: &TestDir,
        platform: Arc<dyn PushPlatform>,
    ) -> Self {
        cx.update(bind_keys);
        // A spec never reads the developer's own clipboard bitmap.
        cx.update(|cx| set_bitmap_reader(cx, || Ok(None)));
        // Nor the developer's own idle time: input came just now.
        cx.update(|cx| set_idle_reader(cx, || Some(Duration::ZERO)));
        let updater = Arc::new(UpdaterRecorder::default());
        let clock = TestClock::new();
        let quits = Rc::new(Cell::new(0));
        let opener = Arc::new(OpenRecorder::default());
        let picker = Rc::new(PickRecorder::default());
        let autostart = Arc::new(AutostartRecorder::default());
        let tokens = Arc::new(MemoryTokens::default());
        let opened = Rc::new(RefCell::new(Vec::new()));
        let extra_hosts = ExtraHosts::default();
        let minimized = Rc::new(MinimizedWindows::default());
        let deps = RootDeps {
            open_host: fake_transport_extra_only(&opened, &extra_hosts),
            ui_dir: Some(dir.path().to_path_buf()),
            paths: Err("specs have no config dir".to_owned()),
            start_mode: rustling_tulip_native::start_guard::StartMode::Normal,
            wanted: None,
            now: clock.clock(),
            quit: quit_recorder(&quits),
            open: opener.clone(),
            notify: Arc::new(SilentNotifier),
            toast_placer: Arc::new(NoToastPlacer),
            sound: Arc::new(SilentSounder),
            badge: Rc::new(NoTaskbarBadge),
            pick_folder: PickRecorder::picker(&picker),
            pick_file: PickRecorder::file_picker(&picker),
            pick_save: PickRecorder::save_picker(&picker),
            autostart: autostart.clone(),
            tokens: tokens.clone(),
            updater: updater.clone(),
            is_minimized: MinimizedWindows::query(&minimized),
            shape: RootShape::Phone,
        };
        let (phone, mut cx) = cx.add_window_view(move |window, cx| {
            let root = cx.new(|cx| RootView::with_transport(deps, window, cx));
            PhoneRoot::new(root, platform, window, cx)
        });
        // A phone-shaped window, so a phone spec draws one pane at a time;
        // a two-pane spec resizes it.
        cx.simulate_resize(gpui::size(px(PHONE_WIDTH), px(PHONE_HEIGHT)));
        cx.run_until_parked_with_frame();
        let root = cx.update(|_, cx| phone.read(cx).root().clone());
        let mut harness = Self {
            cx,
            app: PhantomData,
            root,
            events: unbounded().0,
            commands: unbounded().1,
            opened,
            clock,
            answered: HashSet::new(),
            outbox: Outbox::default(),
            quits,
            opener,
            notifier: Arc::new(NotifyRecorder::default()),
            placer: Arc::new(PlaceRecorder::default()),
            sounder: Arc::new(SoundRecorder::default()),
            badge: Rc::new(BadgeRecorder::default()),
            picker,
            autostart,
            tokens,
            updater,
            extra_hosts,
            minimized,
        };
        harness.count_the_window_hovered();
        harness.pin_contrast();
        harness
    }

    /// Every target the window opened a connection to, in order.
    pub fn opened_targets(&self) -> Vec<Target> {
        self.opened.borrow().clone()
    }

    /// The device tokens the client holds per tailnet host.
    pub fn tokens(&self) -> &MemoryTokens {
        &self.tokens
    }

    /// The updater the client checks, installs and reads back through.
    pub fn updater(&self) -> &UpdaterRecorder {
        &self.updater
    }

    /// Minimizes the main window, as far as the client can tell.
    pub fn minimize_main(&mut self) {
        let id = self
            .cx
            .update(|window, _| window.window_handle().window_id());
        self.minimized.0.borrow_mut().insert(id);
    }

    /// Minimizes the one open pop-out, as far as the client can tell.
    pub fn minimize_popout(&mut self) {
        let mut popout = self.popout_window();
        let id = popout.update(|window, _| window.window_handle().window_id());
        self.minimized.0.borrow_mut().insert(id);
    }

    /// How many times the view asked the app to quit.
    pub fn quit_requests(&self) -> usize {
        self.quits.get()
    }

    /// The login launch the Remote access page reads and switches.
    pub fn autostart(&self) -> &AutostartRecorder {
        &self.autostart
    }

    /// Makes every VS Code job report VS Code missing, so its caller falls
    /// back.
    pub fn fail_vscode_opens(&self) {
        *self
            .opener
            .vscode_missing
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// Reports the Linear app's URL scheme as registered from now on, so an
    /// issue opens in the app.
    pub fn register_linear_scheme(&self) {
        *self
            .opener
            .linear_registered
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// Makes every Linear app open fail, so its caller falls back to the
    /// issue's web address.
    pub fn fail_linear_app(&self) {
        *self
            .opener
            .linear_missing
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// Makes `path` gone: the opener reports it missing from now on.
    pub fn missing_path(&self, path: &str) {
        self.opener
            .missing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(PathBuf::from(path));
    }

    /// Puts every folder in the git repo at `top` holding `files`.
    pub fn set_repo(&self, top: &Path, files: &[&str]) {
        let files = files.iter().map(|&file| file.to_owned()).collect();
        *self
            .opener
            .repo
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((top.to_path_buf(), files));
    }

    /// Everything the opener was asked to open, oldest first, once the view
    /// has settled.
    pub fn opened(&mut self) -> Vec<Opened> {
        self.cx.run_until_parked_with_frame();
        self.opener
            .opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Makes the folder picker answer `folder` (a cancel when `None`).
    pub fn set_picked_folder(&self, folder: Option<&str>) {
        *self.picker.next.borrow_mut() = folder.map(PathBuf::from);
    }

    /// Makes every folder ask wait until [`Self::release_picked_folder`]
    /// answers it.
    pub fn hold_picks(&self) {
        self.picker.hold.set(true);
    }

    /// Answers the held folder ask with `folder` (a cancel when `None`) and
    /// lets the view settle.
    pub fn release_picked_folder(&mut self, folder: Option<&str>) {
        let answer = self.picker.held.borrow_mut().take();
        assert!(answer.is_some(), "a folder ask is held");
        if let Some(answer) = answer {
            // The receiver is gone only when the view dropped the pick.
            answer.send(folder.map(PathBuf::from)).ok();
        }
        self.cx.run_until_parked_with_frame();
    }

    /// How many times the folder picker was asked.
    pub fn folder_asks(&self) -> usize {
        self.picker.asks.get()
    }

    /// The folder each ask of the folder picker opened at, oldest first.
    pub fn folder_starts(&self) -> Vec<Option<PathBuf>> {
        self.picker.starts.borrow().clone()
    }

    /// Makes the file picker answer `file` (a cancel when `None`).
    pub fn set_picked_file(&self, file: Option<&str>) {
        *self.picker.next_file.borrow_mut() = file.map(PathBuf::from);
    }

    /// How many times the file picker was asked.
    pub fn file_asks(&self) -> usize {
        self.picker.file_asks.get()
    }

    /// The folder each ask of the file picker opened at, oldest first.
    pub fn file_starts(&self) -> Vec<Option<PathBuf>> {
        self.picker.file_starts.borrow().clone()
    }

    /// The filter each ask of the file picker offered, oldest first.
    pub fn file_filters(&self) -> Vec<FileFilter> {
        self.picker.file_filters.borrow().clone()
    }

    /// Makes the save picker answer `file` (a cancel when `None`).
    pub fn set_saved_file(&self, file: Option<&Path>) {
        *self.picker.next_save.borrow_mut() = file.map(Path::to_path_buf);
    }

    /// Each ask of the save picker, oldest first.
    pub fn save_asks(&self) -> Vec<SaveAsk> {
        self.picker.saves.borrow().clone()
    }

    /// Reports `host` as behind a mapped network drive from now on.
    pub fn map_unc_host(&self, host: &str) {
        self.opener
            .mapped_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(host.to_owned());
    }

    /// Every toast window the client showed, as the placer was given it,
    /// oldest first, once the view has settled.
    pub fn toasts_shown(&mut self) -> Vec<PhysicalRect> {
        self.cx.run_until_parked_with_frame();
        self.placer
            .shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every move of a toast window already shown, oldest first, once the
    /// view has settled.
    pub fn toasts_restacked(&mut self) -> Vec<PhysicalRect> {
        self.cx.run_until_parked_with_frame();
        self.placer
            .restacked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every notification shown, as (title, body), oldest first, once the
    /// view has settled.
    pub fn notified(&mut self) -> Vec<(String, String)> {
        self.cx.run_until_parked_with_frame();
        self.notifier
            .shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether each notification shown was raised silent, oldest first,
    /// in the order of [`Harness::notified`], once the view has settled.
    pub fn notified_silent(&mut self) -> Vec<bool> {
        self.cx.run_until_parked_with_frame();
        self.notifier
            .silent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Each overlay the client put on a taskbar button, with its window,
    /// oldest first, once the view has settled; `None` cleared it.
    pub fn taskbar_badges(&mut self) -> Vec<(WindowId, Option<BadgeOverlay>)> {
        self.cx.run_until_parked_with_frame();
        self.badge.shown.borrow().clone()
    }

    /// Where each sound the client played came from, oldest first, once the
    /// view has settled.
    pub fn sounds(&mut self) -> Vec<ClipSource> {
        self.cx.run_until_parked_with_frame();
        self.sounder
            .played
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every pairing toast the client raised, in order, once the view has
    /// settled.
    pub fn pairing_toasts(&mut self) -> Vec<PairingToast> {
        self.cx.run_until_parked_with_frame();
        self.notifier.pairing_toasts()
    }

    /// Presses the last pairing toast as [`NotifyRecorder::activate`] does,
    /// then lets the view settle.
    pub fn activate_pairing_toast(&mut self, arg: Option<&str>) {
        self.cx.run_until_parked_with_frame();
        self.notifier.activate(arg);
        self.cx.run_until_parked_with_frame();
    }

    /// The launch argument each notification carried, oldest first, in the
    /// order of [`Harness::notified`], once the view has settled.
    pub fn notified_launches(&mut self) -> Vec<Option<String>> {
        self.cx.run_until_parked_with_frame();
        self.notifier
            .launches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Presses the OS notification at `index` as the activator delivers a
    /// press on it: its launch argument, parsed and handed to the window's
    /// toast actions, then the view settles.
    pub fn activate_os_toast(&mut self, index: usize) {
        self.cx.run_until_parked_with_frame();
        let launch = self.notifier.launch(index);
        self.activate_toast_arg(launch.as_deref());
    }

    /// Hands `arg`, the argument a toast's press carries, to the window as
    /// its activator does, then lets the view settle.
    pub fn activate_toast_arg(&mut self, arg: Option<&str>) {
        let Some(action) = PairingAction::from_activation(arg) else {
            return;
        };
        let sink = self.root(|root, _| root.pairing_sink());
        sink(action);
        self.cx.run_until_parked_with_frame();
    }

    /// Reports `state` as Windows' toast setting from now on.
    pub fn set_notify_state(&self, state: NotifyState) {
        *self
            .notifier
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// Reports Do Not Disturb (or a presentation, or a full-screen app) as
    /// `on` from now on.
    pub fn set_do_not_disturb(&self, on: bool) {
        *self
            .notifier
            .do_not_disturb
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = on;
    }

    /// Reports the platform as having OS toasts (`on`) or none from now on,
    /// as macOS has none.
    pub fn set_os_toasts(&self, on: bool) {
        *self
            .notifier
            .os_toasts
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = on;
    }

    /// The run confirm's title and detail while it is open.
    pub fn run_confirm(&mut self) -> Option<(String, String)> {
        self.root(|root, _| root.run_confirm_text())
    }

    /// Reports `conn` as the network thread would.
    pub fn set_connection(&mut self, conn: Connection) {
        self.event(NetEvent::State(conn));
    }

    /// Opens the window and delivers `fixture` as a daemon's first
    /// messages would.
    pub fn with(cx: &'a mut TestAppContext, dir: &TestDir, fixture: &Fixture) -> Self {
        let mut harness = Self::open(cx, dir);
        harness.load(fixture);
        harness
    }

    /// Opens the window and delivers `fixture` as a daemon's first messages
    /// would, with the config folder's files resolved from `dir` as a real
    /// run's are, so the footer's and Settings' folder actions have a path.
    pub fn with_config_dir(cx: &'a mut TestAppContext, dir: &TestDir, fixture: &Fixture) -> Self {
        let mut harness = Self::boot(
            cx,
            dir,
            None,
            Arc::new(UpdaterRecorder::default()),
            (
                Ok(log_paths(dir.path())),
                rustling_tulip_native::start_guard::StartMode::Normal,
            ),
        );
        harness.pin_contrast();
        harness.load(fixture);
        harness
    }

    /// Reports the connection as an older daemon's, whose `Welcome` lists
    /// none of [`daemon_features`].
    pub fn welcome_without_features(&mut self) {
        self.event(NetEvent::State(connected(Vec::new())));
    }

    /// Reports the connection as a current daemon's, whose `Welcome` lists
    /// [`daemon_features`], as after a restart onto a newer daemon.
    pub fn welcome_with_features(&mut self) {
        self.event(NetEvent::State(connected(daemon_features())));
    }

    fn connect(&mut self) {
        self.event(NetEvent::State(connected(daemon_features())));
        self.report_handshake();
        self.welcome_messages();
    }

    /// Reconnects This PC to a daemon listing [`daemon_features`] and
    /// `extra`, then sends what it sends first, as [`Self::open`] does. What
    /// the client sends on the `Welcome` stays for [`Self::sent`], all but
    /// the session history ask.
    pub fn reconnect_with_features(&mut self, extra: &[&str]) {
        let mut features = daemon_features();
        features.extend(extra.iter().map(|feature| (*feature).to_owned()));
        self.event(NetEvent::State(connected(features)));
        self.welcome_messages();
    }

    /// The `daemon.json` handshake the local daemon reports, and no tailnet
    /// host does.
    fn report_handshake(&mut self) {
        self.event(NetEvent::Handshake(HandshakeInfo {
            port: 4242,
            pid: 1,
            protocol_version: PROTOCOL,
            build_version: String::new(),
        }));
    }

    /// What the daemon sends first on a connection, in its order: `Welcome`,
    /// the agents' descriptors and their Settings values (none set). What
    /// the client sends on `Welcome` is drained: every connection asks for
    /// the session history, which the specs that care about it ask for
    /// themselves.
    fn welcome_messages(&mut self) {
        self.send_welcome(PROTOCOL);
        self.drain();
        self.outbox
            .unread
            .retain(|msg| !matches!(msg, ClientMessage::ListSessionHistory { .. }));
    }

    /// Sends what the daemon sends first on a connection speaking
    /// `protocol_version`: `Welcome`, then the agents' descriptors and their
    /// Settings values (none set), as after a reconnect.
    pub fn send_welcome(&mut self, protocol_version: u32) {
        self.send(welcome(protocol_version));
        self.send(DaemonMessage::Agents {
            agents: agent_registry::descriptors(),
        });
        self.send(DaemonMessage::AgentSettings {
            settings: BTreeMap::new(),
        });
    }

    pub fn load(&mut self, fixture: &Fixture) {
        self.send(DaemonMessage::Repos {
            repos: fixture.repos.clone(),
        });
        self.send(DaemonMessage::Workspaces {
            workspaces: fixture.workspaces.clone(),
        });
        self.send(DaemonMessage::Sessions {
            sessions: fixture.sessions.clone(),
        });
        self.send(DaemonMessage::Tabs {
            tabs: fixture.tabs.clone(),
        });
    }

    /// Reports a connection that has not reached the daemon, which shows the
    /// connecting overlay.
    pub fn lose_connection(&mut self) {
        self.event(NetEvent::State(Connection::new()));
    }

    /// Delivers `event` as the network thread would and lets the view
    /// settle.
    pub fn event(&mut self, event: NetEvent) {
        self.events
            .unbounded_send(event)
            .expect("the root view listens");
        self.cx.run_until_parked_with_frame();
    }

    /// Delivers every one of `events` before the view settles, as a burst
    /// the network thread queued faster than background work runs.
    pub fn events_together(&mut self, events: Vec<NetEvent>) {
        for event in events {
            self.events
                .unbounded_send(event)
                .expect("the root view listens");
        }
        self.cx.run_until_parked_with_frame();
    }

    /// Delivers `msg` from the daemon and lets the view settle.
    pub fn send(&mut self, msg: DaemonMessage) {
        self.event(NetEvent::Message(Box::new(msg)));
    }

    /// Every message the client sent since the last call.
    pub fn sent(&mut self) -> Vec<ClientMessage> {
        self.drain();
        std::mem::take(&mut self.outbox.unread)
    }

    /// Every command other than a message the client sent since the last
    /// call.
    pub fn commands(&mut self) -> Vec<NetCommand> {
        self.drain();
        std::mem::take(&mut self.outbox.commands)
    }

    /// Moves what the client sent into the outbox, noting the id of every
    /// `LoadScrollback` on the way.
    fn drain(&mut self) {
        self.cx.run_until_parked_with_frame();
        while let Ok(command) = self.commands.try_recv() {
            let NetCommand::Send(msg) = command else {
                self.outbox.commands.push(command);
                continue;
            };
            {
                if let ClientMessage::LoadScrollback {
                    session_id,
                    request_id: Some(id),
                } = msg.as_ref()
                {
                    self.outbox
                        .scrollback_ids
                        .entry(session_id.clone())
                        .or_default()
                        .push(id.clone());
                }
                if let ClientMessage::ListPresets {
                    request_id: Some(id),
                    ..
                } = msg.as_ref()
                {
                    self.outbox.preset_ids.push(id.clone());
                }
                self.outbox.unread.push(*msg);
            }
        }
    }

    /// The id of the latest `ListPresets` the client sent, read without
    /// taking the request from [`Self::sent`].
    pub fn preset_request(&mut self) -> String {
        self.drain();
        self.outbox
            .preset_ids
            .last()
            .cloned()
            .expect("the client asked for a preset list with an id")
    }

    /// The ids of `session`'s scrollback requests so far, oldest first.
    pub fn scrollback_requests(&mut self, session: &str) -> Vec<String> {
        self.drain();
        self.outbox
            .scrollback_ids
            .get(session)
            .cloned()
            .unwrap_or_default()
    }

    /// The input bytes sent to `session` since the last drain.
    pub fn sent_input(&mut self, session: &str) -> Vec<u8> {
        self.sent()
            .into_iter()
            .filter_map(|msg| match msg {
                ClientMessage::SendInput {
                    session_id,
                    data_b64,
                    ..
                } if session_id == session => Some(B64.decode(data_b64).expect("input base64")),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// The `automatic` flag on each input sent to `session` since the last
    /// drain, oldest first.
    pub fn sent_input_flags(&mut self, session: &str) -> Vec<bool> {
        self.sent()
            .into_iter()
            .filter_map(|msg| match msg {
                ClientMessage::SendInput {
                    session_id,
                    automatic,
                    ..
                } if session_id == session => Some(automatic),
                _ => None,
            })
            .collect()
    }

    /// Answers `session`'s latest scrollback request with `history`, echoing
    /// its id as the daemon does from a live snapshot, which restarts the
    /// session's forwarder.
    pub fn answer_scrollback(&mut self, session: &str, history: &[u8]) {
        let latest = self.scrollback_requests(session).pop();
        self.answer_scrollback_to(session, latest.as_deref(), true, history);
    }

    /// Answers `session`'s latest scrollback request with `history`, echoing
    /// its id as the daemon does when it reads the history from disk: no
    /// forwarder restart, so output held back meanwhile follows the history.
    pub fn answer_scrollback_from_file(&mut self, session: &str, history: &[u8]) {
        let latest = self.scrollback_requests(session).pop();
        self.answer_scrollback_to(session, latest.as_deref(), false, history);
    }

    /// Answers `session`'s scrollback with `history` under `request_id`:
    /// an earlier request's id, or none as a daemon that echoes none.
    /// `forwarder_restarted` is what the daemon says of its forwarder.
    pub fn answer_scrollback_to(
        &mut self,
        session: &str,
        request_id: Option<&str>,
        forwarder_restarted: bool,
        history: &[u8],
    ) {
        self.answered.insert(session.to_owned());
        self.send(DaemonMessage::Scrollback {
            session_id: session.to_owned(),
            data_b64: B64.encode(history),
            truncated: false,
            request_id: request_id.map(str::to_owned),
            forwarder_restarted,
        });
    }

    /// Live output for `session`, as it arrives while its scrollback may
    /// still be loading.
    pub fn pty_raw(&mut self, session: &str, bytes: &[u8]) {
        self.send(DaemonMessage::PtyOutput {
            session_id: session.to_owned(),
            data_b64: B64.encode(bytes),
        });
    }

    /// Live output for `session`, its (empty) scrollback answered first.
    pub fn pty(&mut self, session: &str, bytes: &[u8]) {
        if !self.answered.contains(session) {
            self.answer_scrollback(session, b"");
        }
        self.pty_raw(session, bytes);
    }

    pub fn grid_text(&mut self, pane: &str) -> Vec<String> {
        let root = self.root.clone();
        self.cx
            .update(|_, cx| root.read(cx).pane_grid_text(pane, cx))
            .expect("the pane has a terminal")
    }

    /// Where cell (`col`, `row`) of `pane` is on screen, checked against the
    /// pane's grid bounds.
    pub fn cell_center(&mut self, pane: &str, col: usize, row: usize) -> Point<Pixels> {
        let grid = self.bounds(&format!("pane-grid-{pane}"));
        let root = self.root.clone();
        let at = self
            .cx
            .update(|_, cx| root.read(cx).pane_cell_center(pane, col, row, cx))
            .expect("the pane has been laid out");
        assert!(
            grid.contains(&at),
            "cell ({col}, {row}) lies outside {pane}'s grid"
        );
        at
    }

    pub fn root<R>(&mut self, read: impl FnOnce(&RootView, &gpui::App) -> R) -> R {
        let root = self.root.clone();
        self.cx.update(|_, cx| read(root.read(cx), cx))
    }

    /// The bounds the element tagged `selector` was painted at in its
    /// window's latest frame, or (-1, -1) if it was not painted there.
    pub fn bounds(&mut self, selector: &str) -> Bounds<Pixels> {
        let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
        self.cx.run_until_parked_with_frame();
        self.cx
            .debug_bounds(selector)
            .unwrap_or_else(|| Bounds::new(point(px(-1.0), px(-1.0)), gpui::size(px(0.0), px(0.0))))
    }

    /// Whether the model still shows what `selector` tags. Selectors with no
    /// model counterpart (the pane header buttons, "new-tab") count as
    /// present; their bounds alone cannot prove it.
    pub fn in_model(&mut self, selector: &str) -> bool {
        let selector = selector.to_owned();
        // The shelf's model is the entries it shows; the column they are
        // drawn into carries the selector, so this needs both.
        let shelf_drawn = selector != "undo-shelf" || {
            self.cx.run_until_parked_with_frame();
            self.cx
                .debug_bounds("undo-shelf")
                .is_some_and(|bounds| bounds.origin.x >= px(0.0))
        };
        self.root(move |root, cx| {
            let pane = |id: &str| root.active_pane_ids().iter().any(|p| p == id);
            let sessions_shown =
                !root.sidebar_collapsed() && root.shown_activity() == Activity::Sessions;
            if selector == "undo-shelf" {
                shelf_drawn && !root.undo_entries().is_empty()
            } else if let Some(shown) = modal_part_shown(root, &selector) {
                shown
            } else if selector == "tab-menu" {
                root.tab_menu().is_some()
            } else if selector.starts_with("tab-menu-") {
                root.tab_menu_rows().contains(&selector)
            } else if let Some(id) = selector.strip_prefix("tab-close-") {
                root.tab_ids().iter().any(|t| t == id)
            } else if let Some(id) = selector.strip_prefix("tab-") {
                root.tab_ids().iter().any(|t| t == id)
            } else if let Some(shown) = sidebar_part_shown(root, &selector) {
                sessions_shown && shown
            } else if let Some(id) = selector.strip_prefix("pane-grid-") {
                pane(id)
            } else if let Some(shown) = session_menu_part_shown(root, &selector) {
                shown
            } else if let Some(id) = selector
                .strip_prefix("pane-stop-confirm-")
                .or_else(|| selector.strip_prefix("pane-stop-cancel-"))
            {
                root.armed_stop_pane() == Some(id)
            } else if selector == "delete-worktree-dialog"
                || selector == "delete-worktree-dialog-close"
            {
                root.delete_dialog_session().is_some()
            } else if selector.starts_with("delete-worktree-") {
                root.delete_dialog_buttons()
                    .iter()
                    .any(|(button, _)| *button == selector)
            } else if let Some(shown) = toast_part_shown(root, &selector) {
                shown
            } else if selector.starts_with("action-failed-") {
                root.action_failed().is_some()
            } else if selector.starts_with("checkout-") {
                root.checkout_prompt().is_some()
            } else if selector.starts_with("spawn-share-") {
                root.spawn_share_confirm_open()
            } else if selector == "spawn-no-repos" || selector == "spawn-add-repo" {
                root.spawn_dialog_no_repos()
            } else if selector.starts_with("spawn-") {
                root.spawn_dialog_open()
            } else if let Some((pane, n)) = selector
                .strip_prefix("shell-dot-")
                .and_then(|rest| rest.rsplit_once('-'))
            {
                n.parse::<usize>()
                    .is_ok_and(|n| n < root.pane_shell_records(pane, cx).len())
            } else if selector == "shell-menu" {
                root.shell_menu_open()
            } else if selector.starts_with("shell-menu-") {
                root.shell_menu_rows().contains(&selector)
            } else if selector == "link-menu" {
                root.link_menu_open()
            } else if selector.starts_with("link-menu-") {
                root.link_menu_row_label(&selector).is_some()
            } else if selector == "shell-clear-default" {
                root.shell_dialog_clears_default()
            } else if selector.starts_with("shell-") {
                root.shell_dialog_open()
            } else if selector == "sidebar-add-session"
                || selector == "sidebar-session-hint"
                || selector == "sidebar-add-shell"
                || selector == "sidebar-more"
            {
                sessions_shown
            } else if selector == "sidebar-more-menu" || selector == "sidebar-more-shell-dialog" {
                sessions_shown && root.sidebar_more_open()
            } else if let Some(id) = selector
                .strip_prefix("empty-pane-new-session-")
                .or_else(|| selector.strip_prefix("empty-pane-shell-"))
            {
                root.empty_pane_ids().iter().any(|p| p == id)
            } else if selector.starts_with("exited-") {
                root.exited_overlay_selectors().contains(&selector)
            } else if selector.starts_with("abandoned-") || selector.starts_with("orphan-banner-") {
                root.pane_notice_selectors().contains(&selector)
            } else if selector == "empty-spawn-session" || selector == "empty-open-shell" {
                root.no_tab_choices_shown()
            } else if selector == "empty-repo-hint" || selector == "empty-add-repo" {
                root.no_tab_choices_shown() && !root.has_repos()
            } else if is_settings_only(&selector) {
                root.settings_open() && side_part_shown(root, &selector)
            } else {
                side_part_shown(root, &selector)
            }
        })
    }

    /// The centre of the element tagged `selector`, which the model must
    /// still show.
    pub fn center(&mut self, selector: &str) -> Point<Pixels> {
        assert!(self.in_model(selector), "{selector} is gone from the model");
        let bounds = self.bounds(selector);
        assert!(bounds.origin.x >= px(0.0), "{selector} is not on screen");
        bounds.center()
    }

    pub fn click(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx.simulate_click(at, modifiers);
        self.cx.run_until_parked_with_frame();
    }

    /// Ctrl+clicks a path link at `at`, which opens it in its app (VS Code
    /// at a `:line`).
    pub fn pick_link(&mut self, at: Point<Pixels>) {
        let modifiers = self.cx.update(|_, cx| Modifiers::secondary_key(cx));
        self.click(at, modifiers);
    }

    /// Runs `change` on the root view, then lets the view settle.
    /// The host at `target`, beside This PC: the window connects to it
    /// through [`RootView::connect_host`] the first time a spec asks.
    pub fn host(&mut self, target: &Target) -> HostHandle<'_, 'a> {
        let known = self
            .extra_hosts
            .borrow()
            .iter()
            .any(|host| host.target == *target);
        if !known {
            let opening = target.clone();
            self.root_update(|root, window, cx| root.connect_host(opening, window, cx));
        }
        HostHandle {
            harness: self,
            target: target.clone(),
            back: 0,
        }
    }

    pub fn root_update<R>(
        &mut self,
        change: impl FnOnce(&mut RootView, &mut Window, &mut gpui::Context<RootView>) -> R,
    ) -> R {
        let root = self.root.clone();
        let out = self
            .cx
            .update(|window, cx| root.update(cx, |root, cx| change(root, window, cx)));
        self.cx.run_until_parked_with_frame();
        out
    }

    pub fn click_on(&mut self, selector: &str) {
        let at = self.center(selector);
        self.click(at, Modifiers::none());
    }

    /// Presses what `selector` tags with the press that brings the window
    /// forward, as the platform marks the click that activates a window
    /// behind another app.
    pub fn activating_click_on(&mut self, selector: &str) {
        let at = self.center(selector);
        activating_click_at(&mut self.cx, at);
    }

    /// Finger 1 at `at` in `phase`, as a phone's platform reports a touch;
    /// gpui's recogniser makes the taps, pans and long presses of them.
    pub fn touch(&mut self, phase: TouchPhase, at: Point<Pixels>) {
        self.cx.simulate_event(gpui::TouchEvent {
            id: gpui::TouchId(1),
            phase,
            position: at,
            predicted_position: None,
            force: None,
            timestamp: None,
        });
        self.cx.run_until_parked_with_frame();
    }

    /// A finger down and straight up on what `selector` tags: a tap.
    pub fn tap_on(&mut self, selector: &str) {
        let at = self.center(selector);
        self.touch(TouchPhase::Started, at);
        self.touch(TouchPhase::Ended, at);
    }

    /// A back gesture in `phase` started at `at`, as a phone's platform
    /// reports the swipe from the leading screen edge.
    pub fn back_gesture(&mut self, phase: gpui::BackGesturePhase, at: Point<Pixels>) {
        self.cx.simulate_event(gpui::BackGestureEvent {
            phase,
            start_position: at,
            progress: 0.0,
        });
        self.cx.run_until_parked_with_frame();
    }

    /// A finger held on what `selector` tags past the long-press time,
    /// then lifted, as gpui's own long-press spec drives it.
    pub fn long_press_on(&mut self, selector: &str) {
        let at = self.center(selector);
        self.touch(TouchPhase::Started, at);
        self.advance(gpui::GestureTuning::default().long_press_duration + Duration::from_millis(1));
        self.touch(TouchPhase::Ended, at);
    }

    /// A finger held at window point `at` past the long-press time, then
    /// lifted there.
    pub fn long_press_at(&mut self, at: Point<Pixels>) {
        self.touch(TouchPhase::Started, at);
        self.advance(gpui::GestureTuning::default().long_press_duration + Duration::from_millis(1));
        self.touch(TouchPhase::Ended, at);
    }

    /// A finger held at window point `from` past the long-press time, moved
    /// while held to `to`, and lifted there.
    pub fn long_press_drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.touch(TouchPhase::Started, from);
        self.advance(gpui::GestureTuning::default().long_press_duration + Duration::from_millis(1));
        self.touch(TouchPhase::Moved, to);
        self.touch(TouchPhase::Ended, to);
    }

    /// Scrolls `container` until what `selector` tags lies inside its bounds,
    /// so a click can reach a row below the fold.
    pub fn scroll_into_view(&mut self, container: &str, selector: &str) {
        let at = self.center(container);
        for _ in 0..50 {
            let outer = self.bounds(container);
            let inner = self.bounds(selector);
            let dy = if inner.bottom() > outer.bottom() {
                outer.bottom() - inner.bottom()
            } else if inner.top() < outer.top() {
                outer.top() - inner.top()
            } else {
                return;
            };
            self.cx.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.0), dy)),
                modifiers: Modifiers::none(),
                touch_phase: TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            self.cx.run_until_parked_with_frame();
        }
        let (outer, inner) = (self.bounds(container), self.bounds(selector));
        assert!(
            inner.top() >= outer.top() && inner.bottom() <= outer.bottom(),
            "{selector} does not show in {container} after 50 scrolls: {inner:?} in {outer:?}"
        );
    }

    /// Opens the Shell… folder dialog through the sessions toolbar's ⋯ menu.
    pub fn open_shell_dialog_from_more(&mut self) {
        self.click_on("sidebar-more");
        self.click_on("sidebar-more-shell-dialog");
    }

    /// Opens the Fetch file… dialog through the sessions toolbar's ⋯ menu.
    pub fn open_fetch_dialog_from_more(&mut self) {
        self.click_on("sidebar-more");
        self.click_on("sidebar-more-fetch-file");
    }

    /// A right-button press and release on the element tagged `selector`.
    pub fn right_click_on(&mut self, selector: &str) {
        let at = self.center(selector);
        self.right_click(at);
    }

    /// A right-button press and release at `at`.
    pub fn right_click(&mut self, at: Point<Pixels>) {
        self.right_click_with(at, Modifiers::none());
    }

    /// A right-button press and release at `at`, with `modifiers` held.
    pub fn right_click_with(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx
            .simulate_mouse_down(at, MouseButton::Right, modifiers);
        self.cx.simulate_mouse_up(at, MouseButton::Right, modifiers);
        self.cx.run_until_parked_with_frame();
    }

    pub fn double_click(&mut self, at: Point<Pixels>) {
        self.cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 2,
        });
        self.cx.run_until_parked_with_frame();
    }

    /// A left-button drag: press at `from` with `down`, move to `to`, and
    /// release there with `up`.
    pub fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>, mods: [Modifiers; 2]) {
        let [down, up] = mods;
        self.cx.simulate_mouse_down(from, MouseButton::Left, down);
        self.cx.simulate_mouse_move(to, MouseButton::Left, up);
        self.cx.simulate_mouse_up(to, MouseButton::Left, up);
        self.cx.run_until_parked_with_frame();
    }

    /// Starts a drag-and-drop gesture the way a hand does: a left press at
    /// `from`, then a move 6 px to the right, past the 2 px gpui waits for
    /// before it starts a drag. That first move starts the drag and reaches
    /// no drop target; [`Self::drag_to`] then moves the dragged item.
    pub fn start_drag(&mut self, from: Point<Pixels>) {
        self.cx
            .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        self.cx.simulate_mouse_move(
            point(from.x + px(6.0), from.y),
            MouseButton::Left,
            Modifiers::none(),
        );
        self.cx.run_until_parked_with_frame();
    }

    /// Moves the mouse to `to` with the left button held, as a drag does.
    pub fn drag_to(&mut self, to: Point<Pixels>) {
        self.cx
            .simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked_with_frame();
    }

    /// Releases the held left button at `at`, ending a drag there.
    pub fn release(&mut self, at: Point<Pixels>) {
        self.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked_with_frame();
    }

    /// A whole drag-and-drop: started at `from`, moved onto `to` and
    /// released there.
    pub fn drag_and_drop(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.start_drag(from);
        self.drag_to(to);
        self.release(to);
    }

    /// Whether a drag-and-drop gesture is under way.
    pub fn dragging(&mut self) -> bool {
        self.root(|_, cx| cx.has_active_drag())
    }

    /// Holds `modifiers` and moves the mouse to `at`, as the platform
    /// reports them: the modifier change, then the move carrying it.
    pub fn hover(&mut self, at: Point<Pixels>, modifiers: Modifiers) {
        self.cx.simulate_modifiers_change(modifiers);
        self.cx.simulate_mouse_move(at, None, modifiers);
        self.cx.run_until_parked_with_frame();
    }

    /// Changes the held modifiers without moving the mouse.
    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.cx.simulate_modifiers_change(modifiers);
        self.cx.run_until_parked_with_frame();
    }

    /// The text of the link `pane` underlines.
    pub fn hovered_link(&mut self, pane: &str) -> Option<String> {
        self.root(|root, cx| root.pane_hovered_link(pane, cx))
    }

    /// The texts of the links `pane` always underlines, Ctrl held or not:
    /// its Linear issue links on screen.
    pub fn underlined_links(&mut self, pane: &str) -> Vec<String> {
        self.root(|root, cx| root.pane_underlined_links(pane, cx))
    }

    /// The lines of the Linear card `pane` shows, top to bottom; `None`
    /// while it shows none.
    pub fn linear_card(&mut self, pane: &str) -> Option<Vec<String>> {
        self.cx.run_until_parked_with_frame();
        self.root(|root, cx| root.pane_linear_card(pane, cx))
    }

    pub fn keys(&mut self, keystrokes: &str) {
        self.cx.simulate_keystrokes(keystrokes);
    }

    /// Dispatches one key press the way the platform delivers it, without the
    /// character `simulate_keystrokes` synthesizes from it.
    pub fn key_down(&mut self, keystroke: Keystroke) {
        self.cx.simulate_event(KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        });
        self.cx.run_until_parked_with_frame();
    }

    /// Dispatches `key` as the repeat of a key held down.
    pub fn held(&mut self, key: &'static str) {
        self.cx.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse(key).expect("a keystroke"),
            is_held: true,
            prefer_character_input: false,
        });
        self.cx.run_until_parked_with_frame();
    }

    /// Runs `drive` against pane `pane`'s text input the way the platform
    /// does, then lets the view settle.
    fn input<R>(
        &mut self,
        pane: &str,
        drive: impl FnOnce(&mut dyn InputHandler, &mut Window, &mut App) -> R,
    ) -> R {
        let root = self.root.clone();
        let result = self.cx.update(|window, cx| {
            let mut handler = root
                .read(cx)
                .pane_input_handler(pane)
                .expect("the pane has a terminal");
            drive(&mut handler, window, cx)
        });
        self.cx.run_until_parked_with_frame();
        result
    }

    /// An IME composition update in `pane`: `text` is the whole preedit.
    pub fn compose(&mut self, pane: &str, text: &str) {
        self.input(pane, |handler, window, cx| {
            handler.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
    }

    /// Text committed in `pane`: an IME result, or a character the
    /// platform typed.
    pub fn commit(&mut self, pane: &str, text: &str) {
        self.input(pane, |handler, window, cx| {
            handler.replace_text_in_range(None, text, window, cx);
        });
    }

    /// The composition `pane` holds, read back through its marked range.
    pub fn marked_text(&mut self, pane: &str) -> Option<String> {
        self.input(pane, |handler, window, cx| {
            let range = handler.marked_text_range(window, cx)?;
            handler.text_for_range(range, &mut None, window, cx)
        })
    }

    /// The marked text `pane` draws at its cursor, a dead key's included.
    pub fn preedit(&mut self, pane: &str) -> Option<String> {
        self.root(|root, cx| root.pane_preedit(pane, cx))
    }

    /// Where `pane` anchors the IME window: the bounds of its selection.
    pub fn ime_bounds(&mut self, pane: &str) -> Option<Bounds<Pixels>> {
        self.input(pane, |handler, window, cx| {
            let selection = handler.selected_text_range(false, window, cx)?;
            handler.bounds_for_range(selection.range, window, cx)
        })
    }

    pub fn clipboard(&mut self) -> Option<String> {
        self.cx
            .platform()
            .read_clipboard(ClipboardKind::Standard)
            .and_then(|item| item.text())
    }

    pub fn set_clipboard(&mut self, text: &str) {
        self.cx.platform().write_clipboard(
            ClipboardKind::Standard,
            gpui::ClipboardItem::new_string(text.to_owned()),
        );
    }

    /// Puts an image of `format` holding `bytes` on the clipboard, alone.
    pub fn set_clipboard_image(&mut self, format: gpui::ImageFormat, bytes: Vec<u8>) {
        self.cx.platform().write_clipboard(
            ClipboardKind::Standard,
            gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(format, bytes)),
        );
    }

    /// Moves the terminals' clock and the executor's timers together.
    pub fn advance(&mut self, by: Duration) {
        self.clock.advance(by);
        self.cx.advance_clock(by);
        self.cx.run_until_parked_with_frame();
    }

    pub fn window_width(&mut self) -> f32 {
        self.cx
            .update(|window, _| window.viewport_size().width / px(1.0))
    }

    pub fn window_height(&mut self) -> f32 {
        self.cx
            .update(|window, _| window.viewport_size().height / px(1.0))
    }

    /// How many windows are open, the main one included.
    pub fn window_count(&mut self) -> usize {
        self.cx.run_until_parked_with_frame();
        self.cx.windows().len()
    }

    /// The one open window other than the main one, as a test context of
    /// its own, to type into, read and close.
    pub fn popout_window(&mut self) -> VisualTestContext {
        self.cx.run_until_parked_with_frame();
        let main = self.cx.update(|window, _| window.window_handle());
        let popout = self
            .cx
            .windows()
            .into_iter()
            .find(|window| *window != main)
            .expect("a pop-out window is open");
        VisualTestContext::from_window(popout, &self.cx.cx)
    }

    /// Asks the pop-out window to close, as its X button does, and closes it
    /// when its handler agrees, as the platform does (the test platform
    /// only asks); returns whether it may close.
    pub fn close_popout(&mut self) -> bool {
        let mut popout = self.popout_window();
        let closed = popout.simulate_close();
        if closed {
            popout.update(|window, _| window.remove_window());
        }
        self.cx.run_until_parked_with_frame();
        closed
    }
}

/// Presses and releases the left button at `at` in `view`'s window, the
/// press carrying the platform's mark that it is the one that brings the
/// window forward.
pub fn activating_click_at(view: &mut VisualTestContext, at: Point<Pixels>) {
    view.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: true,
    });
    view.simulate_event(MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    view.run_until_parked_with_frame();
}

/// [`activating_click_at`] on what `selector` tags in `view`'s window.
pub fn activating_click_on(view: &mut VisualTestContext, selector: &str) {
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    view.run_until_parked_with_frame();
    let bounds = view
        .debug_bounds(selector)
        .expect("the control is drawn in the window");
    activating_click_at(view, bounds.center());
}
